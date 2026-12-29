//! Explicit, zero-cost Steam grants. The catalog describes an offer, while only
//! the selected CM account's actual inventory can enable installation.
use crate::{
    accounts,
    library::{self, Region},
    model::Store,
    studio::{Cmd, Link},
    Cx, Launcher, A, D,
};
use dash_cm::{
    free_license::{Failure, FreeLicense, Grant},
    RunCommand,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    FreeGame,
    Giveaway { package: u32, ends: u64 },
}

fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| {
        let s = v.as_str()?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    })
}

impl Offer {
    pub fn live(self, now: u64) -> bool {
        match self {
            Self::FreeGame => true,
            Self::Giveaway { package, ends } => {
                !matches!(package, 0 | u32::MAX) && now < ends && ends <= u32::MAX as u64
            }
        }
    }
    fn matches(self, latest: Option<Self>, now: u64) -> bool {
        self.live(now) && latest == Some(self)
    }
}

fn off(v: &Value) -> bool {
    v.is_null() || v == false
}

fn zero_or_missing(v: &Value) -> bool {
    v.is_null() || number(v) == Some(0)
}

fn temporary(item: &Value) -> bool {
    !off(&item["free_weekend"]) || !off(&item["is_free_temporarily"])
}

fn promotion_hint(option: &Value) -> bool {
    !off(&option["is_free_to_keep"])
        || !zero_or_missing(&option["free_to_keep_ends"])
        || number(&option["discount_pct"]).is_some_and(|pct| pct >= 100)
        || temporary(option)
}

// An incomplete response has no price evidence. A failed or expired free offer
// is evidence that older free labels must not be used as a fallback.
pub(crate) fn rejected_free_quote(game: &Value, browse: &Value) -> bool {
    let price = &game["price_overview"];
    temporary(game)
        || temporary(browse)
        || game["is_free"] == false
        || browse["is_free"] == false
        || number(&price["discount_percent"]).is_some_and(|pct| pct >= 100)
        // Even a price in the wrong currency rules out retaining a free grant.
        || !price["final"].is_null()
        || !browse["best_purchase_option"]["final_price_in_cents"].is_null()
        || std::iter::once(&browse["best_purchase_option"])
            .chain(browse["purchase_options"].as_array().into_iter().flatten())
            .any(promotion_hint)
}

pub(crate) fn offer(item: &Value, app: u32, now: u64) -> Option<Offer> {
    let release = &item["release"];
    if matches!(app, 0 | u32::MAX)
        || item["appid"] != app
        || item["id"] != app
        || item["success"] != 1
        || item["item_type"] != 0
        || item["type"] != 0
        || item["visible"] != true
        || !zero_or_missing(&item["parent_appid"])
        || !off(&item["is_demo"])
        || !off(&item["is_coming_soon"])
        || !off(&release["is_coming_soon"])
        || number(&release["steam_release_date"]).is_none_or(|t| t == 0 || t > now)
        || !off(&item["is_pre_purchase"])
        || !off(&item["is_preorder"])
        || temporary(item)
    {
        return None;
    }
    // Paid add-ons (e.g. Prime) on a free game's page are not a purchase request.
    let mut promotion = false;
    for option in std::iter::once(&item["best_purchase_option"])
        .chain(item["purchase_options"].as_array().into_iter().flatten())
    {
        promotion |= promotion_hint(option);
        if option["is_free_to_keep"] != true || temporary(option) {
            continue;
        }
        let Some(package) = number(&option["packageid"])
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| !matches!(*n, 0 | u32::MAX))
        else {
            continue;
        };
        let Some(ends) =
            number(&option["free_to_keep_ends"]).filter(|t| *t > now && *t <= u32::MAX as u64)
        else {
            continue;
        };
        if number(&option["final_price_in_cents"]) != Some(0)
            || !zero_or_missing(&option["bundleid"])
            || !option["included_game_count"].is_null()
                && number(&option["included_game_count"]) != Some(1)
            || !off(&option["is_commercial_license"])
            || !option["recurrence_info"].is_null()
            || !off(&option["requires_shipping"])
            || !off(&option["must_purchase_as_set"])
            || !off(&option["is_edition"])
            || !zero_or_missing(&option["free_with_master_sub_appid"])
        {
            continue;
        }
        return Some(Offer::Giveaway { package, ends });
    }
    (!promotion && item["is_free"] == true).then_some(Offer::FreeGame)
}

fn verify(app: u32, country: Option<String>, region: Region) -> Result<Offer, &'static str> {
    let cc = country
        .as_deref()
        .filter(|v| v.len() == 2 && v.bytes().all(|b| b.is_ascii_alphabetic()))
        .unwrap_or_else(|| region.steam());
    let request = json!({"ids":[{"appid":app}],"context":{"language":"russian","country_code":cc.to_ascii_uppercase()},
        "data_request":{"include_release":true,"include_all_purchase_options":true}});
    let input =
        url::form_urlencoded::byte_serialize(request.to_string().as_bytes()).collect::<String>();
    let path = format!("/IStoreBrowseService/GetItems/v1/?input_json={input}");
    // Bypass the two-hour storefront cache. No credentials in this request.
    let reply = crate::native::fetch("api.steampowered.com", &path, false)
        .filter(|v| v.len() <= 1024 * 1024)
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .ok_or("Не удалось проверить предложение в Steam")?;
    offer(&reply["response"]["store_items"][0], app, library::now())
        .ok_or("Steam не подтвердил бесплатную версию для этого аккаунта")
}

#[derive(Clone, Copy)]
pub enum Action {
    Open { game: usize, app: u32 },
    Next(u64, bool),
    Confirm(u64),
    Website(u64),
}

#[derive(Clone)]
pub(crate) struct Seat {
    pub slot: u64,
    pub steam: u64,
    pub name: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Stage {
    #[default]
    Ready,
    Checking,
    Request,
    Sync,
    Awaiting,
    Complete,
    NeedsLogin,
    AlreadyOwned,
    Problem(&'static str),
}

impl Stage {
    pub fn running(self) -> bool {
        matches!(self, Self::Checking | Self::Request | Self::Sync)
    }
    pub fn status(self) -> &'static str {
        match self {
            Self::Ready => "Установка начнётся только по вашей команде.",
            Self::Checking => "Проверяем предложение в Steam…",
            Self::Request => "Запрашиваем лицензию в Steam…",
            Self::Sync => "Ждём подтверждения из библиотеки Steam…",
            Self::Awaiting => {
                "Steam пока не подтвердил лицензию. Проверьте библиотеку после повторного входа."
            }
            Self::Complete => "Игра добавлена в вашу библиотеку.",
            Self::AlreadyOwned => "У этого аккаунта уже есть игра.",
            Self::NeedsLogin => "Войдите в Steam и дождитесь загрузки библиотеки.",
            Self::Problem(message) => message,
        }
    }
}
#[derive(Default)]
pub(crate) struct State {
    pub ticket: u64,
    pub app: u32,
    pub title: String,
    pub seats: Vec<Seat>,
    pub index: usize,
    pub stage: Stage,
    expected: Option<Offer>,
    connection: Option<FreeLicense>,
    profile: u64,
    region: Region,
}
impl State {
    pub fn clear(&mut self) {
        *self = Self {
            ticket: self.ticket.wrapping_add(1),
            ..Default::default()
        };
    }
    fn transition(&mut self, stage: Stage) -> u64 {
        self.stage = stage;
        self.ticket = self.ticket.wrapping_add(1);
        self.ticket
    }
    pub fn price_caption(&self) -> String {
        if self.expected.is_none_or(|o| !o.live(library::now())) {
            return "Проверьте условия в Steam".into();
        }
        if let Some(Offer::Giveaway { ends, .. }) = self.expected {
            if let Ok(date) = jiff::Timestamp::from_second(ends as i64) {
                let local = date.to_zoned(jiff::tz::TimeZone::system());
                return format!(
                    "Раздача до {}  ·  Бесплатно",
                    local.strftime("%d.%m, %H:%M")
                );
            }
        }
        "Steam  ·  Бесплатно".into()
    }
    pub fn owner(&self) -> Option<&Seat> {
        self.seats.get(self.index)
    }
    fn can_submit(&self, ticket: u64) -> bool {
        self.ticket == ticket && self.stage == Stage::Ready && self.owner().is_some()
    }
}

fn outcome(result: Result<Grant, Failure>) -> Stage {
    match result {
        Ok(Grant::App | Grant::PackageOnly) | Err(Failure::Unconfirmed) => Stage::Sync,
        Err(Failure::Busy) => Stage::Problem("Steam занят. Повторите попытку позже."),
        Err(Failure::RateLimited) => Stage::Problem("Steam временно ограничил запросы лицензий."),
        Err(Failure::Rejected(code)) => {
            crate::native::log(&format!(
                "Steam free license request declined, EResult {code}"
            ));
            Stage::Problem("Steam отклонил запрос. Проверьте условия в магазине.")
        }
        Err(Failure::NoGrant) => Stage::Problem("Steam не выдал лицензию для этой игры."),
        Err(Failure::Disconnected) => Stage::Problem("Соединение со Steam прервано."),
    }
}

fn has_app(user: &accounts::Steam, app: u32) -> bool {
    user.personal_license(app, None)
}
fn can_request(user: &accounts::Steam) -> bool {
    user.grant_catalog_ready() && user.free_license.is_some()
}

impl Launcher {
    pub(crate) fn steam_terms(&self, app: u32) -> Option<Offer> {
        if matches!(app, 0 | u32::MAX) || !self.region.includes(Store::Steam) {
            return None;
        }
        let now = library::now();
        if let Some(data) = self
            .rt
            .product_data
            .get(&app)
            .filter(|d| d.has_steam_quote())
        {
            // A newer paid or expired quote supersedes the older catalog.
            if data.steam_quote_rejected || crate::product::paid_label(&data.price) {
                return None;
            }
            return data.steam_free.filter(|offer| offer.live(now));
        }
        self.rt
            .shop
            .as_ref()
            .filter(|s| s.region == self.region)
            .and_then(|s| s.gift_terms.get(&app).copied())
            .or_else(|| self.wish_steam_terms(app))
            .filter(|offer| offer.live(now))
    }
    pub(crate) fn additional_steam_claim(&self, i: usize) -> Option<Cmd> {
        let id = self.stores(i).0;
        if id == 0
            || !self
                .rt
                .all_steam()
                .any(|u| can_request(u) && !has_app(u, id))
        {
            return None;
        }
        let cmd = self.steam_offer_cmd(i, id);
        matches!(cmd, Cmd::FreeLicense(_)).then_some(cmd)
    }

    pub(crate) fn steam_offer_cmd(&self, i: usize, app: u32) -> Cmd {
        if self.games.get(i).is_some_and(|g| !self.hidden(g))
            && self.stores(i).0 == app
            && self.steam_terms(app).is_some()
        {
            Cmd::FreeLicense(Action::Open { game: i, app })
        } else {
            Cmd::Link(app, Link::Store)
        }
    }

    fn claim_account(&self) -> Option<&accounts::Steam> {
        let request = &self.rt.claim;
        let seat = request.owner()?;
        if self.rt.profile_key != request.profile
            || self.rt.selected_profile_key() != request.profile
            || self.region != request.region
            || !self.region.includes(Store::Steam)
            || self.blocked(request.app, &request.title)
        {
            return None;
        }
        self.rt.all_steam().find(|user| {
            user.generation == seat.slot
                && user.id == Some(seat.steam)
                && user.connected()
                && request.connection.as_ref().is_none_or(|sent| {
                    user.free_license
                        .as_ref()
                        .is_some_and(|active| sent.same_session(active))
                })
        })
    }

    fn claim_step(&mut self, step: Stage, cx: &mut Cx) -> u64 {
        let visible = self.popup == D::FreeLicense(self.rt.claim.ticket);
        let id = self.rt.claim.transition(step);
        if visible {
            self.popup = D::FreeLicense(id);
        }
        cx.notify();
        id
    }

    fn open_claim(&mut self, i: usize, app: u32, cx: &mut Cx) {
        let Some(game) = self.games.get(i) else {
            return;
        };
        let Some(expected) = self
            .steam_terms(app)
            .filter(|_| self.stores(i).0 == app && !self.hidden(game))
        else {
            self.notice("Предложение изменилось. Проверьте стоимость.");
            return;
        };
        if self.rt.claim.stage == Stage::Checking
            && self.popup != D::FreeLicense(self.rt.claim.ticket)
        {
            self.rt.claim.clear();
        }
        if self.rt.claim.stage == Stage::Awaiting
            && self.rt.claim.app == app
            && self.claim_account().is_some()
        {
            self.popup = D::FreeLicense(self.rt.claim.ticket);
            return;
        }
        if self.rt.claim.stage.running() {
            if self.rt.claim.app == app {
                self.popup = D::FreeLicense(self.rt.claim.ticket)
            } else {
                self.notice("Дождитесь завершения предыдущего запроса Steam.")
            }
            return;
        }
        let mut owned = false;
        let mut seats = Vec::new();
        for user in self.rt.all_steam() {
            let Some(steam) = user.id else { continue };
            if has_app(user, app) {
                owned = true;
                continue;
            }
            if !can_request(user) {
                continue;
            }
            let name = if user.name.trim().is_empty() {
                format!("Steam · {:04}", steam % 10000)
            } else {
                user.name.clone()
            };
            seats.push(Seat {
                slot: user.generation,
                steam,
                name,
            });
        }
        let stage = if !seats.is_empty() {
            Stage::Ready
        } else if owned {
            Stage::AlreadyOwned
        } else {
            Stage::NeedsLogin
        };
        self.rt.claim = State {
            app,
            title: game.title.clone(),
            seats,
            stage,
            ticket: self.rt.claim.ticket.wrapping_add(1),
            expected: Some(expected),
            connection: None,
            profile: self.rt.profile_key,
            region: self.region,
            index: 0,
        };
        self.popup = D::FreeLicense(self.rt.claim.ticket);
        cx.notify();
    }

    pub(crate) fn claim_action(&mut self, action: Action, cx: &mut Cx) {
        let s = &self.rt.claim;
        match action {
            Action::Open { game, app } => self.open_claim(game, app, cx),
            Action::Next(ticket, forward)
                if self.popup == D::FreeLicense(ticket)
                    && s.can_submit(ticket)
                    && s.seats.len() > 1 =>
            {
                let len = s.seats.len();
                self.rt.claim.index = (s.index + if forward { 1 } else { len - 1 }) % len;
                self.claim_step(Stage::Ready, cx);
            }
            Action::Website(ticket)
                if self.popup == D::FreeLicense(ticket)
                    && s.ticket == ticket
                    && !s.stage.running()
                    && s.app > 0
                    && self.region.includes(Store::Steam)
                    && !self.blocked(s.app, &s.title) =>
            {
                let app = s.app;
                self.popup = D::None;
                self.act(A::Ui(Cmd::Link(app, Link::Store)), cx);
            }
            Action::Confirm(ticket)
                if self.popup == D::FreeLicense(ticket) && s.can_submit(ticket) && !self.demo =>
            {
                if !s
                    .expected
                    .is_some_and(|o| o.matches(self.steam_terms(s.app), library::now()))
                {
                    self.claim_step(
                        Stage::Problem("Условия изменились. Проверьте предложение в Steam."),
                        cx,
                    );
                    return;
                }
                let Some(user) = self.claim_account().filter(|u| can_request(u)) else {
                    self.claim_step(Stage::NeedsLogin, cx);
                    return;
                };
                if has_app(user, s.app) {
                    self.claim_step(Stage::AlreadyOwned, cx);
                    return;
                }
                let Some(client) = user.free_license.clone() else {
                    return;
                };
                let app = s.app;
                let country = user.snapshot().and_then(|u| u.country);
                let region = self.region;
                let check = self.claim_step(Stage::Checking, cx);
                let job = cx
                    .background_executor()
                    .spawn(async move { verify(app, country, region) });
                cx.spawn(async move |weak, cx| {
                    let reply = job.await;
                    let _ = weak.update(cx, |launcher, cx| {
                        launcher.claim_verified(check, client, reply, cx)
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    fn claim_verified(
        &mut self,
        check: u64,
        client: FreeLicense,
        reply: Result<Offer, &'static str>,
        cx: &mut Cx,
    ) {
        let s = &self.rt.claim;
        if s.ticket != check || s.stage != Stage::Checking {
            return;
        }
        if self.popup != D::FreeLicense(check) {
            self.claim_step(Stage::Problem("Запрос отменён."), cx);
            return;
        }
        let result = match reply {
            Ok(offer) => offer,
            Err(error) => {
                self.claim_step(Stage::Problem(error), cx);
                return;
            }
        };
        let now = library::now();
        if !result.matches(s.expected, now) || self.steam_terms(s.app) != Some(result) {
            self.claim_step(
                Stage::Problem("Условия изменились. Проверьте предложение в Steam."),
                cx,
            );
            return;
        }
        let Some(user) = self.claim_account().filter(|u| {
            can_request(u)
                && u.free_license
                    .as_ref()
                    .is_some_and(|current| current.same_session(&client))
        }) else {
            self.claim_step(Stage::NeedsLogin, cx);
            return;
        };
        if has_app(user, s.app) {
            self.claim_step(Stage::AlreadyOwned, cx);
            return;
        }
        let Some(runtime) = accounts::service() else {
            self.claim_step(Stage::Problem("Служба Steam недоступна."), cx);
            return;
        };
        let Some(owner) = user.id else {
            return;
        };
        let app = s.app;
        self.rt.claim.expected = Some(result);
        self.rt.claim.connection = Some(client.clone());
        let pending = self.claim_step(Stage::Request, cx);
        let task = runtime.spawn(async move { client.request_confirmed(owner, app).await });
        cx.spawn(async move |weak, cx| {
            let response = task.await.unwrap_or(Err(Failure::Unconfirmed));
            let Ok(Some(ticket)) = weak.update(cx, |a, cx| a.claim_response(pending, response, cx))
            else {
                return;
            };
            // ClientLicenseList is a server push. Allow it to arrive before asking for
            // another PICS pass, and never reissue a grant on lost or slow replies.
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let waiting = weak.update(cx, |a, cx| {
                if a.rt.claim.ticket != ticket || a.rt.claim.stage != Stage::Sync {
                    return false;
                }
                let Some(user) = a.claim_account() else {
                    a.claim_step(Stage::NeedsLogin, cx);
                    return false;
                };
                if !user.licenses_changing {
                    user.send(RunCommand::GetLibrary);
                }
                true
            });
            if !matches!(waiting, Ok(true)) {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_secs(65))
                .await;
            let _ = weak.update(cx, |a, cx| {
                if a.rt.claim.ticket == ticket && a.rt.claim.stage == Stage::Sync {
                    let stage = if a.claim_account().is_some() {
                        Stage::Awaiting
                    } else {
                        Stage::NeedsLogin
                    };
                    a.claim_step(stage, cx);
                }
            });
        })
        .detach();
    }

    fn claim_response(
        &mut self,
        pending: u64,
        response: Result<Grant, Failure>,
        cx: &mut Cx,
    ) -> Option<u64> {
        if self.rt.claim.ticket != pending || self.rt.claim.stage != Stage::Request {
            return None;
        }
        let stage = outcome(response);
        if stage != Stage::Sync {
            self.claim_step(stage, cx);
            return None;
        }
        let Some(user) = self.claim_account() else {
            self.claim_step(Stage::NeedsLogin, cx);
            return None;
        };
        let generation = user.generation;
        self.rt.checkout = Some(Instant::now());
        let ticket = self.claim_step(Stage::Sync, cx);
        self.check_claim_inventory(generation, cx);
        (self.rt.claim.stage == Stage::Sync).then_some(ticket)
    }

    pub(crate) fn check_claim_inventory(&mut self, generation: u64, cx: &mut Cx) {
        let s = &self.rt.claim;
        if !matches!(s.stage, Stage::Sync | Stage::Awaiting)
            || s.owner().is_none_or(|seat| seat.slot != generation)
        {
            return;
        }
        let package = match s.expected {
            Some(Offer::Giveaway { package, .. }) => Some(package),
            Some(Offer::FreeGame) => None,
            None => return,
        };
        if self
            .claim_account()
            .is_some_and(|user| user.personal_license(s.app, package))
        {
            self.claim_step(Stage::Complete, cx);
        }
    }
}

#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn preview_claim(&mut self, complete: bool, cx: &mut Cx) {
        let i = self.index("cs2");
        self.sample_players(i, true, cx);
        self.games[i].owned = complete;
        self.games[i].drive = '-';
        self.games[i].sources.clear();
        let data = crate::product_data::Details {
            price: "Бесплатно".into(),
            steam_free: Some(Offer::FreeGame),
            title: self.games[i].title.clone(),
            media: vec![crate::product_data::Media {
                title: self.games[i].title.clone(),
                thumbnail: "cs2".into(),
                url: "cs2".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        self.rt.product_data.insert(730, std::sync::Arc::new(data));
        self.goto(crate::P::Shop);
        self.goto(crate::P::Game(i));
        let seats = self
            .rt
            .all_steam()
            .filter_map(|u| {
                Some(Seat {
                    slot: u.generation,
                    steam: u.id?,
                    name: u.name.clone(),
                })
            })
            .collect();
        self.rt.claim = State {
            title: self.games[i].title.clone(),
            app: 730,
            ticket: 1,
            seats,
            expected: Some(Offer::FreeGame),
            stage: if complete {
                Stage::Complete
            } else {
                Stage::Ready
            },
            ..Default::default()
        };
        self.popup = D::FreeLicense(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    fn game() -> Value {
        json!({"appid":730,"id":730,"success":1,"item_type":0,"type":0,"visible":true,
            "release":{"steam_release_date":1},"is_free":true,
            "purchase_options":[{"packageid":19,"final_price_in_cents":"1499"}]})
    }
    fn gift() -> Value {
        let mut v = game();
        v["is_free"] = json!(false);
        v["best_purchase_option"] = json!({"is_free_to_keep":true,"packageid":10,"final_price_in_cents":"0",
                "included_game_count":1,"free_to_keep_ends":80});
        v
    }

    #[test]
    fn only_a_released_base_game_can_receive_a_free_license() {
        let v = game();
        assert_eq!(offer(&v, 730, 40), Some(Offer::FreeGame));
        assert_eq!(offer(&v, 570, 40), None);
        for (field, bad) in [
            ("id", json!(10)),
            ("type", json!(4)),
            ("item_type", json!(1)),
            ("visible", json!(false)),
            ("release", json!({"steam_release_date":50})),
            (
                "release",
                json!({"steam_release_date":1,"is_coming_soon":true}),
            ),
            ("is_demo", json!(true)),
            ("is_free_temporarily", json!(true)),
            ("free_weekend", json!({})),
            ("is_free", json!(false)),
        ] {
            let mut other = v.clone();
            other[field] = bad;
            assert_eq!(offer(&other, 730, 40), None, "{field}");
        }
    }

    #[test]
    fn a_discount_does_not_prove_a_permanent_giveaway() {
        let mut v = gift();
        let deal = Offer::Giveaway {
            package: 10,
            ends: 80,
        };
        assert_eq!(offer(&v, 730, 79), Some(deal));
        assert_eq!(offer(&v, 730, 80), None);
        assert!(!deal.matches(
            Some(Offer::Giveaway {
                package: 12,
                ends: 80
            }),
            79
        ));
        assert!(!deal.matches(Some(Offer::FreeGame), 79));
        assert!(!deal.matches(Some(deal), 80));
        for (field, bad) in [
            ("is_free_to_keep", json!(false)),
            ("packageid", json!(0)),
            ("included_game_count", json!(3)),
            ("final_price_in_cents", json!("1")),
            ("bundleid", json!(5)),
            ("recurrence_info", json!({})),
            ("free_with_master_sub_appid", json!(8)),
            ("is_commercial_license", json!(true)),
            ("is_edition", json!(true)),
        ] {
            let mut other = v.clone();
            other["best_purchase_option"][field] = bad;
            assert_eq!(offer(&other, 730, 40), None, "{field}");
        }
        v["best_purchase_option"] =
            json!({"discount_pct":100,"original_price_in_cents":"599","final_price_in_cents":0});
        assert_eq!(offer(&v, 730, 40), None);
    }

    #[test]
    fn weekend_and_invalid_terms_cannot_fall_back_to_free_to_play() {
        for (field, invalid) in [
            ("free_weekend", json!(true)),
            ("is_free_temporarily", json!("true")),
            ("parent_appid", json!(5)),
        ] {
            let mut item = game();
            item[field] = invalid;
            assert!(offer(&item, 730, 30).is_none());
        }
        for (field, invalid) in [
            ("is_free_to_keep", json!(false)),
            ("final_price_in_cents", json!("+0")),
            ("free_to_keep_ends", json!(30)),
            ("free_to_keep_ends", json!(u64::MAX)),
            ("free_to_keep_ends", Value::Null),
            ("packageid", json!(u32::MAX)),
            ("bundleid", json!("oops")),
            ("free_weekend", json!({})),
            ("included_game_count", json!("2")),
        ] {
            let mut item = gift();
            item["is_free"] = json!(true);
            item["best_purchase_option"][field] = invalid;
            assert_eq!(offer(&item, 730, 30), None, "{field}");
        }
        let mut item = game();
        item["best_purchase_option"] = json!({"discount_pct":100,"final_price_in_cents":0});
        assert!(offer(&item, 730, 30).is_none());
        assert!(!Offer::Giveaway {
            package: 0,
            ends: 100
        }
        .live(30));
    }

    fn demo(a: &mut Launcher, cx: &mut Cx) -> usize {
        let i = a.index("cs2");
        a.sample_players(i, true, cx);
        a.region = Region::for_store(Store::Steam);
        let seats =
            a.rt.all_steam()
                .map(|u| Seat {
                    slot: u.generation,
                    steam: u.id.unwrap(),
                    name: u.name.clone(),
                })
                .collect();
        a.rt.claim = State {
            title: a.games[i].title.clone(),
            app: 730,
            ticket: 19,
            seats,
            expected: Some(Offer::FreeGame),
            region: a.region,
            profile: a.rt.profile_key,
            ..Default::default()
        };
        a.popup = D::FreeLicense(19);
        i
    }

    #[gpui::test]
    fn new_actor_or_dismissal_invalidates_a_previous_confirmation(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            demo(a, cx);
            a.act(A::Ui(Cmd::FreeLicense(Action::Next(19, true))), cx);
            assert_eq!(a.rt.claim.index, 1);
            assert_eq!(a.rt.claim.ticket, 20);
            assert!(a.claim_account().is_some_and(|s| s.name == "Mira"));
            a.demo = false;
            a.act(A::Ui(Cmd::FreeLicense(Action::Confirm(19))), cx);
            assert!(a.rt.claim.stage == Stage::Ready);
            a.rt.profile_key += 1;
            assert!(a.claim_account().is_none());
            a.rt.profile_key -= 1;
            a.rt.hidden_steam.insert(730);
            assert!(a.claim_account().is_none());
            a.rt.hidden_steam.clear();
            let ticket = a.claim_step(Stage::Checking, cx);
            a.act(A::Dismiss, cx);
            assert!(a.popup == D::None && a.rt.claim.ticket != ticket);
            assert!(!a.rt.claim.can_submit(ticket));
        });
    }

    #[gpui::test]
    fn late_reply_survives_same_profile_refresh_and_needs_the_right_package(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            demo(a, cx);
            a.rt.claim.expected = Some(Offer::Giveaway {
                package: 60,
                ends: library::now() + 30,
            });
            let owner = a.rt.steam.generation;
            let ticket = a.claim_step(Stage::Request, cx);
            a.act(A::Dismiss, cx);
            a.rt.session = 9;
            a.rt.loading = true;
            a.apply_report(library::Report {
                region: a.region,
                user: a.rt.user,
                profile_key: a.rt.profile_key,
                games: a.games.clone(),
                ..Default::default()
            });
            assert_eq!(a.rt.claim.ticket, ticket);
            assert!(a
                .claim_response(ticket, Ok(Grant::PackageOnly), cx)
                .is_some());
            assert!(a.rt.claim.stage == Stage::Sync);
            a.rt.steam.set_test_personal(730, 61);
            a.check_claim_inventory(owner, cx);
            assert!(a.rt.claim.stage == Stage::Sync);
            a.rt.steam.set_test_personal(730, 60);
            a.check_claim_inventory(owner + 1, cx);
            assert!(a.rt.claim.stage == Stage::Sync);
            a.check_claim_inventory(owner, cx);
            assert!(a.rt.claim.stage == Stage::Complete && a.popup == D::None);
            assert!(a
                .claim_response(ticket, Err(Failure::Disconnected), cx)
                .is_none());
            assert!(a.rt.claim.stage == Stage::Complete);
        });
    }

    #[gpui::test]
    fn neither_an_unconfirmed_reply_nor_a_rejection_is_a_license(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            demo(a, cx);
            let owner = a.rt.steam.generation;
            let ticket = a.claim_step(Stage::Request, cx);
            assert!(a
                .claim_response(ticket, Err(Failure::Unconfirmed), cx)
                .is_some());
            assert!(a.rt.claim.stage == Stage::Sync);
            let ticket = a.claim_step(Stage::Request, cx);
            a.rt.steam.set_test_personal(730, 61);
            assert!(a
                .claim_response(ticket, Err(Failure::NoGrant), cx)
                .is_none());
            a.check_claim_inventory(owner, cx);
            assert!(matches!(a.rt.claim.stage, Stage::Problem(_)));
        });
    }

    #[gpui::test]
    fn paid_and_expired_offers_cannot_submit_and_hidden_games_cannot_open(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = demo(a, cx);
            a.rt.claim.clear();
            a.popup = D::None;
            let put = |a: &mut Launcher, terms: Option<Offer>| {
                a.rt.product_data.insert(
                    730,
                    std::sync::Arc::new(crate::product_data::Details {
                        steam_free: terms,
                        price: if terms.is_some() {
                            "Бесплатно".into()
                        } else {
                            "100 ₴".into()
                        },
                        ..Default::default()
                    }),
                );
            };
            put(a, None);
            assert!(matches!(a.product(i), A::Ui(Cmd::Link(730, Link::Store))));
            put(
                a,
                Some(Offer::Giveaway {
                    package: 4,
                    ends: 1,
                }),
            );
            assert_eq!(a.product_prices(i)[0].1, "Уточнить цену");
            put(a, Some(Offer::FreeGame));
            assert!(matches!(a.product(i), A::Ui(Cmd::FreeLicense(_))));
            a.act(a.product(i), cx);
            assert!(matches!(a.popup, D::FreeLicense(_)) && a.rt.claim.stage == Stage::NeedsLogin);
            a.rt.prefs.hidden.insert(a.games[i].uid.clone());
            a.open_claim(i, 730, cx);
            assert!(a.popup == D::Notice);
        });
    }

    #[test]
    #[ignore = "read-only public Steam StoreBrowse offers, no login or grants"]
    fn public_offers_distinguish_free_games_from_paid_games() {
        for id in [730, 570, 1172470] {
            assert_eq!(
                verify(id, Some("UA".into()), Region::default()),
                Ok(Offer::FreeGame),
                "{id}"
            );
        }
        let paid = verify(1091500, Some("UA".into()), Region::default()).unwrap_err();
        assert!(paid.starts_with("Steam не подтвердил"));
    }
}
