//! Public Steam reviews and game showcases sometimes contain only a capsule
//! and an app ID. Resolve names in one bounded request, outside the catalog.
use super::{community::Visibility, Cx, Launcher, Visit};
use crate::native;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub(crate) const LIMIT: usize = 48;
type Names = HashMap<u32, String>;

pub(crate) fn fetch(apps: &[u32]) -> Names {
    if apps.is_empty() || apps.len() > LIMIT {
        return Names::new();
    }
    let country = native::windows_country()
        .filter(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
        .unwrap_or_else(|| "US".into());
    let ids = apps
        .iter()
        .map(|app| json!({"appid": app}))
        .collect::<Vec<_>>();
    let request = json!({"ids":ids, "context":{"language":"russian",
        "country_code":country.to_ascii_uppercase()}, "data_request":{}});
    let query =
        url::form_urlencoded::byte_serialize(request.to_string().as_bytes()).collect::<String>();
    let url = format!("/IStoreBrowseService/GetItems/v1/?input_json={query}");
    const CAP: usize = 512 * 1024;
    native::fetch_progress("api.steampowered.com", &url, false, Some(CAP + 1), |_| {})
        .filter(|data| data.len() <= CAP)
        .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
        .and_then(|data| {
            data["response"]["store_items"]
                .as_array()
                .map(|rows| parse(apps, rows))
        })
        .unwrap_or_default()
}

fn parse(apps: &[u32], rows: &[Value]) -> Names {
    let mut names = Names::new();
    for row in rows.iter().take(LIMIT) {
        if row["item_type"] != 0 || row["success"] != 1 || row["appid"] != row["id"] {
            continue;
        }
        let Some(app) = row["appid"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|id| *id != 0 && apps.contains(id))
        else {
            continue;
        };
        let Some(name) = row["name"].as_str().map(str::trim).filter(|s| {
            !s.is_empty()
                && s.len() <= 512
                && !s.contains(char::is_control)
                && !s.contains(['<', '>'])
        }) else {
            continue;
        };
        names.entry(app).or_insert_with(|| name.to_owned());
    }
    names
}

impl Launcher {
    // A profile may already be cached by a friend popup. Only look up its
    // capsules when the full public profile is opened, once per cache entry.
    fn begin_showcase_titles(&mut self) -> Option<(Visit, u64, Vec<u32>)> {
        let (visit, data) = self.public_profile_visit()?;
        if data.showcase_lookup.is_some() || data.showcases.is_empty() {
            return None;
        }
        let mut apps = Vec::new();
        {
            let visible = self.profile_game_filter();
            let games = data
                .showcases
                .iter()
                .filter(|s| s.kind.is_game())
                .flat_map(|s| &s.items);
            let mut seen: HashSet<_> = games
                .clone()
                .filter(|i| !i.title.is_empty())
                .map(|i| i.app)
                .chain(
                    data.public
                        .activity
                        .iter()
                        .filter(|i| !i.title.is_empty())
                        .map(|i| i.app),
                )
                .collect();
            for item in games {
                if item.unnamed_capsule() && seen.insert(item.app) && visible(item.app, "") {
                    apps.push(item.app);
                }
            }
            // These names are available through profile_title_if_visible already.
            if !apps.is_empty() {
                let mut missing: HashSet<_> = apps.iter().copied().collect();
                for game in &self.games {
                    if !game.title.is_empty() {
                        missing.remove(&game.steam);
                    }
                }
                apps.retain(|id| missing.contains(id));
                apps.truncate(LIMIT);
            }
        }
        let profiles = &mut self.rt.decorations;
        profiles.revision = profiles.revision.wrapping_add(1);
        let ticket = profiles.revision;
        let (_, _, data) = profiles.cache.iter_mut().find(|r| r.0 == visit.friend)?;
        data.showcase_lookup = Some(ticket);
        (!apps.is_empty()).then_some((visit, ticket, apps))
    }

    fn finish_showcase_titles(&mut self, visit: Visit, ticket: u64, names: Names) -> bool {
        if names.is_empty() || !self.visit_matches(visit) {
            return false;
        }
        let Some((_, _, data)) = self
            .rt
            .decorations
            .cache
            .iter_mut()
            .find(|r| r.0 == visit.friend)
        else {
            return false;
        };
        if data.showcase_lookup != Some(ticket) || data.public.visibility != Visibility::Public {
            return false;
        }
        // Keep names on the original slots. The normal profile filter then
        // checks title aliases as well as IDs before rendering or navigating.
        let mut changed = false;
        for item in data
            .showcases
            .iter_mut()
            .filter(|s| s.kind.is_game())
            .flat_map(|s| &mut s.items)
        {
            if item.unnamed_capsule() {
                if let Some(name) = names.get(&item.app) {
                    item.title.clone_from(name);
                    changed = true;
                }
            }
        }
        changed
    }

    pub(super) fn resolve_showcase_titles(&mut self, cx: &mut Cx) {
        let Some((visit, ticket, apps)) = self.begin_showcase_titles() else {
            return;
        };
        let job = cx.background_executor().spawn(async move { fetch(&apps) });
        cx.spawn(async move |weak, cx| {
            let names = job.await;
            let _ = weak.update(cx, |app, cx| {
                if app.finish_showcase_titles(visit, ticket, names) {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        profile::{showcases, Details},
        studio::Product,
        P,
    };
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;

    const OWNER: u64 = 0x0110_0001_0000_0003;
    const FRIEND: u64 = OWNER + 1;
    const APP: u32 = 19_333_999;

    #[test]
    fn browse_names_match_by_id_and_exclude_packages() {
        let names = parse(
            &[42, 43],
            &[
                json!({"id":42,"appid":42,"item_type":1,"success":1,"name":"Package"}),
                json!({"id":43,"appid":42,"item_type":0,"success":1,"name":"Mismatch"}),
                json!({"id":42,"appid":42,"item_type":0,"success":1,"name":"<b>"}),
                json!({"id":42,"appid":42,"item_type":0,"success":0,"name":"Failed"}),
                json!({"id":44,"appid":44,"item_type":0,"success":1,"name":"Foreign"}),
                json!({"id":43,"appid":43,"item_type":0,"success":1,"name":" Game "}),
                json!({"id":43,"appid":43,"item_type":0,"success":1,"name":"Duplicate"}),
            ],
        );
        assert_eq!(names, Names::from([(43, "Game".into())]));
    }

    fn profile() -> Details {
        let capsule = |app, image, class: &str| {
            format!(
                r#"
            <div class="most_played_app {class}" data-appid="{app}">
            <img src="https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{image}/library_600x900.jpg?t=4" />
            </div>"#
            )
        };
        let slots = [
            capsule(APP, APP, ""),
            capsule(APP, APP, ""),
            capsule(APP + 1, APP + 1, "app_has_adult_content"),
            capsule(APP + 2, APP, ""),
            capsule(APP + 3, APP + 3, ""),
            capsule(APP + 4, APP + 4, ""),
        ]
        .concat();
        let mut profile = Details::default();
        profile.public.visibility = Visibility::Public;
        profile.showcases = showcases::parse(&format!(
            r#"
            <div class="profile_customization replay_showcase">
            <div class="profile_customization_header">Итоги года</div>
            <div class="profile_customization_block">{slots}</div></div>"#
        ));
        profile.showcases[0].items[5].title = "Already known".into();
        profile
    }

    #[gpui::test]
    fn replay_capsules_open_unowned_games_and_restore_the_visitor(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(OWNER);
            app.show_steam_profile(FRIEND);
            app.rt.decorations.store(FRIEND, profile());
            app.rt.blocked_apps.insert(APP + 3);
            let (visit, ticket, apps) = app.begin_showcase_titles().unwrap();
            assert_eq!(apps, [APP]);
            assert!(app.begin_showcase_titles().is_none());
            assert!(app.finish_showcase_titles(
                visit,
                ticket,
                Names::from([(APP, "Replay game".into())])
            ));
            let slots = &app.rt.decorations.get(FRIEND).unwrap().showcases[0].items;
            assert_eq!(slots[0].title, "Replay game");
            assert_eq!(slots[1].title, "Replay game");
            assert!(slots[2..5].iter().all(|i| i.title.is_empty()));
            assert_eq!(slots[5].title, "Already known");
            app.rt
                .blocked_names
                .insert(crate::model::recommendation_key("Replay game"));
            assert!(app.friend_activity_title(APP).is_none());
            app.rt.blocked_names.clear();
            app.scroll = 218.;
            app.open_product(Product::Steam(APP));
            let P::Game(i) = app.page else {
                panic!("game did not open")
            };
            assert!(!app.games[i].owned && app.games[i].steam == APP);
            app.go_back();
            assert_eq!(app.rt.decorations.friend, Some(FRIEND));
            assert_eq!(app.scroll, 218.);
        });
    }

    #[gpui::test]
    fn lookup_rejects_replaced_profiles_private_games_and_old_sessions(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(OWNER);
            app.goto(P::SteamProfile);
            app.rt.prefs.private.insert(format!("steam:{APP}"));
            let mut hidden = profile();
            hidden.public.visibility = Visibility::Private;
            app.rt.decorations.store(OWNER, hidden);
            assert!(app.begin_showcase_titles().is_none());
            app.rt.decorations.store(OWNER, profile());
            let (visit, old, apps) = app.begin_showcase_titles().unwrap();
            assert_eq!(apps, [APP + 3]);
            app.rt.decorations.store(OWNER, profile());
            let (_, fresh, _) = app.begin_showcase_titles().unwrap();
            let names = || Names::from([(APP + 3, "Stale".into())]);
            assert!(!app.finish_showcase_titles(visit, old, names()));
            app.rt.steam.generation += 1;
            assert!(!app.finish_showcase_titles(visit, fresh, names()));
            assert!(app.friend_activity_title(APP + 3).is_none());
        });
    }
}
