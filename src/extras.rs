//! DLC stays outside the games index. A store row is not a license or a runnable game.
use super::*;
use crate::{library::network, product_data::plain};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub const SIZE: usize = 12;
#[derive(Clone, Copy)]
pub enum Action {
    Open(u32),
    Page(u32, usize),
    Checkout(u32, u32),
    Verify(u32, u64),
}
pub struct Item {
    pub id: u32,
    pub name: String,
    pub blurb: String,
    pub art: Option<&'static str>,
    pub soundtrack: bool,
    pub price: Option<String>,
    pub discount: u32,
}
#[derive(Default)]
pub struct Catalog {
    pub parent: u32,
    pub title: String,
    pub ids: Vec<u32>,
    pub page: usize,
    pub items: Vec<Item>,
    pub busy: Option<Instant>,
    pub failed: bool,
}

fn app_id(v: &Value) -> Option<u32> {
    u32::try_from(v.as_u64()?)
        .ok()
        .filter(|n| library::is_steam_game_id(*n))
}

pub(crate) fn ids(app: u32, data: &Value) -> Vec<u32> {
    if !library::is_steam_game_id(app) || data["steam_appid"] != app || data["type"] != "game" {
        return vec![];
    }
    let mut seen = HashSet::new();
    data["dlc"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(app_id)
        .filter(|&id| id != app && seen.insert(id))
        .take(4096)
        .collect()
}
fn page_ids(ids: &[u32], page: usize) -> &[u32] {
    let start = page.saturating_mul(SIZE).min(ids.len());
    &ids[start..ids.len().min(start + SIZE)]
}
fn parse(app: u32, batch: &[u32], cc: &str, values: Vec<Value>) -> Vec<Item> {
    let mut items = HashMap::new();
    for row in values {
        let Some(id) = app_id(&row["appid"]) else {
            continue;
        };
        if row["success"] != 1
            || row["visible"] != true
            || !batch.contains(&id)
            || id == app
            || row["related_items"]["parent_appid"] != app
            || (row["type"] != 4 && row["type"] != 11)
            || items.contains_key(&id)
        {
            continue;
        }
        let name = plain(&row["name"]);
        if name.is_empty() || name.len() > 1024 {
            continue;
        }
        let opt = &row["best_purchase_option"];
        let price = if row["is_free"] == true {
            Some("Бесплатно".into())
        } else {
            network::package_price(cc, opt).filter(|s| s.chars().count() <= 40)
        };
        let discount = opt["discount_pct"]
            .as_u64()
            .filter(|_| price.is_some())
            .unwrap_or_default()
            .min(100) as u32;
        let art = network::asset(&row, &["header_2x", "header", "main_capsule"])
            .map(|url| product_data::picture_key(&url));
        items.insert(
            id,
            Item {
                id,
                name,
                art,
                price,
                discount,
                soundtrack: row["type"] == 11,
                blurb: plain(&row["basic_info"]["short_description"])
                    .chars()
                    .take(640)
                    .collect(),
            },
        );
    }
    batch.iter().filter_map(|id| items.remove(id)).collect()
}
pub(crate) fn load(
    app: u32,
    cc: &str,
    known: Vec<u32>,
    page: usize,
) -> Option<(Vec<u32>, Vec<Item>)> {
    let list = if known.is_empty() {
        let data = network::storefront_get(
            "store.steampowered.com",
            &format!("/api/appdetails?appids={app}&cc={cc}&l=russian&filters=basic,dlc"),
        )?;
        let root = &data[app.to_string()];
        if root["success"] != true || root["data"]["steam_appid"] != app {
            return None;
        }
        ids(app, &root["data"])
    } else {
        known
    };
    let batch = page_ids(&list, page);
    if batch.is_empty() {
        return Some((list, vec![]));
    }
    let raw = network::browse_items(batch, cc);
    if raw.is_empty() {
        return None;
    }
    let rows = parse(app, batch, cc, raw);
    Some((list, rows))
}

impl Launcher {
    pub(crate) fn accepts_extras(&self, parent: u32) -> bool {
        library::is_steam_game_id(parent)
            && self.region.includes(Store::Steam)
            && !self.rt.hidden_steam.contains(&parent)
            && self
                .games
                .iter()
                .enumerate()
                .any(|(i, g)| self.stores(i).0 == parent && !self.hidden(g))
    }
    /// Display only confirmed grants. A store offer alone is never a license.
    pub(crate) fn extra_licenses(&self, parent: u32) -> Vec<(u64, Vec<u32>)> {
        self.rt
            .all_steam()
            .filter_map(|s| {
                let ids = s.owned_dlc(parent);
                (!ids.is_empty()).then_some((s.generation, ids))
            })
            .collect()
    }
    pub(crate) fn installed_parent(&self, parent: u32) -> Option<(usize, usize)> {
        let target = Target::Steam(parent);
        self.games.iter().enumerate().find_map(|(i, g)| {
            if !self.visible(g) {
                return None;
            }
            let slot = g
                .sources
                .iter()
                .position(|s| s.target == target && s.dir.is_absolute())?;
            Some((i, slot))
        })
    }
    pub(crate) fn can_checkout_extra(&self, cat: &Catalog, id: u32) -> bool {
        self.accepts_extras(cat.parent)
            && cat.busy.is_none()
            && !cat.failed
            && page_ids(&cat.ids, cat.page).contains(&id)
            && cat
                .items
                .iter()
                .any(|v| v.id == id && !self.blocked(id, &v.name))
            && self.rt.owners(&Target::Steam(id)).is_empty()
            && !self
                .rt
                .all_steam()
                .any(|s| s.granted_dlc(cat.parent).binary_search(&id).is_ok())
    }

    pub(crate) fn verify_extras(&mut self, parent: u32, owner: u64, cx: &mut Cx) {
        let target = Target::Steam(parent);
        if !self.accepts_extras(parent)
            || self.rt.preferred_owner(&target) != Some(owner)
            || !self
                .rt
                .all_steam()
                .any(|s| s.generation == owner && !s.granted_dlc(parent).is_empty())
            || self.rt.installs.contains(&target)
        {
            return;
        }
        if let Some((i, slot)) = self.installed_parent(parent) {
            library::select(&mut self.games[i], slot);
            self.queue_install(i, None, cx);
        }
    }

    pub(super) fn extra_action(&mut self, action: Action, cx: &mut Cx) {
        let page = match action {
            Action::Open(parent) => {
                let P::Game(i) = self.page else { return };
                if self.games.get(i).is_none_or(|g| self.hidden(g))
                    || self.stores(i).0 != parent
                    || !self.accepts_extras(parent)
                {
                    return;
                }
                let ids = self
                    .rt
                    .product_data
                    .get(&parent)
                    .map(|p| p.dlc.clone())
                    .unwrap_or_default();
                self.rt.extras = Catalog {
                    parent,
                    title: self.games[i].title.clone(),
                    ids,
                    ..Default::default()
                };
                self.history.retain(|(p, _, _)| !matches!(p, P::Extras(_)));
                self.goto(P::Extras(parent));
                0
            }
            Action::Page(parent, page) => {
                let cat = &self.rt.extras;
                if self.page != P::Extras(parent)
                    || parent != cat.parent
                    || cat.busy.is_some()
                    || (page > 0 && page_ids(&cat.ids, page).is_empty())
                    || !self.accepts_extras(parent)
                {
                    return;
                }
                page
            }
            Action::Verify(parent, owner) => {
                if self.page == P::Extras(parent) && self.rt.extras.parent == parent {
                    self.verify_extras(parent, owner, cx);
                }
                return;
            }
            Action::Checkout(parent, id) => {
                let cat = &self.rt.extras;
                if self.page == P::Extras(parent)
                    && cat.parent == parent
                    && self.can_checkout_extra(cat, id)
                {
                    self.open_link(url(id, Link::Store), cx);
                }
                return;
            }
        };
        let request = Instant::now();
        let region = self.region;
        let user = self.rt.profile_key;
        let cat = &mut self.rt.extras;
        cat.busy = Some(request);
        cat.page = page;
        cat.items.clear();
        cat.failed = false;
        self.target = 0.;
        self.scroll = 0.;
        let (parent, ids) = (cat.parent, cat.ids.clone());
        let job = cx
            .background_executor()
            .spawn(async move { load(parent, region.steam(), ids, page) });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |app, cx| {
                if user != app.rt.profile_key
                    || region != app.region
                    || app.rt.extras.busy != Some(request)
                {
                    return;
                }
                let cat = &mut app.rt.extras;
                cat.busy = None;
                if let Some((list, rows)) = result {
                    cat.ids = list;
                    cat.items = rows;
                } else {
                    cat.failed = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_extras(&mut self) {
        let parent = 1091500;
        let (ids, items) = load(parent, "ua", Vec::new(), 0).unwrap_or_default();
        self.rt.extras = Catalog {
            parent,
            title: "Cyberpunk 2077".into(),
            ids,
            items,
            ..Default::default()
        };
        self.goto(P::Extras(parent));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ids, load, page_ids, parse, url, Action, Catalog, Instant, Item, Launcher, Link, P,
    };
    use gpui::AppContext;
    use serde_json::json;
    #[test]
    fn catalog_is_per_parent_paged_bounded_and_deduplicated() {
        let data = json!({"steam_appid":1,"type":"game","dlc":[2,1,2,0,3,null,u32::MAX,crate::library::COMMON_REDISTRIBUTABLES,4294967299u64,4,5,6,7,8,9,10,11,12,13,14,15]});
        assert!(ids(2, &data).is_empty());
        let list = ids(1, &data);
        assert_eq!(page_ids(&list, 0), &(2..=13).collect::<Vec<_>>());
        assert_eq!(page_ids(&list, 1), &[14, 15]);
        assert!(page_ids(&list, usize::MAX).is_empty());
    }
    #[test]
    fn extras_require_matching_parent_type_and_explicit_free_flag() {
        let entry = |app, parent, t| json!({"success":1,"visible":true,"appid":app,"type":t,"name":"DLC","related_items":{"parent_appid":parent},"best_purchase_option":{"final_price_in_cents":"0"}});
        let mut music = entry(3, 1, 11);
        music["is_free"] = json!(true);
        let mut offer = entry(4, 1, 4);
        offer["best_purchase_option"] =
            json!({"final_price_in_cents":"4200","formatted_final_price":"42 ₴","discount_pct":50});
        let mut hidden = entry(7, 1, 4);
        hidden["visible"] = json!(false);
        let got = parse(
            1,
            &[2, 3, 4, 5, 6, 7],
            "ua",
            vec![
                offer.clone(),
                music,
                entry(2, 1, 4),
                entry(5, 42, 4),
                entry(6, 1, 0),
                entry(1234, 1, 4),
                offer,
                hidden,
            ],
        );
        assert_eq!(got.len(), 3);
        assert!(got[0].price.is_none());
        assert!(got[1].soundtrack);
        assert_eq!(got[1].price.as_deref(), Some("Бесплатно"));
        assert_eq!(got[2].price.as_deref(), Some("42 ₴"));
        assert_eq!(got[2].discount, 50);
    }
    #[gpui::test]
    fn only_a_visible_confirmed_child_can_open_checkout(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let id = a.games.iter().find(|g| g.key == "cyberpunk").unwrap().steam;
            let child = 2138330;
            a.rt.extras = Catalog {
                parent: id,
                ids: vec![child],
                items: vec![Item {
                    id: child,
                    name: "Test".into(),
                    blurb: String::new(),
                    art: None,
                    soundtrack: false,
                    price: None,
                    discount: 0,
                }],
                ..Default::default()
            };
            a.goto(P::Extras(id));
            a.extra_action(Action::Checkout(id, 99), cx);
            a.extra_action(Action::Checkout(9, child), cx);
            assert!(a.rt.opened.is_empty());
            a.extra_action(Action::Checkout(id, child), cx);
            assert_eq!(a.rt.opened, vec![url(child, Link::Store)]);
            a.go_back();
            a.extra_action(Action::Checkout(id, child), cx);
            assert_eq!(a.rt.opened.len(), 1);
        })
    }
    #[test]
    #[ignore = "public Steam catalogs of base games and soundtracks"]
    fn live_addons() {
        for id in [1091500, 1245620, 730] {
            let (list, rows) = load(id, "ua", Vec::new(), 0).expect("Steam DLC data");
            assert!(!rows.is_empty(), "{id}");
            assert!(rows.iter().all(|v| list.contains(&v.id) && v.id != id));
            if id == 1091500 {
                assert!(rows
                    .iter()
                    .any(|v| v.id == 2138330 && v.price.as_ref().is_some_and(|s| s.contains('₴'))))
            }
        }
    }
}
