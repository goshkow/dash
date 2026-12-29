//! Controller offers use the same validated product, account and cart as the desktop.
//! Replace the painted sheet whenever the meaning of any choice changes.
use super::*;
use crate::{
    cart::{self, Origin, Owner, Stage},
    product_data::editions::Edition,
};
use dash_cm::cart::{Action, Item};

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Edition(usize),
    Epic(u64),
    Remove(u64, Item),
    Confirm,
    Website(bool),
}

pub(crate) enum Caption {
    Previous(String),
    Added,
    Subtotal,
}

// A focus anchor is not an order. The new sheet must still be painted
// and validated before the player can act on its current price.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum EditionFocus {
    Steam { app: u32, package: u32, bundle: u32 },
    Epic { page: u64, offer: String },
    EpicPage,
}

pub(crate) struct Row {
    pub(super) focus: Option<EditionFocus>,
    pub art: Option<&'static str>,
    pub detail: String,
    pub price: String,
    pub discount: u8,
    pub caption: Option<Caption>,
}

impl Row {
    fn new(detail: impl Into<String>, price: impl Into<String>) -> Self {
        Self {
            focus: None,
            art: None,
            detail: detail.into(),
            price: price.into(),
            discount: 0,
            caption: None,
        }
    }
}

// A slug identifies the page to open. The regional Epic quote is bound
// separately to the CMS offer ID, which can change on that same page.
#[derive(PartialEq, Eq)]
struct EpicChoice<S> {
    key: u64,
    id: S,
    title: S,
    current: bool,
    price: Option<S>,
    previous: Option<S>,
    discount: u8,
}

impl EpicChoice<String> {
    fn borrowed(&self) -> EpicChoice<&str> {
        EpicChoice {
            key: self.key,
            id: &self.id,
            title: &self.title,
            current: self.current,
            price: self.price.as_deref(),
            previous: self.previous.as_deref(),
            discount: self.discount,
        }
    }

    fn row(&self, detail: &str, price: &str) -> Row {
        let mut row = Row::new(detail, price);
        row.focus = Some(EditionFocus::Epic {
            page: self.key,
            offer: self.id.clone(),
        });
        // A giveaway or a newer product quote takes priority over a CMS
        // price. Never decorate a different amount with an old discount.
        if self.discount > 0 && self.price.as_deref() == Some(price) {
            row.discount = self.discount;
            row.caption = self.previous.clone().map(Caption::Previous);
        }
        row
    }
}

struct Catalog {
    game: usize,
    opening: u64,
    profile: u64,
    session: u64,
    owner: Option<Owner>,
    offers: Vec<Edition>,
    epic: Vec<EpicChoice<String>>,
    prices: Vec<(&'static str, String)>,
    terms: Option<crate::free_license::Offer>,
    giveaway: Option<usize>,
    loading: bool,
}

impl Catalog {
    fn editions(app: &Launcher, i: usize) -> impl Iterator<Item = &Edition> {
        let steam = app.stores(i).0;
        let now = library::now();
        app.product_details(i)
            .into_iter()
            .flat_map(|d| d.editions.iter())
            .filter(move |o| {
                app.region.includes(Store::Steam)
                    && !app.blocked(o.app, &o.title)
                    && (o.free_package || cart::edition_item(o).is_some())
                    && o.url(steam, app.region.steam(), now).is_some()
            })
    }

    fn epic_editions<'a, S: From<&'a str> + 'a>(
        app: &'a Launcher,
        i: usize,
    ) -> impl Iterator<Item = EpicChoice<S>> + 'a {
        let facts = if app.stores(i).1 {
            app.rt
                .epic_products
                .get(&app.epic_cache_key(i))
                .and_then(|d| d.epic_facts.as_ref())
        } else {
            None
        };
        facts
            .into_iter()
            .flat_map(|f| f.editions.iter().map(move |e| (f, e)))
            .filter(move |(_, e)| !e.slug.is_empty() && !app.blocked(0, &e.title))
            .map(move |(facts, e)| {
                let price = facts.edition_price(app, e);
                EpicChoice {
                    key: app.edition_key(i, &e.slug),
                    id: e.id.as_str().into(),
                    title: e.title.as_str().into(),
                    current: e.current,
                    price: price.map(|p| p.label.as_str().into()),
                    previous: price.and_then(|p| p.original.as_deref()).map(Into::into),
                    discount: price.map_or(0, |p| p.discount.min(100) as u8),
                }
            })
    }

    fn same_buyer(&self, app: &Launcher) -> bool {
        self.profile == app.rt.profile_key
            && self.session == app.rt.session
            && self.owner.as_ref().map_or_else(|| app.cart_owner().is_none(), |o| o.current(app))
    }

    fn current(&self, app: &Launcher) -> bool {
        let i = self.game;
        if app.couch_checkout(i) != Some(self.opening) || !self.same_buyer(app) {
            return false;
        }
        let steam = app.stores(i).0;
        self.loading == app.rt.product_loading.contains(&format!("s-{steam}"))
            && self.terms == app.steam_terms(steam)
            && self.giveaway == app.epic_giveaway(i)
            && self.prices == app.couch_offer_prices(i)
            && Self::editions(app, i).eq(self.offers.iter())
            && Self::epic_editions::<&str>(app, i)
                .eq(self.epic.iter().map(EpicChoice::borrowed))
    }
}

#[derive(PartialEq, Eq)]
struct CartView {
    ticket: Option<u64>,
    lines: Vec<u64>,
    review: bool,
    edition: bool,
}

impl CartView {
    fn read(app: &Launcher) -> Self {
        let state = app.cart_state();
        let lines = state
            .and_then(|s| {
                s.cart.as_ref().map(|c| {
                    c.lines
                        .iter()
                        .filter(|l| s.product(l.item, app).is_some())
                        .map(|l| l.id)
                        .collect()
                })
            })
            .unwrap_or_default();
        Self {
            ticket: state.map(|s| s.ticket),
            lines,
            review: app.cart_review().is_some(),
            edition: app.cart_edition_url().is_some(),
        }
    }
}

enum Source {
    Catalog(Catalog),
    Cart(CartView),
}
pub(crate) struct Presentation {
    source: Source,
    pub account: String,
    pub rows: Vec<(usize, Row)>,
    pub feature: Option<(String, Row)>,
}

impl Presentation {
    pub(super) fn focused_row(&self, key: &EditionFocus) -> Option<usize> {
        let mut matches = self.rows.iter().enumerate().filter(|(_, (_, row))| {
            row.focus.as_ref() == Some(key)
        });
        let (index, _) = matches.next()?;
        matches.next().is_none().then_some(index)
    }

    pub(super) fn current(&self, app: &Launcher) -> bool {
        match &self.source {
            Source::Catalog(c) => c.current(app),
            Source::Cart(c) => app.popup == D::Cart && *c == CartView::read(app),
        }
    }
}

impl Launcher {
    pub(crate) fn couch_checkout(&self, i: usize) -> Option<u64> {
        let card = self.rt.couch.card.as_ref()?;
        (self.rt.couch.active
            && card.index == i
            && (card.editions() || (!card.home && card.overview()))
            && !card.zoom
            && card.valid(self))
        .then_some(card.opening)
    }

    pub(super) fn couch_editions(&self, i: usize, opening: u64) -> Sheet {
        let g = &self.games[i];
        let steam = self.stores(i).0;
        let catalog = Catalog {
            game: i,
            opening,
            profile: self.rt.profile_key,
            session: self.rt.session,
            owner: self.cart_owner(),
            offers: Catalog::editions(self, i).cloned().collect(),
            epic: Catalog::epic_editions(self, i).collect(),
            prices: self.couch_offer_prices(i),
            terms: self.steam_terms(steam),
            giveaway: self.epic_giveaway(i),
            loading: self.rt.product_loading.contains(&format!("s-{steam}")),
        };
        let mut sheet = Sheet::new(
            &g.title,
            if catalog.loading && catalog.offers.is_empty() {
                "Проверяем издания и цены в вашем регионе…"
            } else if !catalog.offers.is_empty() || catalog.epic.iter().any(|e| !e.current) {
                "Выберите издание или комплект"
            } else {
                "Доступные предложения"
            },
        );
        sheet.product = true;
        sheet.bind(i, g);
        let mut rows = Vec::new();
        let native = catalog.owner.is_some() && steam != 0;
        for (store, cost) in &catalog.prices {
            if *store == Store::Steam.label() {
                let cmd = self.steam_offer_cmd(i, steam);
                if matches!(cmd, Cmd::FreeLicense(_)) {
                    rows.push((sheet.choices.len(), Row::new("Steam  ·  Лицензия", cost)));
                    sheet.action("steam", "Получить в Steam", cmd);
                } else if catalog.offers.is_empty() {
                    rows.push((sheet.choices.len(), Row::new("На сайте Steam", cost)));
                    sheet.action("steam", "Открыть Steam", cmd);
                }
                for (n, offer) in catalog.offers.iter().enumerate() {
                    let kind = if offer.free_package {
                        "Отдельная лицензия"
                    } else if offer.bundle > 0 {
                        "Комплект"
                    } else {
                        "Издание"
                    };
                    let action = if native && !offer.free_package {
                        "В корзину Steam"
                    } else {
                        "На сайте Steam"
                    };
                    let mut row = Row::new(format!("{kind}  ·  {action}"), &offer.price);
                    row.focus = Some(EditionFocus::Steam {
                        app: offer.app,
                        package: offer.package,
                        bundle: offer.bundle,
                    });
                    row.caption = offer
                        .original
                        .clone()
                        .filter(|_| offer.discount > 0)
                        .map(Caption::Previous);
                    row.discount = offer.discount;
                    rows.push((sheet.choices.len(), row));
                    sheet.push("steam", &offer.title, Order::Basket(Command::Edition(n)));
                }
            } else {
                let target = catalog.giveaway.map(Route::Free).unwrap_or(Route::Epic(i));
                let current = catalog.epic.iter().find(|e| e.current);
                let detail = "На сайте Epic Games";
                let mut row = current.map_or_else(|| Row::new(detail, cost), |e| e.row(detail, cost));
                row.focus.get_or_insert(EditionFocus::EpicPage);
                rows.push((sheet.choices.len(), row));
                let title = current.filter(|e| !e.title.is_empty() && catalog.giveaway.is_none())
                    .map_or("Открыть Epic Games", |e| e.title.as_str());
                sheet.action("epic", title, Cmd::External(target));
                for edition in catalog.epic.iter().filter(|e| !e.current) {
                    let price = edition.price.as_deref().unwrap_or("Подробнее");
                    rows.push((sheet.choices.len(), edition.row("Epic Games  ·  Издание", price)));
                    sheet.push("epic", &edition.title, Order::Basket(Command::Epic(edition.key)));
                }
            }
        }
        if native && !catalog.offers.is_empty() {
            sheet.push("bag", "Корзина Steam", Order::Act(A::Show(D::Cart)));
        }
        if g.owned && !self.is_playing(g) && self.transfer_for(g).is_none() {
            if let (label, Some(action)) = self.couch_launch(i) {
                sheet.push("game", label, Order::Act(action));
            }
        }
        self.couch_addon_row(i, &mut sheet);
        sheet.basket = Some(Box::new(Presentation {
            source: Source::Catalog(catalog),
            account: if native {
                self.cart_account_label()
            } else {
                String::new()
            },
            rows,
            feature: None,
        }));
        sheet
    }

    pub(super) fn couch_basket(&self) -> Sheet {
        let mut sheet = Sheet::new(
            "Корзина Steam",
            "Подключите аккаунт Steam, чтобы увидеть его корзину.",
        );
        let view = CartView::read(self);
        let mut rows = Vec::new();
        let mut feature = None;
        let mut account = String::new();
        if let Some(s) = self.cart_state() {
            account = self.cart_account_label();
            match s.stage {
                Stage::Confirm(action) => {
                    if let Some((product, price, line)) = self.cart_review() {
                        let remove = matches!(action, Action::Remove(..));
                        sheet.title = if remove {
                            "Убрать из корзины?"
                        } else {
                            "Добавить в корзину?"
                        }
                        .into();
                        sheet.note = if remove {
                            "Остальные товары останутся в корзине."
                        } else {
                            "Перед оплатой проверьте итоговую цену в Steam."
                        }
                        .into();
                        let mut row = Row::new(
                            line.map(cart::line_details)
                                .unwrap_or_else(|| "Steam  ·  Для себя".into()),
                            price.unwrap_or(""),
                        );
                        row.art = product.art;
                        row.caption =
                            (line.is_some() && !row.price.is_empty()).then_some(Caption::Added);
                        feature = Some((product.title.clone(), row));
                        sheet.push(
                            if remove { "bin" } else { "bag" },
                            if remove {
                                "Убрать из корзины"
                            } else {
                                "Добавить в корзину"
                            },
                            Order::Basket(Command::Confirm),
                        );
                        sheet.push("back", "Отмена", Order::Dismiss);
                    } else if view.edition {
                        sheet.note =
                            "Не удалось проверить состав издания. Можно посмотреть его в Steam."
                                .into();
                    } else {
                        sheet.note = "Предложение изменилось. Проверьте цену ещё раз.".into();
                    }
                    if matches!(action, Action::Add(_)) && view.edition {
                        sheet.push(
                            "external",
                            "Открыть издание на сайте Steam",
                            Order::Basket(Command::Website(true)),
                        );
                    }
                }
                Stage::Ready => {
                    if let Some(cart) = &s.cart {
                        let all = view.lines.len() == cart.lines.len();
                        let valid = all && cart.valid && cart.lines.iter().all(|l| l.valid);
                        sheet.note = if cart.lines.is_empty() {
                            "Ваша корзина пуста."
                        } else if !all {
                            "Часть товаров скрыта. Полный состав доступен в Steam."
                        } else if !valid {
                            "Проверьте доступность товаров в Steam."
                        } else {
                            "Выберите товар, чтобы убрать его из корзины."
                        }
                        .into();
                        for line in &cart.lines {
                            let Some(p) = s.product(line.item, self) else {
                                continue;
                            };
                            let mut row = Row::new(
                                cart::line_details(line),
                                line.price.as_deref().unwrap_or(""),
                            );
                            row.art = p.art;
                            row.caption = (!row.price.is_empty()).then_some(Caption::Added);
                            rows.push((sheet.choices.len(), row));
                            sheet.push(
                                "steam",
                                &p.title,
                                Order::Basket(Command::Remove(line.id, line.item)),
                            );
                        }
                        if !cart.lines.is_empty() {
                            if valid {
                                let mut checkout = Row::new(
                                    "Проверьте аккаунт и сумму в браузере",
                                    cart.subtotal.as_deref().unwrap_or(""),
                                );
                                checkout.caption =
                                    (!checkout.price.is_empty()).then_some(Caption::Subtotal);
                                rows.push((sheet.choices.len(), checkout));
                            }
                            sheet.push(
                                "external",
                                if valid {
                                    "Перейти к оформлению в Steam"
                                } else {
                                    "Открыть корзину на сайте Steam"
                                },
                                Order::Basket(Command::Website(false)),
                            );
                        }
                    }
                    sheet.push("bag", "Обновить корзину", Order::Act(A::Show(D::Cart)));
                }
                Stage::Checking => sheet.note = "Проверяем состав издания…".into(),
                Stage::Busy(Action::Read) => sheet.note = "Загружаем корзину…".into(),
                Stage::Busy(_) => sheet.note = "Обновляем корзину…".into(),
                Stage::Failed(action) => {
                    sheet.note = "Steam не подтвердил операцию. Проверьте корзину.".into();
                    sheet.push("bag", "Проверить корзину", Order::Act(A::Show(D::Cart)));
                    if view.edition && matches!(action, Action::Add(_)) {
                        sheet.push(
                            "external",
                            "Открыть издание на сайте Steam",
                            Order::Basket(Command::Website(true)),
                        );
                    }
                    sheet.push(
                        "external",
                        "Открыть корзину на сайте Steam",
                        Order::Basket(Command::Website(false)),
                    );
                }
                Stage::Offline => {}
            }
        }
        sheet.basket = Some(Box::new(Presentation {
            source: Source::Cart(view),
            account,
            rows,
            feature,
        }));
        sheet
    }

    pub(super) fn sync_couch_basket(&mut self) {
        let Some(sheet) = self
            .rt
            .couch
            .sheet
            .as_ref()
            .filter(|s| s.native == self.popup)
        else {
            return;
        };
        let Some(view) = sheet.basket.as_deref() else {
            return;
        };
        if view.current(self) {
            return;
        }
        self.rt.couch.sheet = match &view.source {
            Source::Catalog(c) if self.couch_checkout(c.game) == Some(c.opening) => {
                let mut next = self.couch_editions(c.game, c.opening);
                next.native = self.popup;
                if c.same_buyer(self) {
                    if let Some(choice) = view.rows.iter()
                        .find(|(choice, _)| *choice == sheet.selected)
                        .and_then(|(_, row)| row.focus.as_ref())
                        .and_then(|key| {
                            let rows = next.basket.as_ref()?;
                            Some(rows.rows[rows.focused_row(key)?].0)
                        })
                    {
                        next.selected = choice;
                    }
                }
                (!next.choices.is_empty()).then_some(next)
            }
            Source::Cart(_) if self.popup == D::Cart => Some(self.couch_native_sheet()),
            _ => None,
        };
    }

    pub(super) fn back_to_couch_basket(&mut self, cx: &mut Cx) -> bool {
        let Some(s) = self.cart_state() else {
            return false;
        };
        if let Some((game, opening, offer)) = s
            .controller_offer()
            .filter(|(i, id, _)| self.couch_checkout(*i) == Some(*id))
        {
            let focus = Catalog::editions(self, game).position(|row| row == offer);
            let mut next = self.couch_editions(game, opening);
            if let Some(n) = focus {
                next.selected = next
                    .choices
                    .iter()
                    .position(|v| matches!(v.2,Order::Basket(Command::Edition(key)) if key==n))
                    .unwrap_or_default();
            }
            self.act(A::Dismiss, cx);
            self.rt.couch.sheet = (!next.choices.is_empty()).then_some(next);
            return true;
        }
        let Stage::Confirm(Action::Remove(id, item)) = s.stage else {
            return false;
        };
        self.cart_page(s.ticket, s.page, cx);
        let mut next = self.couch_native_sheet();
        next.selected=next.choices.iter().position(|v|matches!(v.2,Order::Basket(Command::Remove(key,product)) if key==id && item==product)).unwrap_or_default();
        self.rt.couch.sheet = Some(next);
        true
    }

    pub(super) fn couch_basket_action(&mut self, sheet: &Sheet, command: Command, cx: &mut Cx) {
        let Some(view) = sheet
            .basket
            .as_deref()
            .filter(|v| self.rt.couch.active && v.current(self))
        else {
            return;
        };
        match &view.source {
            Source::Catalog(c) => {
                if let Command::Epic(token) = command {
                    if c.epic.iter().any(|e| !e.current && e.key == token) {
                        if matches!(self.popup, D::Prices(_)) {
                            self.popup = D::None
                        }
                        self.open_couch_edition(c.game, token, cx);
                    }
                    return;
                }
                let Command::Edition(n) = command else { return };
                let Some(offer) = c.offers.get(n) else { return };
                let origin = Origin::Controller(c.opening);
                if matches!(self.popup, D::Prices(_)) {
                    self.popup = D::None
                }
                if let Some(owner) = c.owner.as_ref().filter(|_| !offer.free_package) {
                    self.review_offer(origin, owner.clone(), c.game, offer.clone(), cx);
                } else if let Some(url) =
                    origin.offer_url(self, c.game, offer, c.profile, c.session)
                {
                    self.open_link(url, cx);
                }
            }
            Source::Cart(c) => {
                let Some(ticket) = c.ticket else { return };
                match command {
                    Command::Remove(id, item) => self.review_removal(ticket, id, item, cx),
                    Command::Confirm => self.confirm_cart(ticket, cx),
                    Command::Website(edition) => self.cart_link(ticket, edition, cx),
                    _ => {}
                }
            }
        }
    }
}

#[cfg(any(test, feature = "previews"))]
impl Launcher {
    pub(crate) fn sample_controller_offers(&mut self, i: usize) {
        let steam = self.stores(i).0;
        let data = self.rt.product_data.entry(steam).or_default();
        std::sync::Arc::make_mut(data).editions = [
            ("Cyberpunk 2077", "599 ₴", Some("1 499 ₴"), 60),
            (
                "Cyberpunk 2077: Ultimate Edition",
                "1 199 ₴",
                Some("2 399 ₴"),
                50,
            ),
            (
                "Cyberpunk 2077: Ultimate Edition + The Witcher 3: Wild Hunt — Complete Edition",
                "1 399 ₴",
                None,
                0,
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(n, (title, price, original, discount))| Edition {
            app: steam,
            country: self.region.steam().to_ascii_lowercase(),
            package: if n == 2 { 0 } else { n as u32 + 88 },
            bundle: if n == 2 { 92 } else { 0 },
            title: title.into(),
            price: price.into(),
            original: original.map(str::to_owned),
            discount,
            ..Default::default()
        })
        .collect();
    }

    pub(super) fn sample_controller_epic_offers(&mut self, i: usize) {
        let key = self.epic_cache_key(i);
        let page = std::sync::Arc::make_mut(self.rt.epic_products.entry(key).or_default());
        page.epic_price = Some("19,99 $".into());
        page.epic_facts = Some(crate::epic_product::Facts {
            prices: crate::epic_product::Facts::sample_prices(self.region),
            editions: vec![
                crate::epic_product::Edition {
                    id: "base".into(),
                    slug: "cyberpunk-2077".into(),
                    title: "Cyberpunk 2077".into(),
                    current: true,
                    ..Default::default()
                },
                crate::epic_product::Edition {
                    id: "ultimate".into(),
                    slug: "cyberpunk-2077--ultimate".into(),
                    title: "Cyberpunk 2077: Ultimate Edition".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_checkout(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        self.preview_couch_product(cx);
        let i = self.index("cyberpunk");
        if self.region.includes(Store::Steam) {
            self.sample_controller_offers(i);
            if self.snapshot.as_ref().is_some_and(|s| s.ends_with("console-editions")) {
                self.sample_controller_epic_offers(i);
            }
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.ends_with("console-cart"))
        {
            self.open_cart(cx);
        } else if self.snapshot.as_deref() == Some("console-approve") {
            let (Some(opening), Some(owner)) = (self.couch_checkout(i), self.cart_owner()) else {
                return;
            };
            let offer = self.product_details(i).unwrap().editions[1].clone();
            self.review_offer(Origin::Controller(opening), owner, i, offer, cx);
        } else {
            self.rt.couch.sheet = Some(self.couch_prices(i));
        }
        self.couch_sync_popup();
    }
}

#[cfg(test)]
mod tests;
