//! Steam Community's profilev2 layout, in logical pixels inside the DASH page.
use super::*;
use crate::profile::{
    community::{Badge, Overview, Visibility},
    Details,
};
use crate::view::product_page::{lines, paragraph};

mod activity;
mod comments;
mod guides;
mod photos;
mod recommendations;
mod shelves;
pub(super) mod sidebar;

const INK: u32 = 0xc4c4c4;
const CARD: u32 = 0x0000004d;
const SURFACE: u32 = 0x222330;
const BACK_WIDTH: f32 = 109.;
const BACK_HEIGHT: f32 = 38.;
pub(in crate::view) const BACK_SPACE: f32 = BACK_WIDTH + 16.;

pub(in crate::view) fn profile_back(id: &'static str, x: f32, y: f32, cx: &mut Cx) -> Button {
    click(
        id,
        rect(x, y, BACK_WIDTH, BACK_HEIGHT)
            .rounded_full()
            .bg(rgba(0x111111bf))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(icon("back", 18., WHITE))
            .child(font("Назад", 14., MED, WHITE)),
        A::Back,
        cx,
    )
    .hover(|s| s.bg(rgb(HOVER)))
}

struct Columns {
    frame: f32,
    left: f32,
    side: f32,
    stacked: bool,
}

impl Columns {
    // The avatar frame extends 10% above and to the left of the portrait.
    // Use the outer margin whenever possible, leaving the full header intact.
    fn header_offset(&self, w: f32) -> f32 {
        let gutter = ((w - self.frame) / 2.).floor();
        if gutter >= page_padding(w) + BACK_WIDTH {
            0.
        } else {
            34.
        }
    }

    fn new(w: f32) -> Self {
        let frame = w.min(976.);
        let stacked = frame <= 770.;
        let inner = frame - 24.;
        let side = if stacked {
            inner
        } else {
            (frame * 0.32).round().min(288.)
        };
        let left = if stacked { inner } else { inner - side - 12. };
        Self {
            frame,
            left,
            side,
            stacked,
        }
    }
}

// A 32px button plus a 6px gap. Keep both controls inside Steam's action row.
const CONTROL: f32 = 32.;
const STRIDE: f32 = CONTROL + 6.;

fn icon_button(id: &'static str, x: f32, y: f32, name: &str, action: A, cx: &mut Cx) -> Button {
    click(
        id,
        rect(x, y, CONTROL, CONTROL)
            .rounded(px(5.))
            .bg(rgba(0xffffff1c))
            .child(glyph(8., CONTROL / 2., name, 16., WHITE)),
        action,
        cx,
    )
    .hover(|s| s.bg(rgba(0xffffff35)))
}

pub(super) fn heading(w: f32, title: &str, accent: Option<u32>) -> Div {
    let (a, b) = match accent {
        None | Some(0x32ffc1) => (0x73adb83f, 0x2b2d44ed),
        Some(tint) => ((tint << 8) | 0x45, (tint << 8) | 0x0c),
    };
    fade(w, 40., 90., a, b, 0.9).rounded_t(px(6.)).child(label(
        10.,
        20.,
        w - 20.,
        title.to_owned(),
        16.,
        REG,
        WHITE,
    ))
}

pub(super) fn artwork(url: &str, w: f32, h: f32, badge: bool) -> Div {
    let placeholder = move || {
        if h < 22. {
            return div().into_any_element();
        }
        let name = if badge { "trophy" } else { "steam" };
        rect(0., 0., w, h)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(name, 22., MUTED))
            .into_any_element()
    };
    let mut tile = rect(0., 0., w, h).rounded(px(4.)).overflow_hidden();
    if !badge {
        tile = tile.bg(rgb(HOVER));
    }
    if url.is_empty() {
        return tile.child(placeholder());
    }
    let key = (url.to_owned(), false);
    let art = img(move |win: &mut Window, cx: &mut App| wardrobe::cached(&key, win, cx));
    tile.child(
        art::framed(art, w, h, 4.)
            .object_fit(ObjectFit::Contain)
            .with_loading(placeholder)
            .with_fallback(placeholder),
    )
}

pub(super) fn badge_art(item: &Badge, _index: usize, size: f32) -> Div {
    let art = artwork(&item.image, size, size, true);
    #[cfg(feature = "previews")]
    let art = if item.image.is_empty() {
        let (symbol, tint) = match _index {
            0 => ("trophy", 0xf0bf68),
            1 => ("calendar", 0x92cafa),
            2 => ("gift", 0xa2da8a),
            _ => ("people", 0xc3acff),
        };
        rect(0., 0., size, size)
            .rounded_full()
            .bg(rgba((tint << 8) | 0x1e))
            .border_1()
            .border_color(rgba((tint << 8) | 0x45))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(symbol, 25., tint))
    } else {
        art
    };
    art
}

fn badge_card(badge: &Badge, x: f32, y: f32, w: f32, h: f32, size: f32) -> Div {
    let left = size + 16.;
    let mid = h / 2.;
    rect(x, y, w, h)
        .rounded(px(5.))
        .bg(rgba(CARD))
        .child(rect(8., mid - size / 2., size, size).child(badge_art(badge, 0, size)))
        .child(label(
            left,
            if badge.detail.is_empty() {
                mid
            } else {
                mid - 9.
            },
            w - left - 6.,
            badge.title.clone(),
            13.,
            REG,
            WHITE,
        ))
        .child(label(
            left,
            mid + 9.,
            w - left - 6.,
            badge.detail.clone(),
            12.,
            REG,
            INK,
        ))
}

fn level_ring(x: f32, y: f32, level: u32) -> Div {
    let tint = [
        0x9b9b9b, 0xc02942, 0xd95b43, 0xfecc23, 0x467a3c, 0x4e8ddb, 0x7652c9, 0xc252c9, 0x542a83,
        0x975979,
    ][(level / 10 % 10) as usize];
    rect(x, y, 32., 32.)
        .rounded_full()
        .border_2()
        .border_color(rgb(tint))
        .flex()
        .items_center()
        .justify_center()
        .child(font(
            level.to_string(),
            if level > 999 { 10. } else { 14. },
            REG,
            WHITE,
        ))
}

fn empty(x: f32, y: f32, w: f32, icon: &str, title: &str, detail: &str) -> Div {
    panel(x, y, w, 105., 14.)
        .child(glyph(22., 52., icon, 23., SOFT))
        .child(label(64., 38., w - 80., title.to_owned(), 17., MED, WHITE))
        .child(label(64., 66., w - 80., detail.to_owned(), 14., REG, MUTED))
}

impl Launcher {
    pub(super) fn friend_contact(&self, id: u64) -> Option<usize> {
        self.rt
            .contacts
            .iter()
            .position(|f| f.id == id && f.store == Store::Steam)
            .or_else(|| {
                self.rt
                    .contacts
                    .iter()
                    .position(|f| f.linked_steam == Some(id))
            })
    }

    pub(super) fn uses_steam_wallpaper(&self) -> bool {
        self.on_steam_profile()
            || (self.page == P::Showcase
                && self.rt.decorations.editing
                && self.rt.steam.id.is_some())
    }

    // The root owns the wallpaper. In a shared game transition the outgoing
    // profile instead belongs to the transition canvas, behind the game cover.
    pub(crate) fn steam_profile_backdrop(&self, w: f32, h: f32) -> Option<Stateful<Div>> {
        if !self.uses_steam_wallpaper() || self.studio.flight.is_some() {
            return None;
        }
        let mut wallpaper = self.profile_wallpaper(w, h);
        if !self.on_steam_profile() {
            // Keep the editor legible, leaving the artwork under the menu
            // at the same brightness as on the public profile.
            let top = self.studio.inset[1];
            wallpaper = wallpaper.child(rect(0., top, w, h - top).bg(rgba(0x0d1117aa)));
        }
        // The editor preview can show the same media in a separate GPUI scope.
        Some(wallpaper.id("steam-wallpaper"))
    }

    fn profile_wallpaper(&self, w: f32, h: f32) -> Div {
        let surface = fade(w, h, 155., 0x223444ff, 0x101419ff, 1.);
        let Some(id) = self.profile_id() else {
            return surface;
        };
        let details = self.rt.decorations.get(id);
        if details.is_some_and(|p| p.public.visibility == Visibility::Private) {
            return fade(w, h, 155., 0x19282eff, 0x101419ff, 1.);
        }
        if let Some(media) = self.profile_media(id, Slot::Background, w, h, 0.) {
            return surface.child(media);
        }
        #[cfg(feature = "previews")]
        if details.is_some_and(|p| p.public.visibility == Visibility::Public)
            && !self
                .wardrobe_state()
                .is_some_and(|s| s.owner == id && s.hides_art(Slot::Background))
        {
            return surface.child(picture("rdr2", Hero, w, h, 0.));
        }
        surface
    }

    pub(super) fn visitor(&self, mut page: Div, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let upper = self.rt.prefs.top_nav;
        let inset = if upper { 0. } else { CAPTION_HEIGHT };
        if self.studio.flight.is_some() {
            let [side, top] = self.studio.inset;
            let left = if upper { 0. } else { side };
            page = page.child(
                self.profile_wallpaper(w + left, h + top)
                    .left(px(-left))
                    .top(px(self.scroll - top)),
            );
        }
        let back = profile_back("profile-back", page_padding(w), inset + 7., cx);
        let Some(id) = self.profile_id() else {
            return (
                page.child(back).child(empty(
                    12.,
                    inset + 57.,
                    w - 24.,
                    "steam",
                    "Аккаунт отключён",
                    "Выберите аккаунт Steam в профиле DASH.",
                )),
                h,
            );
        };
        let details = self.rt.decorations.get(id);
        if let (Some(album), Some(data)) = (self.profile_gallery(), details) {
            return self.album_view(page, album, data, w, h, inset, cx);
        }
        if let (Some(shelf), Some(data)) = (self.profile_shelf(), details) {
            return self.shelf_view(page, shelf, data, w, h, inset, cx);
        }
        let cols = Columns::new(w);
        let header_top = inset + cols.header_offset(w);
        let frame = cols.frame;
        let x = ((w - frame) / 2.).floor();
        let private = details.is_some_and(|p| p.public.visibility == Visibility::Private);
        let visible = details.filter(|d| d.public.visibility == Visibility::Public);
        let allowed = self.profile_game_filter();
        let (header, height) = self.community_header(id, &cols, details, &allowed, cx);
        let first = header_top + height + 12.;
        let mut feed = rect(x + 12., 0., cols.left, h);
        let mut y = first;
        if let Some(data) = visible {
            let (side, side_h) =
                self.community_sidebar(id, data, cols.side, cols.stacked, &allowed, cx);
            feed = feed.child(
                side.left(px(if cols.stacked { 0. } else { cols.left + 12. }))
                    .top(px(first)),
            );
            if cols.stacked && side_h > 0. {
                y += side_h + 12.;
            }
            (feed, y) =
                self.showcase_sections(feed, cols.left, h, y, &data.showcases, &allowed, cx);
            (feed, y) = self.community_activity(feed, cols.left, y, data, &allowed, cx);
            y = y.max(first + side_h);
        }
        let end = (y + if private { 120. } else { 64. }).max(h);
        let panel = visible.and_then(|d| d.panel).unwrap_or(SURFACE);
        let alpha = visible.and_then(|d| d.panel_alpha).unwrap_or(237);
        let accent = visible.and_then(|d| d.accent).unwrap_or(0x32ffc1);
        let depth = end;
        let mut base = rect(x, 0., frame, depth).bg(rgba((panel << 8) | u32::from(alpha)));
        if private {
            base = base.child(fade(
                frame,
                height + header_top,
                0.,
                0x1f4a4ef0,
                0x1c282bff,
                1.,
            ));
        } else {
            // Opposing washes meet at the seam between the header and columns.
            let right = if accent == 0x32ffc1 {
                0x6d262c4d
            } else {
                (accent << 8) | 0x28
            };
            let wash_h = depth.min(780.);
            base = base
                .child(fade(frame, wash_h, 122., (accent << 8) | 0x1b, 0, 0.58))
                .child(fade(frame, wash_h, 238., right, 0, 0.52));
        }
        (
            page.child(base.child(header.top(px(header_top))))
                .child(feed)
                .child(back),
            end,
        )
    }

    fn community_header(
        &self,
        id: u64,
        cols: &Columns,
        details: Option<&Details>,
        allowed: &dyn Fn(u32, &str) -> bool,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let w = cols.frame;
        let public = details.filter(|d| d.public.visibility == Visibility::Public);
        let info = public.map(|d| &d.public);
        let level = public.and_then(|d| d.level);
        let badge = info.and_then(|p| {
            p.badges
                .iter()
                .find(|b| b.favorite && visible_badge(b, allowed))
        });
        let has_panel = level.is_some() || badge.is_some();
        let owner = self.page == P::SteamProfile && self.rt.steam.id == Some(id);
        let contact = self.friend_contact(id);
        let friend = contact.filter(|&i| {
            self.rt.decorations.friend == Some(id) && self.rt.contacts[i].store == Store::Steam
        });
        let chat = self.rt.decorations.friend.is_some()
            && self.rt.steam.connected()
            && self.rt.steam.people.contains_key(&id);
        let edit = owner && public.is_some();
        let retry = details.is_some_and(|p| p.public.visibility == Visibility::Unavailable);
        let tools = public.is_some();
        // A private page can become public while open. Keep refresh available
        // without exposing the mini-profile or the owner's editing controls.
        let refresh = details.is_some() && (!retry || chat || friend.is_some());
        let action_row = friend.is_some() || chat || details.is_some();
        let compact = cols.stacked;
        let left = if compact { 210. } else { 226. };
        let right = w - 12. - cols.side;
        let tw = (if compact { w - 24. } else { right - 18. }) - left;
        let expanded = self.rt.decorations.expanded_summary == Some(id);
        let summary_lines = public
            .filter(|p| !p.description.is_empty())
            .map_or(0, |p| lines(&p.description, tw, 13., REG, cx));
        let shown = if expanded {
            summary_lines
        } else {
            summary_lines.min(3)
        };
        let extra = (shown.saturating_sub(3) as f32) * 18.;
        let mut height = 224. + extra;
        if compact && has_panel {
            height += 82.;
        }
        if compact && action_row {
            height += 42.;
        }
        let mut header = rect(0., 0., w, height);
        let name = details
            .filter(|d| !d.name.is_empty())
            .map(|d| d.name.clone())
            .or_else(|| contact.map(|i| self.rt.contacts[i].name.clone()))
            .or_else(|| {
                (owner && !self.rt.steam.name.is_empty()).then(|| self.rt.steam.name.clone())
            })
            .unwrap_or_else(|| "Профиль Steam".to_owned());
        let face = self
            .steam_portrait_with_radius(id, 162., 5.)
            .unwrap_or_else(|| {
                let bg = rect(0., 0., 162., 162.).rounded(px(5.)).bg(rgb(0x283642));
                #[cfg(feature = "previews")]
                if self.snapshot.is_some() {
                    return bg.child(picture(
                        if owner { "hollow-knight" } else { "hades" },
                        Face,
                        162.,
                        162.,
                        5.,
                    ));
                }
                if let Some(i) = contact {
                    return bg.child(self.avatar(i, 162., false));
                }
                bg.child(glyph(49., 81., "person", 64., INK))
            });
        let (_, _, tint) = self.community_status(id, info, allowed);
        header = header.child(
            rect(24., 34., 166., 166.)
                .rounded(px(6.))
                .bg(rgb(tint))
                .child(rect(2., 2., 162., 162.).child(face)),
        );
        header = header.child(label(left, 54., tw, name, 24., FontWeight::LIGHT, WHITE));
        if let Some(data) = public {
            let mut meta = row()
                .absolute()
                .left(px(left))
                .top(px(74.))
                .w(px(tw))
                .gap(px(7.))
                .overflow_hidden();
            if !data.real.is_empty() {
                meta = meta.child(font(data.real.clone(), 13., REG, INK).truncate());
            }
            if !data.public.flag.is_empty() {
                meta = meta.child(
                    div()
                        .relative()
                        .flex_none()
                        .w(px(16.))
                        .h(px(11.))
                        .child(artwork(&data.public.flag, 16., 11., true)),
                );
            }
            meta = meta.child(font(data.location.clone(), 13., REG, INK).truncate());
            header = header.child(meta);
            if !data.description.is_empty() {
                header = header.child(
                    paragraph(&data.description, tw, 13., 18., shown, INK)
                        .left(px(left))
                        .top(px(110.)),
                );
                if summary_lines > 3 {
                    let link = label(
                        left,
                        185. + extra,
                        96.,
                        if expanded {
                            "Свернуть"
                        } else {
                            "Подробнее"
                        },
                        13.,
                        REG,
                        WHITE,
                    );
                    header = header.child(
                        click(
                            "steam-more-info",
                            link,
                            action(crate::profile::TOGGLE_SUMMARY),
                            cx,
                        )
                        .hover(|style| style.underline()),
                    );
                }
            } else if let Some(year) = data.public.member_since {
                header = header.child(label(
                    left,
                    119.,
                    tw,
                    format!("В Steam с {year} года"),
                    13.,
                    REG,
                    INK,
                ));
            }
        } else {
            let (msg, color) = match details {
                Some(d) if d.public.visibility == Visibility::Private => {
                    ("Профиль скрыт", 0x50a3ac)
                }
                Some(_) => ("Профиль недоступен", INK),
                None => ("Загружаем профиль…", INK),
            };
            header = header.child(label(left, 113., tw, msg, 17., REG, color));
        }
        let rx = if compact { 24. } else { right };
        let ry = if compact { height - 82. } else { 34. };
        if let Some(n) = level {
            let mid = ry + if compact { 35. } else { 20. };
            header = header
                .child(label(
                    rx,
                    mid,
                    104.,
                    "Уровень",
                    24.,
                    FontWeight::LIGHT,
                    WHITE,
                ))
                .child(level_ring(rx + 105., mid - 16., n));
        }
        if let Some(item) = badge {
            let offset = if compact && level.is_some() { 150. } else { 0. };
            let by = ry + if compact || level.is_none() { 0. } else { 53. };
            let width = if compact { w - 48. - offset } else { cols.side };
            let card = badge_card(item, rx + offset, by, width, 70., 54.);
            header = header.child(sidebar::shelf_link(
                card,
                "profile-favorite-badge",
                id,
                crate::profile::shelves::Kind::Badges,
                cx,
            ));
        }
        let y = if compact {
            212. + extra
        } else if has_panel || tools {
            170.
        } else {
            34.
        };
        let actions_right = if compact { w - 24. } else { w - 12. };
        if tools {
            header = header.child(icon_button(
                "steam-mini",
                actions_right - CONTROL - STRIDE,
                y,
                "person",
                A::Show(D::SteamMini),
                cx,
            ));
        }
        if refresh {
            header = header.child(icon_button(
                "refresh-steam-page",
                actions_right - CONTROL,
                y,
                "refresh",
                action(6),
                cx,
            ));
        }
        if let Some(i) = friend {
            header = header.child(self.friend_quick_controls(i, rx, y - 2., cx));
        } else if chat || edit || retry {
            let title = if chat {
                "Написать сообщение"
            } else if edit {
                "Редактировать профиль"
            } else {
                "Повторить"
            };
            let room = actions_right
                - rx
                - if tools {
                    2. * STRIDE
                } else if refresh {
                    STRIDE
                } else {
                    0.
                };
            let bw = if compact {
                room
            } else if edit {
                room.min(196.)
            } else if chat {
                room.min(173.)
            } else {
                106.
            };
            let button = rect(rx, y, bw, 32.)
                .rounded(px(5.))
                .bg(rgba(0xffffff1c))
                .flex()
                .items_center()
                .justify_center()
                .child(font(
                    title,
                    if bw < 182. && edit { 13. } else { 14. },
                    REG,
                    WHITE,
                ));
            let btn = if edit {
                button
                    .id("steam-profile-edit")
                    .cursor_pointer()
                    .on_click(cx.listener(move |me, _, _, cx| {
                        if me.page == P::SteamProfile && me.rt.steam.id == Some(id) {
                            me.goto(P::Showcase);
                            me.begin_steam_editor(true, crate::profile::editor::Tab::General, cx);
                            cx.notify();
                        }
                    }))
            } else if chat {
                click(
                    "visit-chat",
                    button,
                    A::Ui(Cmd::Message(Store::Steam, id)),
                    cx,
                )
            } else {
                click("visitor-retry", button, action(6), cx)
            };
            header = header.child(btn.hover(|s| s.bg(rgba(0xffffff35))));
        }
        (header, height)
    }
}

fn visible_badge(badge: &Badge, allowed: &dyn Fn(u32, &str) -> bool) -> bool {
    badge.app == 0 || allowed(badge.app, &badge.title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn profile_back_clears_the_avatar_frame_in_both_navigation_layouts() {
        for width in 640..=1900 {
            let w = width as f32;
            let cols = Columns::new(w);
            let avatar_left = ((w - cols.frame) / 2.).floor() + 24. + 2. - 16.2;
            let avatar_top = cols.header_offset(w) + 34. + 2. - 16.2;
            // Both the portrait and button receive the same caption inset.
            assert!(
                page_padding(w) + BACK_WIDTH + 8. <= avatar_left
                    || 7. + BACK_HEIGHT + 8. <= avatar_top,
                "width {width}"
            );
        }
        assert_eq!(Columns::new(722.).header_offset(722.), 34.);
        assert_eq!(Columns::new(1440.).header_offset(1440.), 0.);
    }

    #[gpui::test]
    fn owner_presence_and_badges_do_not_disclose_a_private_game(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, _| {
            let id = 0x0110_0001_0000_0003;
            a.rt = crate::runtime::Runtime::preview();
            a.rt.steam.id = Some(id);
            a.goto(P::SteamProfile);
            let game = a.games.iter().find(|g| g.steam > 0).unwrap();
            let badge = Badge {
                app: game.steam,
                ..Default::default()
            };
            let mut profile = Overview {
                in_game: game.title.clone(),
                ..Default::default()
            };
            a.rt.prefs.private.insert(game.uid.clone());
            let allowed = a.profile_game_filter();
            assert!(!visible_badge(&badge, &allowed));
            assert!(visible_badge(&Badge::default(), &allowed));
            for app in [0, badge.app] {
                profile.in_game_app = app;
                let (status, game, _) = a.community_status(id, Some(&profile), &allowed);
                assert!(game.is_empty());
                assert_eq!(status, "В сети");
            }
        });
    }

    #[::core::prelude::v1::test]
    fn community_columns_align_with_the_header() {
        let desktop = Columns::new(1450.);
        assert_eq!(
            (desktop.frame, desktop.left, desktop.side),
            (976., 652., 288.)
        );
        for w in [650., 770., 771., 840., 910., 975., 976., 1150.] {
            let c = Columns::new(w);
            assert!(c.frame <= w);
            if c.stacked {
                assert_eq!(c.left, c.side);
                assert_eq!(c.left + 24., c.frame);
            } else {
                assert_eq!(c.left + 36. + c.side, c.frame);
                assert!(c.left >= 480. && c.side >= 246.);
            }
        }
    }
}
