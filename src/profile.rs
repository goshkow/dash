//! Steam Community decorations and session-bound editing of the owner's display name.
use crate::{library, native, Cx, Launcher, Store, D, P};
use dash_cm::{
    persona,
    wardrobe::{Artwork, Slot},
};
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    time::Instant,
};

pub(crate) mod avatar_file;
pub(crate) mod badges;
pub(crate) mod comments;
pub(crate) mod community;
pub(crate) mod community_edit;
mod cosmetics;
pub(crate) mod editor;
pub(crate) mod gallery;
pub(crate) mod gallery_state;
pub(crate) mod games;
pub(crate) mod guides;
pub(crate) mod recommendations;
pub(crate) mod shelves;
pub(crate) mod showcases;
pub(crate) mod titles;
pub(crate) mod wardrobe;

pub(crate) const EDIT_NAME: u8 = 7;
pub(crate) const REVIEW_NAME: u8 = 8;
pub(crate) const CANCEL_NAME: u8 = 10;
pub(crate) const SAVE_NAME: u8 = 11;
pub(crate) const TOGGLE_SUMMARY: u8 = 14;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Draft,
    Review,
    Sending,
    Saved,
}

pub(crate) struct NameEdit {
    owner: u64,
    generation: u64,
    session: persona::Editor,
    pub original: String,
    pub input: crate::messenger::Editor,
    pub step: Step,
    pub error: Option<String>,
}

impl NameEdit {
    fn new(steam: &crate::accounts::Steam) -> Option<Self> {
        let mut input = crate::messenger::Editor::default();
        input.text = steam.name.clone();
        input.select_all();
        Some(Self {
            owner: steam.id.filter(|id| dash_cm::is_person(*id))?,
            session: steam.persona.clone()?,
            generation: steam.generation,
            original: steam.name.clone(),
            input,
            step: Step::Draft,
            error: None,
        })
    }

    fn matches(&self, steam: &crate::accounts::Steam) -> bool {
        steam.id == Some(self.owner)
            && steam.generation == self.generation
            && steam
                .persona
                .as_ref()
                .is_some_and(|p| p.same_session(&self.session))
    }

    pub fn changed(&self) -> bool {
        self.error.is_none()
            && self.input.text != self.original
            && persona::valid_name(&self.input.text)
    }
}

#[derive(Default)]
pub struct Profiles {
    cache: VecDeque<(u64, Instant, Details)>,
    loading: Vec<ProfileRequest>,
    pub friend: Option<u64>,
    visit: Option<Visit>,
    // One entry per Showcase in back history. None means the DASH owner.
    previous: VecDeque<Option<Visit>>,
    pub editing: bool,
    pub(crate) editor: Box<editor::State>,
    avatar_change: u64,
    name: Option<NameEdit>,
    pub(crate) wardrobe: Option<wardrobe::State>,
    revision: u64,
    pub background: crate::video::Loop,
    pub avatar_video: crate::video::Loop,
    playing: Option<(u64, u64)>,
    pub(crate) showcase_motion: bool,
    pub(crate) expanded_summary: Option<u64>,
    comments: Option<comments::Thread>,
    gallery: Option<gallery_state::State>,
    shelf: Option<shelves::State>,
    // Indexed only by profile visits so unrelated history pruning is harmless.
    shelf_returns: VecDeque<Option<(P, Box<shelves::State>)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Visit {
    friend: u64,
    account: Option<u64>,
    generation: u64,
}

// One request covers both the profile text and its slower CDN decorations.
// Invalidated jobs still count towards the limit until their workers finish.
struct ProfileRequest {
    ticket: u64,
    visit: Option<Visit>,
    // The public page may have been fetched before Steam confirmed a rename.
    confirmed_name: Option<String>,
}

const PROFILE_PARALLELISM: usize = 3;

#[derive(Default)]
pub struct Details {
    pub name: String,
    pub real: String,
    pub location: String,
    pub description: String,
    pub level: Option<u32>,
    pub(crate) public: community::Overview,
    pub(crate) showcases: Vec<showcases::Showcase>,
    pub(crate) expanded_text: HashSet<usize>,
    showcase_lookup: Option<u64>,
    pub(crate) accent: Option<u32>,
    pub(crate) panel: Option<u32>,
    pub(crate) panel_alpha: Option<u8>,
    pub avatar: Option<PathBuf>,
    animated_avatar: Artwork,
    frame: Artwork,
    backdrop: Artwork,
    mini: Artwork,
}

impl Profiles {
    #[cfg(test)]
    pub(crate) fn set_test_portrait(&mut self, id: u64, avatar: Artwork, frame: Artwork) {
        self.cache.push_front((
            id,
            Instant::now(),
            Details {
                name: "Player".into(),
                animated_avatar: avatar,
                frame,
                ..Default::default()
            },
        ));
    }

    pub(crate) fn close_editor(&mut self) {
        self.gallery = None;
        self.shelf = None;
        self.comments = None;
        self.expanded_summary = None;
        self.wardrobe = None;
        self.name = None;
        if self.editing || self.editor.revision() != 0 {
            self.editor = Default::default();
        }
        self.editing = false;
    }

    pub fn get(&self, id: u64) -> Option<&Details> {
        self.cache.iter().find(|row| row.0 == id).map(|row| &row.2)
    }

    fn store(&mut self, id: u64, details: Details) {
        self.cache.retain(|row| row.0 != id);
        self.cache.push_front((id, Instant::now(), details));
        self.cache.truncate(12);
    }

    fn invalidate(&mut self, id: u64) {
        self.cache.retain(|row| row.0 != id);
        for request in &mut self.loading {
            if request.visit.is_some_and(|visit| visit.friend == id) {
                request.visit = None;
            }
        }
    }

    fn begin_load(&mut self, visit: Visit) -> Option<u64> {
        if self.loading.len() >= PROFILE_PARALLELISM
            || self.loading.iter().any(|r| r.visit == Some(visit))
            || self.cache.iter().any(|(id, when, details)| {
                let ttl = match details.public.visibility {
                    community::Visibility::Unavailable => 20,
                    _ => 300,
                };
                *id == visit.friend && when.elapsed().as_secs() < ttl
            })
        {
            return None;
        }
        self.revision = self.revision.wrapping_add(1);
        self.loading.push(ProfileRequest {
            ticket: self.revision,
            visit: Some(visit),
            confirmed_name: None,
        });
        Some(self.revision)
    }

    fn finish_load(&mut self, ticket: u64) -> Option<Visit> {
        let pos = self.loading.iter().position(|r| r.ticket == ticket)?;
        self.loading.swap_remove(pos).visit
    }

    pub(crate) fn animating(&self, id: u64) -> bool {
        self.playing.is_some_and(|(owner, _)| owner == id)
    }

    fn art<'a>(
        preview: Option<&'a wardrobe::State>,
        public: Option<&'a Details>,
        slot: Slot,
    ) -> Option<&'a Artwork> {
        if preview.is_some_and(|s| s.hides_art(slot)) {
            return None;
        }
        if let Some(item) = preview.and_then(|s| s.preview(slot)) {
            return Some(&item.art);
        }
        let public = public?;
        Some(match slot {
            Slot::Background => &public.backdrop,
            Slot::MiniProfile => &public.mini,
            Slot::Avatar => &public.animated_avatar,
            Slot::Frame => &public.frame,
        })
    }

    fn play(&mut self, owner: Option<(u64, u64)>, preview: bool, mini: bool, cx: &mut Cx) {
        if self.playing != owner {
            self.background.clear(cx);
            self.avatar_video.clear(cx);
            self.playing = owner;
        }
        let Some((id, _)) = owner else { return };
        let state = self.wardrobe.as_ref().filter(|_| preview);
        let bg = state.map_or(
            if mini {
                Slot::MiniProfile
            } else {
                Slot::Background
            },
            wardrobe::State::background,
        );
        let public = self.cache.iter().find(|r| r.0 == id).map(|row| &row.2);
        let movies = |slot| Self::art(state, public, slot).map_or(&[][..], |a| a.movies.as_slice());
        // Loop retains failing source IDs until the selection changes. The
        // render loop must never restart an unavailable movie on each frame.
        self.background.update(movies(bg), cx);
        self.avatar_video.update_avatar(movies(Slot::Avatar), cx);
    }
}

fn artwork(slot: Slot, value: &Value) -> Artwork {
    let path = |key: &str| value[key].as_str().unwrap_or_default();
    Artwork::from_paths(
        slot,
        path("image_small"),
        path("image_large"),
        [path("movie_mp4_small"), path("movie_mp4")],
        [path("movie_webm_small"), path("movie_webm")],
    )
}

fn profile_media(id: u64) -> Value {
    let path = format!("/IPlayerService/GetProfileItemsEquipped/v1/?steamid={id}&language=russian");
    native::fetch_progress(
        "api.steampowered.com",
        &path,
        false,
        Some(128 * 1024),
        |_| {},
    )
    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    .and_then(|mut body| body.get_mut("response").map(Value::take))
    .unwrap_or_default()
}

fn visible_text(input: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in input.chars().take(4096) {
        match c {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' if in_tag => in_tag = false,
            _ if !in_tag && !c.is_control() => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

fn field<'a>(s: &'a str, prefix: &str, end: &str) -> &'a str {
    s.split_once(prefix)
        .and_then(|(_, v)| v.split_once(end))
        .map_or("", |p| p.0)
}

// Verify the profile identity before interpreting any public sections.
fn public_info(id: u64, html: &str) -> Option<(Details, String)> {
    let json = html.split_once("g_rgProfileData =")?.1;
    let info = serde_json::Deserializer::from_str(json)
        .into_iter::<Value>()
        .next()?
        .ok()?;
    if info["steamid"].as_str()?.parse::<u64>().ok()? != id {
        return None;
    }
    let header = html
        .split_once("class=\"profile_header_content")?
        .1
        .split("class=\"profile_content")
        .next()?;
    let real = field(header, "class=\"header_real_name", "</div>");
    let photo = field(header, "class=\"playerAvatarAutoSizeInner", "</div>");
    let avatar = field(photo, "srcset=\"", "\"")
        .split_ascii_whitespace()
        .next()
        .unwrap_or_else(|| field(photo, "src=\"", "\""))
        .to_owned();
    let public = community::overview(header, html);
    let name = visible_text(info["personaname"].as_str().unwrap_or_default(), 72);
    if public.visibility == community::Visibility::Private {
        return Some((
            Details {
                name,
                public,
                ..Default::default()
            },
            avatar,
        ));
    }
    let skin = cosmetics::parse(html);
    let avatar = if skin.avatar.is_empty()
        && skin.animated_avatar.animation.is_none()
        && !photo.contains("profile_avatar_frame")
    {
        avatar
    } else {
        skin.avatar
    };
    let level = header
        .split_once("persona_level")
        .and_then(|(_, field_html)| {
            field(field_html, "friendPlayerLevelNum\">", "<")
                .parse()
                .ok()
        });
    Some((
        Details {
            name,
            real: visible_text(field(real, "<bdi>", "</bdi>"), 72),
            location: visible_text(
                real.split_once("class=\"header_location\">")
                    .map_or("", |p| p.1),
                72,
            ),
            description: crate::article_data::profile_summary(
                &showcases::with_emoticons(
                    info["summary"].as_str().unwrap_or_default(),
                    community_edit::SUMMARY_LIMIT,
                ),
                community_edit::SUMMARY_LIMIT,
            ),
            level,
            public,
            accent: skin.accent,
            panel: skin.panel,
            panel_alpha: skin.panel_alpha,
            backdrop: skin.backdrop,
            animated_avatar: skin.animated_avatar,
            frame: skin.frame,
            showcases: showcases::parse(html),
            ..Default::default()
        },
        avatar,
    ))
}

// WinHTTP does not automatically follow redirects. An account with a custom
// URL redirects the numeric HTML route, but its XML route stays addressable.
#[derive(Default)]
struct Identity {
    path: Option<String>,
    private: bool,
    member_since: Option<u16>,
    name: String,
    avatar: String,
}

fn identity(id: u64, bytes: &[u8]) -> Option<Identity> {
    let xml = roxmltree::Document::parse_with_options(
        std::str::from_utf8(bytes).ok()?,
        roxmltree::ParsingOptions {
            nodes_limit: 24_000,
            ..Default::default()
        },
    )
    .ok()?;
    let profile = xml.root_element();
    let value = |key: &str| {
        profile
            .children()
            .find(|e| e.has_tag_name(key))
            .and_then(|e| e.text())
    };
    if !profile.has_tag_name("profile") || value("steamID64")?.parse::<u64>().ok()? != id {
        return None;
    }
    let slug = value("customURL").unwrap_or_default().trim();
    let valid = !slug.is_empty()
        && slug.len() <= 64
        && slug
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'));
    let private = value("privacyState").is_some_and(|s| s.trim() != "public");
    let member_since = value("memberSince").and_then(|s| {
        s.split(|c: char| !c.is_ascii_digit())
            .find_map(|s| s.parse().ok().filter(|n| (2003..=2100).contains(n)))
    });
    Some(Identity {
        path: valid.then(|| format!("/id/{slug}/?l=russian")),
        private,
        member_since,
        name: visible_text(value("steamID").unwrap_or_default(), 72),
        avatar: value("avatarFull").unwrap_or_default().to_owned(),
    })
}

// Publish the public text and showcase geometry before waiting for CDN
// images or a slow equipped-items API. Keep owner edits made in the meantime.
#[derive(Default)]
struct DecorationMedia {
    avatar: Option<PathBuf>,
    backdrop: Artwork,
    mini: Artwork,
    animated_avatar: Artwork,
    frame: Artwork,
}

impl DecorationMedia {
    fn apply(self, details: &mut Details) {
        details.avatar = self.avatar;
        if details.public.visibility == community::Visibility::Private {
            return;
        }
        details.backdrop = cosmetics::merge(self.backdrop, std::mem::take(&mut details.backdrop));
        details.animated_avatar = cosmetics::merge(
            self.animated_avatar,
            std::mem::take(&mut details.animated_avatar),
        );
        details.frame = cosmetics::merge(self.frame, std::mem::take(&mut details.frame));
        details.mini = self.mini;
    }
}

fn load(id: u64, ready: impl FnOnce(Details)) -> DecorationMedia {
    let identity = native::fetch_progress(
        "steamcommunity.com",
        &format!("/profiles/{id}/?xml=1"),
        false,
        Some(384 * 1024),
        |_| {},
    )
    .and_then(|bytes| identity(id, &bytes))
    .unwrap_or_default();
    if identity.private {
        ready(Details {
            public: community::Overview {
                visibility: community::Visibility::Private,
                ..Default::default()
            },
            name: identity.name,
            ..Default::default()
        });
        return DecorationMedia {
            avatar: library::network::image_cache(&identity.avatar),
            ..Default::default()
        };
    }

    std::thread::scope(|s| {
        let equipment = s.spawn(|| profile_media(id));
        let path = identity
            .path
            .unwrap_or_else(|| format!("/profiles/{id}/?l=russian"));
        let (mut details, photo) = native::fetch_progress(
            "steamcommunity.com",
            &path,
            false,
            Some(2 * 1024 * 1024),
            |_| {},
        )
        .and_then(|bytes| public_info(id, &String::from_utf8_lossy(&bytes)))
        .unwrap_or_default();
        if details.name.is_empty() {
            details.name = identity.name;
        }
        let public = details.public.visibility == community::Visibility::Public;
        let private = details.public.visibility == community::Visibility::Private;
        if public {
            details.public.member_since = identity.member_since;
        }
        ready(details);
        let face = s.spawn(move || {
            library::network::image_cache(if photo.is_empty() {
                &identity.avatar
            } else {
                &photo
            })
        });
        let media = equipment.join().unwrap_or_default();
        if private {
            return DecorationMedia {
                avatar: face.join().unwrap_or_default(),
                ..Default::default()
            };
        }
        let equipped = artwork(Slot::MiniProfile, &media["mini_profile_background"]);
        let fallback = if public
            && equipped.movies.is_empty()
            && equipped.poster.is_none()
            && dash_cm::is_person(id)
        {
            native::fetch_progress(
                "steamcommunity.com",
                &format!("/miniprofile/{}/json/", id as u32),
                false,
                Some(64 * 1024),
                |_| {},
            )
            .map(|bytes| cosmetics::mini(&bytes))
            .unwrap_or_default()
        } else {
            cosmetics::Cosmetics::default()
        };
        DecorationMedia {
            avatar: face
                .join()
                .unwrap_or_default()
                .or_else(|| library::network::image_cache(&fallback.avatar)),
            backdrop: artwork(Slot::Background, &media["profile_background"]),
            mini: cosmetics::merge(equipped, fallback.mini),
            animated_avatar: cosmetics::merge(
                artwork(Slot::Avatar, &media["animated_avatar"]),
                fallback.animated_avatar,
            ),
            frame: cosmetics::merge(artwork(Slot::Frame, &media["avatar_frame"]), fallback.frame),
        }
    })
}

impl Launcher {
    pub(crate) fn reconcile_steam_mini(&mut self) {
        if self.popup != D::SteamMini {
            return;
        }
        let subject = match self.page {
            P::SteamProfile => self.rt.steam.id,
            P::Showcase => self.current_visit().map(|visit| visit.friend),
            _ => None,
        };
        let visible = subject == self.profile_id()
            && !self.rt.couch.active
            && !self.rt.login.active()
            && !self.needs_welcome()
            && !self.changing_profile()
            && subject
                .and_then(|id| self.rt.decorations.get(id))
                .is_some_and(|p| p.public.visibility == community::Visibility::Public);
        if !visible {
            self.popup = D::None;
        }
    }

    pub(crate) fn profile_art(&self, id: u64, slot: Slot) -> Option<&Artwork> {
        Profiles::art(
            self.wardrobe_state().filter(|s| s.owner == id),
            self.rt.decorations.get(id),
            slot,
        )
    }

    pub(crate) fn play_profile_media(&mut self, visible: bool, cx: &mut Cx) {
        let owner = self
            .profile_id()
            .filter(|_| {
                visible
                    && self.motion
                    && matches!(self.page, P::Showcase | P::SteamProfile)
                    && matches!(self.popup, D::None | D::SteamMini)
                    && !self.rt.couch.active
            })
            .map(|id| (id, self.rt.steam.generation));
        let preview = self.wardrobe_open();
        self.rt
            .decorations
            .play(owner, preview, self.popup == D::SteamMini, cx);
    }

    #[cfg(feature = "previews")]
    pub fn profile_preview(&mut self) {
        let id = 0x0110_0001_ffff_fffe;
        self.rt.steam.id = Some(id);
        self.rt.steam.name = "Player".into();
        if matches!(
            self.snapshot.as_deref(),
            Some("profile-edit" | "compact-profile-edit")
        ) {
            self.rt.steam.persona = Some(dash_cm::SteamClient::new().persona());
        }
        self.rt.egs.library = Some(std::sync::Arc::new(crate::accounts::epic::Library {
            name: "Player".into(),
            ..Default::default()
        }));
        self.rt.decorations.cache.push_front((
            id,
            Instant::now(),
            Details {
                name: "Player".into(),
                real: "Александр".into(),
                location: "Киев, Украина".into(),
                level: Some(32),
                public: community::preview(false),
                showcases: showcases::preview(),
                accent: Some(0xffc460),
                panel: Some(0x39211b),
                description: "Исследую открытые миры. Вечером собираемся в кооперативе.".into(),
                ..Default::default()
            },
        ));
    }
    #[cfg(feature = "previews")]
    pub(crate) fn preview_epic_titles(&mut self) {
        use crate::model::{Launch, Target};
        let Some(lib) = self.rt.egs.library.as_mut() else {
            return;
        };
        let lib = std::sync::Arc::make_mut(lib);
        lib.country = "UA".into();
        for game in self.games.iter_mut().filter(|g| {
            g.owned
                && matches!(
                    g.key,
                    "hades" | "fortnite" | "alan" | "rdr2" | "hollow-knight"
                )
        }) {
            let item = format!("demo:{}", game.key);
            game.store = Store::Epic;
            game.steam = 0;
            game.sources = vec![Launch {
                target: Target::Epic(item.clone()),
                dir: if game.gb > 0 {
                    "D:/Demo".into()
                } else {
                    Default::default()
                },
                bytes: 0,
            }];
            lib.games.push(crate::accounts::epic::GameLicense {
                app: item,
                title: game.title.clone(),
                ..Default::default()
            });
        }
        self.rt.accounts.invalidate_owners();
    }

    #[cfg(feature = "previews")]
    pub fn friend_profile_preview(&mut self) {
        let friend = 0x0110_0001_ffff_fffd;
        if let Some(person) = self.rt.contacts.first_mut() {
            person.id = friend;
            person.name = "Atlas".into();
            person.store = Store::Steam;
            person.linked_steam = None;
            person.game.clear();
            person.app = 0;
        }
        self.show_steam_profile(friend);
        let closed = self.snapshot.as_deref() == Some("friend-private");
        let details = Details {
            name: "Atlas".into(),
            level: (!closed).then_some(42),
            public: community::preview(closed),
            ..Default::default()
        };
        self.rt
            .decorations
            .cache
            .push_front((friend, Instant::now(), details));
    }
    pub fn profile_id(&self) -> Option<u64> {
        self.rt.decorations.friend.or(self.rt.steam.id)
    }

    // Apply the viewer's library exclusions everywhere, but hide private
    // activity only on their own profile. Resolve merged Epic/Steam UIDs once
    // per list or render, never once for every row in a large Steam library.
    pub(crate) fn profile_game_filter(&self) -> impl Fn(u32, &str) -> bool + '_ {
        let prefs = &self.rt.prefs;
        let own = self.rt.steam.id.is_some() && self.profile_id() == self.rt.steam.id;
        let mut excluded: HashSet<u32> = HashSet::new();
        if own && !prefs.private.is_empty() {
            excluded.extend(prefs.private.iter().filter_map(|uid| {
                uid.strip_prefix("steam:")?
                    .parse::<u32>()
                    .ok()
                    .filter(|&id| id != 0)
            }));
            if excluded.len() != prefs.private.len() {
                excluded.extend(self.games.iter().filter_map(|g| {
                    (g.steam != 0 && prefs.private.contains(&g.uid)).then_some(g.steam)
                }));
            }
        }
        // refresh_hidden indexes hidden UIDs and aliases, including uninstalled games.
        move |app, title| !excluded.contains(&app) && !self.blocked(app, title)
    }

    pub(crate) fn name_edit(&self) -> Option<&NameEdit> {
        self.rt.decorations.name.as_ref().filter(|draft| {
            self.page == P::Showcase
                && self.rt.decorations.editing
                && self.rt.decorations.friend.is_none()
                && draft.matches(&self.rt.steam)
        })
    }

    fn public_profile_visit(&self) -> Option<(Visit, &Details)> {
        let owner = self.rt.steam.id.filter(|&id| dash_cm::is_person(id))?;
        let visit = match self.page {
            P::SteamProfile => self.profile_visit(owner),
            P::Showcase => self.current_visit()?,
            _ => return None,
        };
        if self.profile_id() != Some(visit.friend) {
            return None;
        }
        let data = self.rt.decorations.get(visit.friend)?;
        (data.public.visibility == community::Visibility::Public).then_some((visit, data))
    }

    fn profile_transition(&mut self, offset: f32, back: bool) {
        self.scroll = offset;
        self.target = offset;
        self.studio.scroll_velocity = 0.;
        if self.motion && self.studio.flight.is_none() && self.studio.article_turn.is_none() {
            self.studio.backward = back;
            self.studio.progress = 0.;
            self.studio.flight_velocity = 0.;
        }
    }

    pub fn profile_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Cx) -> bool {
        if self.steam_editor_key(event, cx) {
            return true;
        }
        if self.profile_shelf().is_some() {
            return self.profile_shelf_key(event, cx);
        }
        if self.profile_gallery().is_some() {
            return self.profile_gallery_key(event, cx);
        }
        if self.comment_key(event, cx) {
            return true;
        }
        if self.popup == D::None
            && self.on_steam_profile()
            && event.keystroke.modifiers.control
            && event.keystroke.key == "b"
            && !event.is_held
        {
            if let Some(id) = self.profile_id() {
                self.open_profile_shelf(id, shelves::Kind::Badges, cx);
            }
            return true;
        }
        if self.popup != D::None || self.name_edit().is_none() {
            return false;
        }
        let key = &event.keystroke;
        if key.key == "escape" {
            self.profile_action(CANCEL_NAME, cx);
        } else if key.key == "enter" {
            // Return can preview an edit, only a click on Save may submit it.
            self.profile_action(REVIEW_NAME, cx);
        } else if let Some(edit) = self
            .rt
            .decorations
            .name
            .as_mut()
            .filter(|e| e.step == Step::Draft)
        {
            edit.error = if !edit.input.edit(key, persona::NAME_LIMIT, cx) {
                Some(format!("В имени до {} символов", persona::NAME_LIMIT))
            } else if !edit.input.text.is_empty() && !persona::valid_name(&edit.input.text) {
                Some("Уберите пробелы в начале и конце имени".into())
            } else {
                None
            };
        } else {
            return false;
        }
        cx.notify();
        true
    }

    pub(crate) fn name_cursor(&mut self, e: &gpui::MouseDownEvent) {
        if self.popup == D::None && self.name_edit().is_some_and(|d| d.step == Step::Draft) {
            if let Some(edit) = self.rt.decorations.name.as_mut() {
                edit.input.place(e.position.x, e.modifiers.shift);
            }
        }
    }

    fn edit_name(&mut self, action: u8, cx: &mut Cx) {
        let steam = &self.rt.steam;
        if !self.rt.decorations.editing || self.popup != D::None {
            return;
        }
        if action == EDIT_NAME && self.name_edit().is_none() && self.editor_can_rename() {
            self.rt.decorations.name = NameEdit::new(steam);
            return;
        }
        let Some(edit) = self
            .rt
            .decorations
            .name
            .as_mut()
            .filter(|e| e.matches(steam))
        else {
            return;
        };
        if action == CANCEL_NAME {
            match edit.step {
                Step::Review => edit.step = Step::Draft,
                Step::Sending => {}
                _ => self.rt.decorations.name = None,
            }
            return;
        }
        if !edit.changed() || edit.step == Step::Sending || edit.step == Step::Saved {
            return;
        }
        if edit.original != steam.name {
            edit.step = Step::Draft;
            edit.error = Some("Имя уже изменилось. Откройте редактор заново.".into());
            return;
        }
        if action == REVIEW_NAME && edit.step == Step::Draft {
            edit.error = None;
            edit.step = Step::Review;
            return;
        }
        if action != SAVE_NAME || edit.step != Step::Review {
            return;
        }
        edit.step = Step::Sending;
        let owner = edit.owner;
        let session = edit.session.clone();
        let name = edit.input.text.clone();
        cx.spawn(async move |weak, cx| {
            let response = session.rename(owner, name.clone()).await;
            let _ = weak.update(cx, |app, cx| {
                app.name_result(owner, &session, &name, response);
                cx.notify();
            });
        })
        .detach();
    }

    fn name_result(
        &mut self,
        owner: u64,
        session: &persona::Editor,
        name: &str,
        result: Result<String, persona::Error>,
    ) {
        let rt = &mut self.rt;
        let current = rt.steam.id == Some(owner) && rt.user == owner;
        let Some(steam) = std::iter::once(&mut rt.steam)
            .chain(&mut rt.accounts.steam)
            .find(|s| {
                s.id == Some(owner) && s.persona.as_ref().is_some_and(|p| p.same_session(session))
            })
        else {
            return;
        };
        let error = match result {
            Ok(saved) if saved == name => {
                steam.name = saved.clone();
                if current {
                    rt.name = saved.clone();
                }
                for request in &mut rt.decorations.loading {
                    if request.visit.is_some_and(|v| v.friend == owner) {
                        request.confirmed_name = Some(saved.clone());
                    }
                }
                if let Some(row) = rt.decorations.cache.iter_mut().find(|r| r.0 == owner) {
                    row.2.name = saved;
                }
                None
            }
            Err(persona::Error::Rejected(84)) => {
                Some("Слишком много попыток. Попробуйте позже.".into())
            }
            Err(persona::Error::Rejected(code)) => {
                Some(format!("Steam отклонил имя. Код ошибки {code}."))
            }
            Err(persona::Error::Busy) => Some("Steam ещё обрабатывает запрос.".into()),
            _ => Some("Steam не подтвердил смену имени. Проверьте профиль.".into()),
        };
        if let Some(edit) = rt.decorations.name.as_mut().filter(|edit| {
            edit.matches(steam) && edit.step == Step::Sending && edit.input.text == name
        }) {
            edit.step = if error.is_some() {
                Step::Draft
            } else {
                Step::Saved
            };
            edit.error = error;
        }
    }
    fn popup_steam_id(&self) -> Option<u64> {
        let D::Friend(i) = self.popup else {
            return None;
        };
        let f = self.rt.contacts.get(i)?;
        (f.store == Store::Steam).then_some(f.id)
    }
    fn summary_subject(&self) -> Option<u64> {
        let id = match self.page {
            P::SteamProfile => self.rt.steam.id?,
            P::Showcase => self.rt.decorations.friend?,
            _ => return None,
        };
        let profile = self.rt.decorations.get(id)?;
        (profile.public.visibility == community::Visibility::Public
            && !profile.description.is_empty())
        .then_some(id)
    }

    pub fn refresh_profile(&mut self, cx: &mut Cx) {
        let full = matches!(self.page, P::Showcase | P::SteamProfile);
        if self.rt.decorations.visit.is_some() && self.current_visit().is_none() {
            self.rt.decorations.visit = None;
            self.rt.decorations.friend = None;
        }
        if self.editor_revision() != 0 && !self.editor_open() {
            self.rt.decorations.editor.avatar.clear(cx);
            self.rt.decorations.close_editor();
        }
        if !full {
            // The outgoing page is rendered again during the shared-card
            // animation, even after goto() has already selected the game.
            self.rt.decorations.friend = self
                .rt
                .decorations
                .previous
                .back()
                .copied()
                .flatten()
                .filter(|v| {
                    self.visit_matches(*v)
                        && self.history.last().is_some_and(|row| row.0 == P::Showcase)
                        && self.studio.flight.is_some_and(|f| f.old == P::Showcase)
                })
                .map(|v| v.friend);
            self.rt.decorations.close_editor();
        }
        if self.rt.decorations.expanded_summary.is_some()
            && self.rt.decorations.expanded_summary != self.summary_subject()
        {
            self.rt.decorations.expanded_summary = None;
        }
        if !self.wardrobe_open() {
            self.rt.decorations.wardrobe = None;
        }
        if self.name_edit().is_none() {
            self.rt.decorations.name = None;
        }
        if self.profile_gallery().is_none() {
            self.rt.decorations.gallery = None;
        }
        self.reconcile_shelf();
        self.reconcile_comments(cx);
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        self.resolve_showcase_titles(cx);
        let shown = if full { self.profile_id() } else { None };
        let Some(id) = self
            .popup_steam_id()
            .or(shown)
            .filter(|id| dash_cm::is_person(*id))
        else {
            return;
        };
        let visit = self.profile_visit(id);
        let Some(ticket) = self.rt.decorations.begin_load(visit) else {
            return;
        };
        let (send, first) = tokio::sync::oneshot::channel();
        let job = cx.background_executor().spawn(async move {
            load(id, |details| {
                let _ = send.send(details);
            })
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(details) = first.await {
                let _ = weak.update(cx, |app, cx| {
                    if app.store_profile_details(ticket, details) {
                        app.resolve_showcase_titles(cx);
                        app.reconcile_steam_mini();
                        app.reconcile_comments(cx);
                        cx.notify();
                    }
                });
            }
            let media = job.await;
            let _ = weak.update(cx, |app, cx| {
                app.finish_profile_media(ticket, media);
                // If all slots were taken, give the currently visible profile
                // priority over any pages the user has already left.
                app.refresh_profile(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn store_profile_details(&mut self, ticket: u64, mut details: Details) -> bool {
        let Some(request) = self
            .rt
            .decorations
            .loading
            .iter()
            .find(|r| r.ticket == ticket)
        else {
            return false;
        };
        let Some(visit) = request.visit else {
            return false;
        };
        if !self.visit_matches(visit) {
            return false;
        }
        if let Some(name) = &request.confirmed_name {
            details.name.clone_from(name);
        }
        self.rt.decorations.store(visit.friend, details);
        true
    }

    fn finish_profile_media(&mut self, ticket: u64, media: DecorationMedia) {
        let Some(visit) = self.rt.decorations.finish_load(ticket) else {
            return;
        };
        if !self.visit_matches(visit) {
            return;
        }
        let cache = &mut self.rt.decorations.cache;
        if let Some(row) = cache.iter_mut().find(|r| r.0 == visit.friend) {
            media.apply(&mut row.2);
        }
    }

    fn remember_profile(&mut self, same_page: bool) {
        self.remember_shelf();
        // History can also discard unrelated pages when the library changes.
        // Count only profiles so removing a game never shifts their identities.
        let count = self
            .history
            .iter()
            .filter(|row| row.0 == P::Showcase)
            .count();
        let visit = self.current_visit();
        let previous = &mut self.rt.decorations.previous;
        let stale = previous.len().saturating_sub(count);
        previous.drain(..stale);
        if self.history.len() >= 32 && self.history[0].0 == P::Showcase {
            previous.pop_front();
        }
        previous.push_back(visit);
        // goto normally pushes the outgoing page, except on Showcase → Showcase.
        if same_page {
            if self.history.len() >= 32 {
                self.history.remove(0);
            }
            self.history.push((P::Showcase, self.scroll, None));
        }
    }

    pub(crate) fn leave_profile(&mut self, next: P) {
        if self.page == P::SteamProfile && next != self.page {
            self.remember_shelf();
        }
        self.rt.decorations.gallery = None;
        if self.page == P::Showcase && (self.page != next || self.rt.decorations.friend.is_some()) {
            self.remember_profile(self.page == next);
        }
        self.rt.decorations.shelf = None;
        self.rt.decorations.friend = None;
        self.rt.decorations.visit = None;
    }

    pub(crate) fn show_steam_profile(&mut self, id: u64) {
        if !dash_cm::is_person(id) {
            return;
        }
        if self.page == P::Showcase && self.rt.decorations.friend.is_none() {
            self.remember_profile(true);
        }
        self.goto(P::Showcase);
        self.rt.decorations.friend = Some(id);
        self.rt.decorations.visit = Some(self.profile_visit(id));
        self.rt.decorations.close_editor();
    }

    fn profile_visit(&self, id: u64) -> Visit {
        Visit {
            friend: id,
            account: self.rt.steam.id,
            generation: self.rt.steam.generation,
        }
    }
    fn visit_matches(&self, visit: Visit) -> bool {
        self.rt.steam.id == visit.account && self.rt.steam.generation == visit.generation
    }

    fn current_visit(&self) -> Option<Visit> {
        self.rt.decorations.visit.filter(|v| self.visit_matches(*v))
    }

    pub(crate) fn restore_friend_profile(&mut self) {
        let visit = if self.page == P::Showcase {
            self.rt
                .decorations
                .previous
                .pop_back()
                .flatten()
                .filter(|v| self.visit_matches(*v))
        } else {
            None
        };
        self.rt.decorations.visit = visit;
        self.rt.decorations.friend = visit.map(|v| v.friend);
        if visit.is_some() {
            self.rt.decorations.close_editor();
        }
        self.restore_shelf();
    }

    pub(crate) fn friend_activity_title(&self, app: u32) -> Option<String> {
        self.profile_title_if_visible(app, &self.profile_game_filter())
    }

    pub(crate) fn profile_title_if_visible(
        &self,
        app: u32,
        visible: &dyn Fn(u32, &str) -> bool,
    ) -> Option<String> {
        let id = if self.page == P::SteamProfile {
            self.rt.steam.id?
        } else {
            let visit = self.current_visit()?;
            if self.page != P::Showcase || self.rt.decorations.friend != Some(visit.friend) {
                return None;
            }
            visit.friend
        };
        let profile = self.rt.decorations.get(id)?;
        if app == 0 || profile.public.visibility != community::Visibility::Public {
            return None;
        }
        profile
            .public
            .activity
            .iter()
            .map(|g| (g.app, &g.title))
            .chain(
                self.profile_shelf()
                    .into_iter()
                    .flat_map(|s| s.games())
                    .map(|g| (g.app, &g.title)),
            )
            .chain(
                self.profile_shelf()
                    .and_then(|s| s.review(app))
                    .map(|r| (r.app, &r.title)),
            )
            .chain(
                profile
                    .showcases
                    .iter()
                    .filter(|s| s.kind.is_game())
                    .flat_map(|s| s.items.iter().map(|item| (item.app, &item.title))),
            )
            .filter(|(candidate, title)| *candidate == app && visible(app, title))
            .find_map(|(_, title)| {
                if title.is_empty() {
                    self.games
                        .iter()
                        .find(|g| g.steam == app && !self.hidden(g) && visible(app, &g.title))
                        .map(|g| g.title.clone())
                } else {
                    Some(title.clone())
                }
            })
    }
    pub fn profile_action(&mut self, n: u8, cx: &mut Cx) {
        if n == 9 {
            if let Some(id) = self.popup_steam_id() {
                self.show_steam_profile(id);
            }
            return;
        }
        if self.page == P::EpicProfile && n == 5 && self.rt.egs.library.is_some() {
            self.open_link("https://www.epicgames.com/account/personal".into(), cx);
            return;
        }
        if !matches!(self.page, P::Showcase | P::SteamProfile) {
            return;
        }
        if n == TOGGLE_SUMMARY && self.popup == D::None {
            self.rt.decorations.expanded_summary = self
                .summary_subject()
                .filter(|&id| self.rt.decorations.expanded_summary != Some(id));
            return;
        }
        if n == 6 && !self.wardrobe_open() {
            if self.profile_comments().is_some_and(|t| t.composing()) {
                return;
            }
            self.rt.decorations.comments = None;
            self.rt.decorations.expanded_summary = None;
            if let Some(id) = self.profile_id() {
                self.rt.decorations.invalidate(id);
            }
            self.refresh_profile(cx);
            return;
        }
        if self.rt.decorations.friend.is_some() || self.page != P::Showcase {
            return;
        }
        if self.wardrobe_open() {
            return;
        }
        match n {
            0 => {
                if self.editor_open() {
                    self.editor_back(cx);
                } else if self.rt.steam.id.is_some_and(dash_cm::is_person)
                    && !self.rt.decorations.editing
                {
                    self.begin_steam_editor(false, editor::Tab::General, cx);
                } else {
                    self.rt.decorations.editing = !self.rt.decorations.editing;
                    self.rt.decorations.name = None;
                }
            }
            EDIT_NAME | REVIEW_NAME | CANCEL_NAME | SAVE_NAME => self.edit_name(n, cx),
            5 if self.rt.egs.library.is_some() => {
                self.open_link("https://www.epicgames.com/account/personal".into(), cx)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn slow_profile_media_does_not_block_the_next_friend_or_overwrite_a_refresh(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            let owner = 0x0110_0001_0000_0001;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(owner);
            let a = app.profile_visit(owner + 1);
            let b = app.profile_visit(owner + 2);
            let mut first = Details::default();
            first.public.visibility = community::Visibility::Public;
            app.show_steam_profile(a.friend);
            let slow = app.rt.decorations.begin_load(a).unwrap();
            assert!(app.store_profile_details(slow, first));
            app.show_steam_profile(b.friend);
            let second = app.rt.decorations.begin_load(b).unwrap();
            assert!(app.rt.decorations.begin_load(b).is_none());
            assert!(app.store_profile_details(second, Details::default()));
            app.show_steam_profile(a.friend);
            assert!(app.rt.decorations.begin_load(a).is_none());
            app.profile_action(6, cx);
            let fresh = app.rt.decorations.begin_load(a).unwrap();
            let mut hidden = Details::default();
            hidden.public.visibility = community::Visibility::Private;
            assert!(app.store_profile_details(fresh, hidden));
            app.finish_profile_media(
                slow,
                DecorationMedia {
                    avatar: Some("outdated.jpg".into()),
                    ..Default::default()
                },
            );
            let current = app.rt.decorations.get(a.friend).unwrap();
            assert_eq!(current.public.visibility, community::Visibility::Private);
            assert!(current.avatar.is_none());
            app.finish_profile_media(fresh, DecorationMedia::default());
            app.finish_profile_media(second, DecorationMedia::default());
            assert!(app.rt.decorations.loading.is_empty());
            assert!(app.rt.decorations.begin_load(a).is_none());
            app.profile_action(6, cx);
            assert!(app.rt.decorations.begin_load(a).is_some());
        });
    }

    #[gpui::test]
    fn profile_workers_stay_bounded_and_discard_a_previous_session(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            let id = 0x0110_0001_0000_0001;
            let visit = app.profile_visit(id);
            let mut requests = Vec::new();
            for _ in 0..PROFILE_PARALLELISM {
                requests.push(app.rt.decorations.begin_load(visit).unwrap());
                app.rt.decorations.invalidate(id);
            }
            assert!(app.rt.decorations.begin_load(visit).is_none());
            for ticket in requests {
                assert!(!app.store_profile_details(ticket, Details::default()));
                app.finish_profile_media(ticket, DecorationMedia::default());
            }
            let stale = app.rt.decorations.begin_load(visit).unwrap();
            app.rt.steam.generation += 1;
            let current = app.profile_visit(id);
            let fresh = app.rt.decorations.begin_load(current).unwrap();
            assert!(!app.store_profile_details(stale, Details::default()));
            assert!(app.store_profile_details(fresh, Details::default()));
            app.finish_profile_media(fresh, DecorationMedia::default());
            app.finish_profile_media(
                stale,
                DecorationMedia {
                    avatar: Some("old-session.jpg".into()),
                    ..Default::default()
                },
            );
            assert!(app.rt.decorations.get(id).unwrap().avatar.is_none());
            assert!(app.rt.decorations.loading.is_empty());
        });
    }

    #[gpui::test]
    fn mini_profile_requires_a_current_public_steam_subject(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            let owner = 0x0110_0001_0000_0001;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(owner);
            for id in [owner, owner + 1] {
                let mut profile = Details::default();
                profile.public.visibility = community::Visibility::Public;
                app.rt.decorations.store(id, profile);
            }
            app.goto(P::SteamProfile);
            app.popup = D::SteamMini;
            app.reconcile_steam_mini();
            assert!(app.popup == D::SteamMini);
            app.show_steam_profile(owner + 1);
            app.popup = D::SteamMini;
            app.reconcile_steam_mini();
            assert!(app.popup == D::SteamMini);
            app.rt.steam.generation += 1;
            app.reconcile_steam_mini();
            assert!(app.popup == D::None);
            app.goto(P::SteamProfile);
            let mut profile = Details::default();
            profile.public.visibility = community::Visibility::Private;
            app.rt.decorations.store(owner, profile);
            app.popup = D::SteamMini;
            app.reconcile_steam_mini();
            assert!(app.popup == D::None && app.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn steam_summary_toggles_only_for_the_current_public_profile(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            let id = 0x0110_0001_ffff_fffe;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(id);
            app.goto(P::SteamProfile);
            let mut profile = Details::default();
            profile.public.visibility = community::Visibility::Public;
            profile.description = "Summary".into();
            app.rt
                .decorations
                .cache
                .push_front((id, Instant::now(), profile));
            for expected in [Some(id), None, Some(id)] {
                app.profile_action(TOGGLE_SUMMARY, cx);
                assert_eq!(app.rt.decorations.expanded_summary, expected);
            }
            app.goto(P::Showcase);
            app.refresh_profile(cx);
            assert!(app.rt.decorations.expanded_summary.is_none());
            app.show_steam_profile(id - 1);
            let mut profile = Details::default();
            profile.public.visibility = community::Visibility::Private;
            profile.description = "Hidden".into();
            app.rt
                .decorations
                .cache
                .push_front((id - 1, Instant::now(), profile));
            app.profile_action(TOGGLE_SUMMARY, cx);
            assert!(app.rt.decorations.expanded_summary.is_none());
            app.rt.decorations.cache[0].2.public.visibility = community::Visibility::Public;
            app.profile_action(TOGGLE_SUMMARY, cx);
            assert_eq!(app.rt.decorations.expanded_summary, Some(id - 1));
            app.show_steam_profile(id - 2);
            assert!(app.rt.decorations.expanded_summary.is_none());
        });
    }

    #[gpui::test]
    fn profile_video_stops_when_hidden_and_cannot_cross_sessions(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            let id = 0x0110_0001_ffff_fffe;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(id);
            app.goto(P::Showcase);
            app.motion = true;
            let source = serde_json::json!({
                "movie_mp4_small": "items/7/preview.mp4",
                "movie_mp4": "items/7/background.mp4",
                "movie_webm": "items/7/web.webm",
                "movie_webm_small": "https://example.invalid/bad.webm",
                "image_large": "items/7/large.gif",
                "image_small": "items/7/small.jpg"
            });
            let art = artwork(Slot::Background, &source);
            assert_eq!(art.movies.len(), 3);
            assert!(art.movies[0].ends_with("/preview.mp4"));
            assert!(art.poster.as_ref().unwrap().ends_with("/small.jpg"));
            let details = Details {
                backdrop: art,
                animated_avatar: artwork(Slot::Avatar, &source),
                ..Default::default()
            };
            app.rt
                .decorations
                .cache
                .push_front((id, Instant::now(), details));
            let frame = || {
                std::sync::Arc::new(gpui::RenderImage::new([image::Frame::new(
                    image::RgbaImage::new(1, 1),
                )]))
            };
            app.play_profile_media(true, cx);
            assert!(app.rt.decorations.animating(id));
            app.rt.decorations.background.frame = Some(frame());
            app.rt.decorations.avatar_video.frame = Some(frame());
            app.play_profile_media(true, cx);
            assert!(app.rt.decorations.background.frame.is_some());
            assert!(app.rt.decorations.avatar_video.frame.is_some());
            app.rt.steam.generation += 1;
            app.play_profile_media(true, cx);
            assert!(app.rt.decorations.background.frame.is_none());
            assert!(app.rt.decorations.avatar_video.frame.is_none());
            app.rt.decorations.background.frame = Some(frame());
            app.rt.decorations.avatar_video.frame = Some(frame());
            app.play_profile_media(false, cx);
            assert!(!app.rt.decorations.animating(id));
            assert!(app.rt.decorations.background.frame.is_none());
            assert!(app.rt.decorations.avatar_video.frame.is_none());
            app.motion = false;
            app.play_profile_media(true, cx);
            assert!(!app.rt.decorations.animating(id));
            app.motion = true;
            app.goto(P::Home);
            app.play_profile_media(true, cx);
            assert!(!app.rt.decorations.animating(id));
        })
    }

    #[gpui::test]
    fn nested_profiles_restore_their_own_offsets_and_reject_previous_sessions(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            let owner = 0x0110_0001_0000_0001;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(owner);
            app.goto(P::SteamProfile);
            app.show_steam_profile(owner + 1);
            app.scroll = 125.;
            app.show_steam_profile(owner + 2);
            app.scroll = 456.;
            app.goto(P::SteamProfile);
            app.go_back();
            assert_eq!(app.rt.decorations.friend, Some(owner + 2));
            assert_eq!(app.scroll, 456.);
            app.go_back();
            assert_eq!(app.rt.decorations.friend, Some(owner + 1));
            assert_eq!(app.scroll, 125.);
            app.show_steam_profile(owner + 3);
            app.rt.steam.generation += 1;
            app.go_back();
            assert!(app.rt.decorations.friend.is_none());
            assert!(app.current_visit().is_none());
            app.go_back();
            assert!(app.page == P::SteamProfile);
            assert_eq!(app.profile_id(), Some(owner));
        });
    }

    #[gpui::test]
    fn profile_history_matches_the_bounded_page_history(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            let owner = 0x0110_0001_0000_0001;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(owner);
            app.goto(P::Showcase);
            app.show_steam_profile(owner + 1);
            app.go_back();
            assert!(app.page == P::Showcase && app.rt.decorations.friend.is_none());
            for n in 1..=35 {
                app.show_steam_profile(owner + n);
            }
            assert_eq!(app.history.len(), 32);
            assert_eq!(app.rt.decorations.previous.len(), 32);
            for n in (3..35).rev() {
                app.go_back();
                assert_eq!(app.rt.decorations.friend, Some(owner + n));
            }
            assert!(app.rt.decorations.previous.is_empty());
        });
    }

    #[test]
    fn private_snapshot_replaces_all_public_fields_in_bounded_cache() {
        let mut profiles = Profiles::default();
        for id in 1..=13 {
            profiles.store(id, Details::default());
        }
        assert!(profiles.get(1).is_none());
        let html = r#"<script>g_rgProfileData = {"steamid":"13","personaname":"Alex","summary":"Hello"};</script>
        <div class="profile_header_content"><div class="header_real_name"><bdi>Real name</bdi></div>
        <div class="persona_level"><span class="friendPlayerLevelNum">23</span></div></div>
        <div class="profile_content"><div class="profile_in_game"><div class="profile_in_game_header">В сети</div></div></div>"#;
        profiles.store(13, public_info(13, html).unwrap().0);
        assert_eq!(profiles.get(13).unwrap().public.status, "В сети");
        let private = format!("{html}<div class='profile_private_info'>Закрыто</div>");
        profiles.store(13, public_info(13, &private).unwrap().0);
        assert_eq!(profiles.cache.len(), 12);
        let row = profiles.get(13).unwrap();
        assert_eq!(row.public.visibility, community::Visibility::Private);
        assert!(row.description.is_empty() && row.real.is_empty() && row.level.is_none());
        assert!(row.public.status.is_empty() && row.showcases.is_empty());
    }

    #[gpui::test]
    fn public_activity_opens_an_unowned_product_and_preserves_its_visitor(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            let visitor = 0x0110_0001_ffff_fffe;
            let game = 19_333_999;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(visitor - 1);
            app.show_steam_profile(visitor);
            let mut profile = Details::default();
            profile.public.visibility = community::Visibility::Public;
            profile.public.activity.push(community::Activity {
                app: game,
                title: "Test from public activity".into(),
                ..Default::default()
            });
            app.rt
                .decorations
                .cache
                .push_front((visitor, Instant::now(), profile));
            assert!(app.friend_activity_title(game + 1).is_none());
            app.rt.blocked_apps.insert(game);
            assert!(app.friend_activity_title(game).is_none());
            app.rt.blocked_apps.remove(&game);
            app.open_product(crate::studio::Product::Steam(game));
            let P::Game(i) = app.page else {
                panic!("game did not open")
            };
            assert!(!app.games[i].owned && app.games[i].steam == game);
            assert!(app.rt.opened.is_empty());
            app.go_back();
            assert_eq!(app.rt.decorations.friend, Some(visitor));
            app.rt.steam.generation += 1;
            assert!(app.friend_activity_title(game).is_none());
        });
    }

    #[test]
    fn private_xml_is_bound_to_the_correct_account() {
        let xml = br#"<profile><steamID64>42</steamID64><privacyState>friendsonly</privacyState></profile>"#;
        assert!(identity(42, xml).unwrap().private);
        assert!(identity(41, xml).is_none());
    }

    #[gpui::test]
    fn name_edits_require_confirmation_and_ignore_reconnected_sessions(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let owner = 0x0110_0001_ffff_fffe;
        // A send-only handle to an unconnected client with no CM transport or credentials.
        let client = dash_cm::SteamClient::new();
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.user = owner;
            app.rt.steam.id = Some(owner);
            app.rt.steam.name = "Player".into();
            app.rt.steam.persona = Some(client.persona());
            app.goto(P::Showcase);
            app.profile_action(0, cx);
            app.profile_action(EDIT_NAME, cx);
            let input = &mut app.rt.decorations.name.as_mut().unwrap().input;
            assert!(input.replace("Игрок 2", persona::NAME_LIMIT));
            app.profile_action(SAVE_NAME, cx);
            assert!(app.name_edit().unwrap().step == Step::Draft);
            app.profile_action(REVIEW_NAME, cx);
            app.profile_action(REVIEW_NAME, cx);
            assert!(app.name_edit().unwrap().step == Step::Review);
            app.profile_action(CANCEL_NAME, cx);
            assert!(app.name_edit().unwrap().step == Step::Draft);
            app.profile_action(REVIEW_NAME, cx);
            app.profile_action(SAVE_NAME, cx);
            assert!(app.name_edit().unwrap().step == Step::Sending);
            assert_eq!(app.rt.steam.name, "Player");
            let next_session = dash_cm::SteamClient::new();
            app.rt.steam.persona = Some(next_session.persona());
            app.name_result(owner, &client.persona(), "Игрок 2", Ok("Игрок 2".into()));
            assert!(app.name_edit().is_none());
            assert_eq!(app.rt.steam.name, "Player");
            app.profile_action(EDIT_NAME, cx);
            let edit = app.rt.decorations.name.as_mut().unwrap();
            edit.input.replace("Игрок 3", persona::NAME_LIMIT);
            edit.step = Step::Sending;
            let visit = app.profile_visit(owner);
            app.rt.decorations.invalidate(owner);
            let ticket = app.rt.decorations.begin_load(visit).unwrap();
            app.name_result(
                owner,
                &next_session.persona(),
                "Игрок 3",
                Ok("Игрок 3".into()),
            );
            assert_eq!(app.rt.steam.name, "Игрок 3");
            assert_eq!(app.rt.name, "Игрок 3");
            assert!(app.name_edit().unwrap().step == Step::Saved);
            let stale = Details {
                name: "Player".into(),
                level: Some(42),
                ..Default::default()
            };
            assert!(app.store_profile_details(ticket, stale));
            let data = app.rt.decorations.get(owner).unwrap();
            assert_eq!(data.name, "Игрок 3");
            assert_eq!(data.level, Some(42));
        });
    }

    #[gpui::test]
    fn profile_navigation_separates_viewing_from_editing(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(123);
            app.rt.contacts[0].store = Store::Steam;
            app.rt.contacts[0].id = 456;
            app.popup = D::Friend(0);
            app.profile_action(9, cx);
            assert!(app.page != P::Showcase && app.rt.decorations.friend.is_none());
            app.rt.contacts[0].id = 76561197960265739;
            app.profile_action(9, cx);
            assert!(app.page == P::Showcase && app.popup == D::None);
            assert_eq!(app.profile_id(), Some(76561197960265739));
            for n in [0, 1, 2, 3, 4, 5, 12, 13, EDIT_NAME, REVIEW_NAME, SAVE_NAME] {
                app.profile_action(n, cx)
            }
            assert!(
                app.rt.opened.is_empty()
                    && !app.rt.decorations.editing
                    && app.name_edit().is_none()
            );
            assert!(app.popup == D::None);
            app.goto(P::Showcase);
            app.profile_action(0, cx);
            assert!(app.rt.decorations.editing);
            for page in [P::Showcase, P::SteamProfile] {
                app.goto(page);
                for n in [1, 2, 3, 4, 12, 13] {
                    app.profile_action(n, cx);
                }
                assert!(app.rt.opened.is_empty() && app.popup == D::None && app.page == page);
            }
        });
    }

    #[test]
    fn vanity_urls_never_redirect_to_another_profile_or_host() {
        let vanity_path = |id, bytes: &[u8]| identity(id, bytes).and_then(|info| info.path);
        let sample = |slug: &str| {
            format!("<profile><steamID64>123</steamID64><customURL><![CDATA[{slug}]]></customURL></profile>")
        };
        assert_eq!(
            vanity_path(123, sample("Name_1-A").as_bytes()).as_deref(),
            Some("/id/Name_1-A/?l=russian")
        );
        assert!(vanity_path(456, sample("okay").as_bytes()).is_none());
        for value in [
            "../other",
            "another?e=one",
            "//fake.test",
            "",
            "name%2Fother",
        ] {
            assert!(vanity_path(123, sample(value).as_bytes()).is_none());
        }
    }

    #[test]
    fn community_headers_are_bound_to_the_requested_profile() {
        let html = r#"<script>g_rgProfileData = {"steamid":"123","personaname":"Alex","summary":"Hello<br><a href='https://invalid'>Steam</a> &amp; DASH"};</script>
        <div class="profile_header_content"><div class="playerAvatarAutoSizeInner"><source srcset="https://avatars.fastly.steamstatic.com/a.jpg"></div>
        <div class="header_real_name ellipsis"><bdi>Имя</bdi><div class="header_location"><img src="xx">Berlin</div></div>
        <div class="persona_level"><span class="friendPlayerLevelNum">23</span></div>"#;
        assert!(public_info(1, html).is_none());
        let (row, avatar) = public_info(123, html).unwrap();
        assert_eq!(row.name, "Alex");
        assert_eq!(row.description, "Hello\nSteam & DASH");
        assert_eq!(row.real, "Имя");
        assert_eq!(row.location, "Berlin");
        assert_eq!(row.level, Some(23));
        assert!(avatar.ends_with("a.jpg"));
    }
    #[test]
    fn public_bio_preserves_editor_length_and_line_breaks_without_exposing_spoilers() {
        let read = |summary: &str| {
            let data =
                serde_json::json!({"steamid": "123", "personaname": "A", "summary": summary});
            let html = format!(
                r#"<script>g_rgProfileData = {data};</script><div class="profile_header_content"></div>"#
            );
            public_info(123, &html).unwrap().0.description
        };
        let limit = community_edit::SUMMARY_LIMIT;
        let long = "я".repeat(limit - 1) + "🙂";
        assert_eq!(read(&long), long);
        assert_eq!(read(&(long.clone() + "X")), long + "…");
        let many = "Игра<br>".repeat(600) + "Финал";
        assert_eq!(read(&many), many.replace("<br>", "\n"));
        let bio = "  Вечер<br />\r\n<br>\tКлуб &amp; <a href='https://invalid'>Steam</a>\r\n<img class='emoticon' alt=':ok:'> <span class='bb_spoiler'>секрет<br>тоже</span> [spoiler]ещё[/spoiler]";
        assert_eq!(
            read(bio),
            "  Вечер\n\n\tКлуб & Steam\n:ok: [спойлер] [спойлер]"
        );
        assert!(read(&"X".repeat(128 * 1024 + 1)).is_empty());
    }

    #[test]
    fn late_cosmetics_do_not_overwrite_identity_or_restore_private_media() {
        let mut d = Details {
            name: "Renamed".into(),
            ..Default::default()
        };
        let mut media = DecorationMedia::default();
        media.backdrop.poster = Some("poster".into());
        media.apply(&mut d);
        assert_eq!(d.name, "Renamed");
        assert_eq!(d.backdrop.poster.as_deref(), Some("poster"));
        let mut d = Details::default();
        d.public.visibility = community::Visibility::Private;
        let mut media = DecorationMedia::default();
        media.frame.poster = Some("frame".into());
        media.apply(&mut d);
        assert!(d.frame.poster.is_none());
    }

    #[test]
    fn profile_assets_are_scoped_to_steam() {
        for path in [
            "items/1/../a.gif",
            "items/1/file.svg",
            "items/1/a.gif?other",
            "https://external.test/a.gif",
            "items/1/a%5c.gif",
        ] {
            assert!(dash_cm::wardrobe::image(path).is_none());
        }
        assert!(dash_cm::wardrobe::image("items/702670/abcd_small.gif")
            .unwrap()
            .starts_with("https://shared.fastly.steamstatic.com/community_assets/images/"));
    }
}
