//! The cart belongs to one CM login. Keep its contents in memory and fetch them
//! only when the user opens the cart or confirms a change.
use super::*;
use crate::product_data::editions::Edition;
use dash_cm::{
    cart::{Action, Cart, Item, Line},
    wishlist::Wishlist,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

const CART_URL: &str = "https://store.steampowered.com/cart/";

#[derive(Clone)]
pub(crate) struct Owner {
    user: u64,
    profile: u64,
    generation: u64,
    session: u64,
    region: library::Region,
    client: Option<Wishlist>,
}

pub(crate) fn line_details(line: &Line) -> String {
    let mut parts = vec![match line.item {
        Item::Bundle(_) => "Комплект",
        Item::Package(_) => "Steam",
    }];
    if line.gift {
        parts.push("В подарок");
    } else if line.private {
        parts.push("Приватная покупка");
    } else {
        parts.push("Для себя");
    }
    if !line.valid {
        parts.push("Проверьте в Steam");
    }
    parts.join("  ·  ")
}

impl Owner {
    pub(crate) fn current(&self, app: &Launcher) -> bool {
        app.cart_owner().is_some_and(|active| {
            active.user == self.user
                && active.profile == self.profile
                && active.generation == self.generation
                && active.session == self.session
                && active.region == self.region
                && match (&self.client, active.client) {
                    (Some(a), Some(b)) => a.same_session(&b),
                    (None, None) => app.demo,
                    _ => false,
                }
        })
    }
}

pub(crate) struct Product {
    pub title: String,
    pub art: Option<&'static str>,
    apps: Vec<u32>,
}

impl Product {
    fn visible(&self, app: &Launcher) -> bool {
        !app.blocked(0, &self.title) && self.apps.iter().all(|&id| !app.blocked(id, ""))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Stage {
    #[default]
    Offline,
    Checking,
    Confirm(Action),
    Busy(Action),
    Ready,
    Failed(Action),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Origin {
    #[default]
    Desktop,
    Controller(u64),
}

#[derive(Default)]
pub(crate) struct State {
    origin: Origin,
    owner: Option<Owner>,
    source: Option<(usize, Edition)>,
    products: HashMap<Item, Product>,
    pub cart: Option<Cart>,
    pub stage: Stage,
    pub ticket: u64,
    pub page: usize,
}

impl State {
    // Never recycle a button or response token after a profile reset.
    fn enter(&mut self, stage: Stage) -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        self.stage = stage;
        self.ticket
    }

    pub(crate) fn controller_offer(&self) -> Option<(usize, u64, &Edition)> {
        let Origin::Controller(opening) = self.origin else {
            return None;
        };
        let (game, offer) = self.source.as_ref()?;
        Some((*game, opening, offer))
    }

    pub(crate) fn product(&self, item: Item, app: &Launcher) -> Option<&Product> {
        self.products.get(&item).filter(|p| p.visible(app))
    }

    fn line(&self, id: u64, item: Item) -> Option<&Line> {
        self.cart
            .as_ref()?
            .lines
            .iter()
            .find(|l| l.id == id && l.item == item)
    }
}

pub(crate) fn edition_item(offer: &Edition) -> Option<Item> {
    if offer.free_package
        || !crate::product::paid_label(&offer.price)
        || offer.title.trim().is_empty()
    {
        return None;
    }
    match (offer.package, offer.bundle) {
        (id, 0) if !matches!(id, 0 | u32::MAX) => Some(Item::Package(id)),
        (0, id) if !matches!(id, 0 | u32::MAX) => Some(Item::Bundle(id)),
        _ => None,
    }
}

pub(crate) fn live_offer_url(
    app: &Launcher,
    i: usize,
    offer: &Edition,
    profile: u64,
    session: u64,
) -> Option<String> {
    Origin::Desktop.offer_url(app, i, offer, profile, session)
}

impl Origin {
    pub(crate) fn offer_url(
        self,
        app: &Launcher,
        i: usize,
        offer: &Edition,
        profile: u64,
        session: u64,
    ) -> Option<String> {
        let current = match self {
            Self::Desktop => {
                !app.rt.couch.active && app.page == P::Game(i) && app.on_store_product(i)
            }
            Self::Controller(id) => app.couch_checkout(i) == Some(id),
        };
        if !current
            || app.rt.profile_key != profile
            || app.rt.session != session
            || !app.region.includes(Store::Steam)
            || !app.games.get(i).is_some_and(|g| !app.hidden(g))
            || app.blocked(offer.app, &offer.title)
            || !app.product_details(i)?.editions.contains(offer)
        {
            return None;
        }
        offer.url(app.stores(i).0, app.region.steam(), library::now())
    }
}

fn id(value: &Value) -> Option<u32> {
    u32::try_from(value.as_u64()?)
        .ok()
        .filter(|v| !matches!(*v, 0 | u32::MAX))
}

// Steam may omit rows or return them out of order. Never identify an offer
// by its position, price, name or an app ID shared with another edition.
fn parse_product(row: &Value, wanted: &[Item], country: &str) -> Option<(Item, Product)> {
    let key = id(&row["id"])?;
    let item = match row["item_type"].as_u64()? {
        1 => Item::Package(key),
        2 => Item::Bundle(key),
        _ => return None,
    };
    if !wanted.contains(&item)
        || row["success"] != 1
        || row["visible"] != true
        || !row["packageid"].is_null() && Item::Package(id(&row["packageid"])?) != item
        || !row["bundleid"].is_null() && Item::Bundle(id(&row["bundleid"])?) != item
    {
        return None;
    }
    let title = crate::product_data::plain(&row["name"]);
    let members = row["included_appids"].as_array()?;
    if title.is_empty() || title.len() > 1024 || members.is_empty() || members.len() > 4096 {
        return None;
    }
    let apps = members.iter().map(id).collect::<Option<Vec<_>>>()?;
    let art =
        library::network::asset(row, &["header", "main_capsule", "small_capsule"]).map(|url| {
            art::remote(
                format!("cart-{item:?}-{country}"),
                [String::new(), url, String::new()],
            )
        });
    Some((item, Product { title, art, apps }))
}

fn metadata(items: &[Item], country: &str) -> HashMap<Item, Product> {
    let mut products = HashMap::new();
    for batch in items.chunks(32) {
        let ids = batch
            .iter()
            .map(|item| match item {
                Item::Package(id) => json!({"packageid":id}),
                Item::Bundle(id) => json!({"bundleid":id}),
            })
            .collect::<Vec<_>>();
        let request = json!({"ids":ids,
            "context":{"language":"russian","country_code":country.to_ascii_uppercase()},
            "data_request":{"include_assets":true,"include_included_items":true}});
        let query = url::form_urlencoded::byte_serialize(request.to_string().as_bytes())
            .collect::<String>();
        let path = format!("/IStoreBrowseService/GetItems/v1/?input_json={query}");
        // Keep the set of items in this account's cart out of the disk cache.
        let Some(data) = native::fetch("api.steampowered.com", &path, false)
            .filter(|bytes| bytes.len() <= 8 * 1024 * 1024)
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            continue;
        };
        let mut seen = HashSet::new();
        for row in data["response"]["store_items"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some((item, product)) = parse_product(row, batch, country) {
                if seen.insert(item) {
                    products.insert(item, product);
                } else {
                    products.remove(&item);
                }
            }
        }
    }
    products
}

impl Launcher {
    pub(crate) fn cart_owner(&self) -> Option<Owner> {
        let steam = &self.rt.steam;
        if !self.region.includes(Store::Steam) || self.rt.login.active() || self.rt.loading {
            return None;
        }
        let client = if self.demo {
            None
        } else {
            if self.rt.user == 0
                || steam.id != Some(self.rt.user)
                || !steam.connected()
                || steam.busy
                || self.rt.selected_profile_key() != self.rt.profile_key
            {
                return None;
            }
            Some(steam.wishlist.clone()?)
        };
        Some(Owner {
            user: self.rt.user,
            profile: self.rt.profile_key,
            generation: steam.generation,
            session: self.rt.session,
            region: self.region,
            client,
        })
    }

    pub(crate) fn cart_account_label(&self) -> String {
        if self.demo {
            "Alex   ·   Steam".to_owned()
        } else if self.rt.steam.name.trim().is_empty() {
            self.rt.user.to_string()
        } else {
            format!("{}   ·   {}", self.rt.steam.name, self.rt.user)
        }
    }

    pub(crate) fn cart_state(&self) -> Option<&State> {
        let s = &self.rt.cart;
        (self.popup == D::Cart && s.owner.as_ref().is_some_and(|owner| owner.current(self)))
            .then_some(s)
    }

    fn cart_accepts(&self, ticket: u64) -> bool {
        self.cart_state().is_some_and(|s| s.ticket == ticket)
    }

    pub(crate) fn open_cart(&mut self, cx: &mut Cx) {
        self.popup = D::Cart;
        self.editing = false;
        if self
            .cart_state()
            .is_some_and(|s| matches!(s.stage, Stage::Busy(_)))
        {
            return;
        }
        let Some(owner) = self.cart_owner() else {
            self.rt.cart = State::default();
            cx.notify();
            return;
        };
        self.rt.cart = State {
            owner: Some(owner),
            ..State::default()
        };
        self.request_cart(Action::Read, cx);
    }

    pub(crate) fn review_edition(
        &mut self,
        owner: Owner,
        game: usize,
        offer: Edition,
        cx: &mut Cx,
    ) {
        self.review_offer(Origin::Desktop, owner, game, offer, cx);
    }

    pub(crate) fn review_offer(
        &mut self,
        origin: Origin,
        owner: Owner,
        game: usize,
        offer: Edition,
        cx: &mut Cx,
    ) {
        if self.popup != D::None {
            return;
        }
        if !owner.current(self)
            || origin
                .offer_url(self, game, &offer, owner.profile, owner.session)
                .is_none()
        {
            self.notice("Предложение изменилось. Проверьте цену в магазине.");
            return;
        }
        let Some(item) = edition_item(&offer) else {
            self.notice("Проверьте это предложение в Steam.");
            return;
        };
        self.popup = D::Cart;
        if self
            .cart_state()
            .is_some_and(|s| matches!(s.stage, Stage::Busy(_)))
        {
            return;
        }
        self.rt.cart = State {
            owner: Some(owner),
            source: Some((game, offer)),
            origin,
            ..State::default()
        };
        let ticket = self.rt.cart.enter(Stage::Checking);
        cx.notify();
        #[cfg(any(test, feature = "previews"))]
        if self.demo {
            let source = self.rt.cart.source.as_ref().unwrap();
            let info = Product {
                title: source.1.title.clone(),
                art: Some(self.games[game].key),
                apps: vec![source.1.app],
            };
            self.rt.cart.products.insert(item, info);
            self.rt.cart.enter(Stage::Confirm(Action::Add(item)));
            return;
        }
        let region = self.region;
        let job = cx
            .background_executor()
            .spawn(async move { metadata(&[item], region.steam()) });
        cx.spawn(async move |weak, cx| {
            let products = job.await;
            let _ = weak.update(cx, |app, cx| {
                if !app.cart_accepts(ticket) {
                    return;
                }
                app.rt.cart.products = products;
                app.rt.cart.enter(Stage::Confirm(Action::Add(item)));
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn cart_edition_url(&self) -> Option<String> {
        let state = self.cart_state()?;
        let owner = state.owner.as_ref()?;
        let (game, offer) = state.source.as_ref()?;
        if let Some(product) = state.products.get(&edition_item(offer)?) {
            if !product.visible(self) || !product.apps.contains(&offer.app) {
                return None;
            }
        }
        state
            .origin
            .offer_url(self, *game, offer, owner.profile, owner.session)
    }

    /// Validate both the clicked product source and the actual cart line again
    /// at confirmation, including any newly hidden game inside a bundle.
    pub(crate) fn cart_review(&self) -> Option<(&Product, Option<&str>, Option<&Line>)> {
        let s = self.cart_state()?;
        match s.stage {
            Stage::Confirm(Action::Add(item)) => {
                let (_, offer) = s.source.as_ref()?;
                self.cart_edition_url()?;
                (edition_item(offer) == Some(item)).then_some((
                    s.products.get(&item)?,
                    Some(offer.price.as_str()),
                    None,
                ))
            }
            Stage::Confirm(Action::Remove(id, item)) => {
                let line = s.line(id, item)?;
                Some((s.product(item, self)?, line.price.as_deref(), Some(line)))
            }
            _ => None,
        }
    }

    pub(crate) fn review_removal(&mut self, ticket: u64, id: u64, item: Item, cx: &mut Cx) {
        let s = &self.rt.cart;
        if self.cart_accepts(ticket)
            && s.stage == Stage::Ready
            && s.line(id, item).is_some()
            && s.product(item, self).is_some()
        {
            self.rt.cart.enter(Stage::Confirm(Action::Remove(id, item)));
            cx.notify();
        }
    }

    pub(crate) fn confirm_cart(&mut self, ticket: u64, cx: &mut Cx) {
        let Stage::Confirm(action) = self.rt.cart.stage else {
            return;
        };
        if self.cart_accepts(ticket) && self.cart_review().is_some() {
            self.request_cart(action, cx);
        }
    }

    pub(crate) fn cart_page(&mut self, ticket: u64, page: usize, cx: &mut Cx) {
        if self.cart_accepts(ticket)
            && matches!(
                self.rt.cart.stage,
                Stage::Ready | Stage::Confirm(Action::Remove(..))
            )
        {
            self.rt.cart.page = page;
            self.rt.cart.enter(Stage::Ready);
            cx.notify();
        }
    }

    pub(crate) fn cart_link(&mut self, ticket: u64, edition: bool, cx: &mut Cx) {
        if !self.cart_accepts(ticket) {
            return;
        }
        if edition {
            if !matches!(
                self.rt.cart.stage,
                Stage::Confirm(Action::Add(_)) | Stage::Failed(Action::Add(_))
            ) {
                return;
            }
            if let Some(url) = self.cart_edition_url() {
                self.open_link(url, cx);
            } else {
                self.notice("Предложение изменилось. Проверьте цену в магазине.");
            }
        } else if matches!(self.rt.cart.stage, Stage::Ready | Stage::Failed(_)) {
            self.open_link(CART_URL.into(), cx);
        }
    }

    fn request_cart(&mut self, action: Action, cx: &mut Cx) {
        let Some(owner) = self.cart_state().and_then(|s| s.owner.clone()) else {
            return;
        };
        let expected = match action {
            Action::Read => None,
            _ if self.rt.cart.stage != Stage::Confirm(action) => return,
            Action::Add(_) => None,
            Action::Remove(id, item) => {
                let Some(line) = self.rt.cart.line(id, item) else {
                    return;
                };
                Some(line.clone())
            }
        };
        let ticket = self.rt.cart.enter(Stage::Busy(action));
        cx.notify();
        #[cfg(any(test, feature = "previews"))]
        if self.demo {
            self.sample_cart(action);
            return;
        }
        let (Some(client), Some(service)) = (owner.client, accounts::service()) else {
            self.rt.cart.enter(Stage::Failed(action));
            return;
        };
        let job = cx.background_executor().spawn(async move {
            let country = owner.region.steam().to_owned();
            let cc = country.clone();
            let cart = service
                .spawn(async move {
                    client
                        .cart(owner.user, &cc, action, expected.as_ref())
                        .await
                })
                .await
                .ok()?
                .ok()?;
            let mut ids = HashSet::new();
            let items = cart
                .lines
                .iter()
                .map(|l| l.item)
                .filter(|v| ids.insert(*v))
                .collect::<Vec<_>>();
            Some((cart, metadata(&items, &country)))
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |app, cx| {
                // A dismissed dialog may still have an approved change in flight.
                // Settle it silently so reopening cannot start a second mutation.
                let s = &app.rt.cart;
                if s.ticket != ticket {
                    return;
                }
                if !s.owner.as_ref().is_some_and(|a| a.current(app)) {
                    app.rt.cart = State::default();
                    return;
                }
                let s = &mut app.rt.cart;
                if let Some((cart, products)) = result {
                    s.source = None;
                    s.products = products;
                    s.cart = Some(cart);
                    s.enter(Stage::Ready);
                } else {
                    s.enter(Stage::Failed(action));
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(any(test, feature = "previews"))]
    fn sample_cart(&mut self, action: Action) {
        let s = &mut self.rt.cart;
        match action {
            Action::Read => {
                let mut lines = vec![];
                for (id, (key, price)) in [
                    ("cyberpunk", "$23.99"),
                    ("elden-ring", "$59.99"),
                    ("witcher", "$7.99"),
                ]
                .into_iter()
                .enumerate()
                {
                    let Some(game) = self.games.iter().find(|g| g.key == key) else {
                        continue;
                    };
                    let item = Item::Package(id as u32 + 1);
                    s.products.insert(
                        item,
                        Product {
                            title: game.title.clone(),
                            art: Some(game.key),
                            apps: vec![game.steam],
                        },
                    );
                    lines.push(Line {
                        id: id as u64 + 1,
                        item,
                        price: Some(price.into()),
                        valid: true,
                        gift: id == 1,
                        private: false,
                    });
                }
                s.cart = Some(Cart {
                    subtotal: (lines.len() == 3).then(|| "$91.97".into()),
                    lines,
                    valid: true,
                });
            }
            Action::Add(item) => {
                let (_, offer) = s.source.take().unwrap();
                s.cart = Some(Cart {
                    lines: vec![Line {
                        id: 1,
                        item,
                        price: Some(offer.price),
                        valid: true,
                        gift: false,
                        private: false,
                    }],
                    subtotal: None,
                    valid: true,
                });
            }
            Action::Remove(id, _) => {
                let cart = s.cart.as_mut().unwrap();
                cart.lines.retain(|l| l.id != id);
                cart.subtotal = None;
            }
        }
        s.enter(Stage::Ready);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn public_metadata_must_match_the_exact_edition_and_all_members() {
        let package = Item::Package(7);
        let bundle = Item::Bundle(7);
        let mut row = json!({"item_type":1,"id":7,"success":1,"visible":true,
            "name":"Game &amp; More","included_appids":[10,80]});
        let parse = |v: &Value| parse_product(v, &[package], "ua");
        let (item, p) = parse(&row).unwrap();
        assert_eq!(item, package);
        assert_eq!(p.title, "Game & More");
        assert_eq!(p.apps, [10, 80]);
        assert!(parse_product(&row, &[bundle], "ua").is_none());
        for (key, bad) in [
            ("item_type", json!(0)),
            ("id", json!(8)),
            ("packageid", json!(8)),
            ("bundleid", json!(7)),
            ("success", json!(15)),
            ("visible", json!(false)),
            ("name", json!("  ")),
            ("included_appids", json!([])),
            ("included_appids", json!([10, 0])),
            ("included_appids", json!([10, "bad"])),
            ("included_appids", json!([10, 4294967297u64])),
        ] {
            let mut other = row.clone();
            other[key] = bad;
            assert!(parse(&other).is_none(), "{key}");
        }
        row["item_type"] = json!(2);
        assert_eq!(parse_product(&row, &[bundle], "ua").unwrap().0, bundle);
        assert!(parse(&row).is_none());
    }

    #[gpui::test]
    fn removal_requires_a_visible_line_and_a_fresh_confirmation(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.open_cart(cx);
            let ticket = a.rt.cart.ticket;
            let item = Item::Package(1);
            a.review_removal(ticket, 2, item, cx);
            assert_eq!(a.rt.cart.ticket, ticket);
            a.review_removal(ticket, 1, item, cx);
            let confirm = a.rt.cart.ticket;
            assert!(a.cart_review().is_some());
            a.confirm_cart(ticket, cx);
            assert_eq!(a.rt.cart.cart.as_ref().unwrap().lines.len(), 3);
            a.rt.cart.products.get_mut(&item).unwrap().apps.push(99);
            a.rt.blocked_apps.insert(99);
            assert!(a.cart_review().is_none());
            a.confirm_cart(confirm, cx);
            assert_eq!(a.rt.cart.cart.as_ref().unwrap().lines.len(), 3);
            a.rt.blocked_apps.clear();
            let title = &a.rt.cart.products[&item].title;
            a.rt.blocked_names.insert(model::recommendation_key(title));
            assert!(a.cart_review().is_none());
            a.rt.blocked_names.clear();
            a.cart_page(confirm, 0, cx);
            a.confirm_cart(confirm, cx);
            assert_eq!(a.rt.cart.cart.as_ref().unwrap().lines.len(), 3);
            a.review_removal(a.rt.cart.ticket, 1, item, cx);
            let confirm = a.rt.cart.ticket;
            a.confirm_cart(confirm, cx);
            a.confirm_cart(confirm, cx);
            assert_eq!(a.rt.cart.cart.as_ref().unwrap().lines.len(), 2);
            assert!(a.rt.cart.line(1, item).is_none());
            assert!(a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn cart_can_only_be_used_from_its_own_login_and_session(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.open_cart(cx);
            let ticket = a.rt.cart.ticket;
            assert!(a.cart_accepts(ticket));
            a.popup = D::None;
            a.cart_link(ticket, false, cx);
            a.open_cart(cx);
            a.cart_link(ticket, false, cx);
            assert!(a.rt.opened.is_empty());
            let current = a.rt.cart.ticket;
            a.rt.session += 1;
            assert!(!a.cart_accepts(current));
            a.rt.session -= 1;
            a.rt.steam.generation += 1;
            assert!(!a.cart_accepts(current));
            a.rt.steam.generation -= 1;
            a.rt.profile_key ^= 1;
            assert!(!a.cart_accepts(current));
            a.rt.profile_key ^= 1;
            a.rt.user ^= 1;
            assert!(!a.cart_accepts(current));
            a.rt.user ^= 1;
            let region = a.region;
            a.region = library::Region::for_store(Store::Epic);
            assert!(!a.cart_accepts(current));
            a.region = region;
            a.cart_link(current, false, cx);
            assert_eq!(a.rt.opened, [CART_URL]);
            assert!(a.rt.checkout.is_some());
            a.rt.login.started(1, false);
            assert!(!a.cart_accepts(current));
            a.cart_link(current, false, cx);
            assert_eq!(a.rt.opened.len(), 1);
        });
    }

    #[gpui::test]
    fn add_rechecks_game_offer_and_membership_and_never_opens_checkout(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.goto(P::Shop);
            a.goto(P::Game(i));
            let steam = a.stores(i).0;
            let mut offer = Edition {
                app: steam,
                country: a.region.steam().to_ascii_lowercase(),
                bundle: 88,
                price: "$10".into(),
                title: "Game and expansions".into(),
                ..Default::default()
            };
            let item = Item::Bundle(88);
            assert_eq!(edition_item(&offer), Some(item));
            offer.package = 88;
            assert_eq!(edition_item(&offer), None);
            offer.package = 0;
            let details = std::sync::Arc::new(crate::product_data::Details {
                editions: vec![offer.clone()],
                ..Default::default()
            });
            a.rt.product_data.insert(steam, details.clone());
            a.review_edition(a.cart_owner().unwrap(), i, offer, cx);
            let ticket = a.rt.cart.ticket;
            assert!(a.cart_review().is_some());
            assert!(a.rt.cart.cart.is_none());
            a.rt.product_data.remove(&steam);
            a.confirm_cart(ticket, cx);
            assert!(a.rt.cart.cart.is_none());
            a.rt.product_data.insert(steam, details);
            a.rt.cart.products.get_mut(&item).unwrap().apps = vec![steam + 1];
            assert!(a.cart_review().is_none());
            assert!(a.cart_edition_url().is_none());
            a.confirm_cart(ticket, cx);
            assert!(a.rt.cart.cart.is_none());
            a.rt.cart.products.get_mut(&item).unwrap().apps = vec![steam];
            a.confirm_cart(ticket, cx);
            assert!(a.rt.cart.line(1, item).is_some());
            assert!(a.rt.opened.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn unavailable_metadata_keeps_only_the_validated_edition_link(cx: &mut TestAppContext) {
        use crate::couch::{basket::Command, Order};
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.snapshot = Some("console-approve".into());
            a.preview_couch_checkout(cx);
            let url = a.cart_edition_url().unwrap();
            let ticket = a.rt.cart.ticket;
            a.rt.cart.products.clear();
            a.confirm_cart(ticket, cx);
            assert!(a.cart_review().is_none() && a.rt.cart.cart.is_none());
            a.couch_input(crate::gamepad::Button::Up, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert_eq!(sheet.choices.len(), 1);
            assert!(matches!(
                sheet.choices[0].2,
                Order::Basket(Command::Website(true))
            ));
            let id = sheet.id;
            sheet.on_paint(0, 1)();
            assert!(a.rt.opened.is_empty());
            a.couch_sheet_pick(id, Some(0), cx);
            assert_eq!(a.rt.opened, [url]);
        });
    }

    #[test]
    #[ignore = "read-only regional product pages and public edition metadata, without a Steam login"]
    fn public_page_offers_resolve_to_exact_steam_products() {
        let region = library::Region::test_market("ua");
        for app in [1091500, 1426210] {
            let page = crate::product_data::fetch_page(app, region, None).expect("product page");
            let cc = region.steam();
            let separate = page
                .editions
                .iter()
                .filter(|o| o.free_package && o.url(app, cc, library::now()).is_some())
                .count();
            eprintln!("Public app {app}, separate free packages {separate}");
            let offers = page
                .editions
                .iter()
                .filter(|o| o.url(app, cc, library::now()).is_some())
                .filter_map(edition_item)
                .collect::<Vec<_>>();
            assert!(!offers.is_empty(), "no paid edition for {app}");
            let products = metadata(&offers, cc);
            let exact = offers
                .iter()
                .filter(|k| products.get(k).is_some_and(|p| p.apps.contains(&app)))
                .count();
            eprintln!(
                "Public app {app}, editions {}, confirmed {exact}",
                offers.len()
            );
            assert!(exact > 0, "no verified offer for {app}");
        }
    }
}
