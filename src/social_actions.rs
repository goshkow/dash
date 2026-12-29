//! Friend actions use stable service identities. A change is always reviewed
//! first, then bound to the same signed-in account on both sides of the await.
use crate::{accounts::epic_social as epic, native, Cx, Launcher, Store, D};
use dash_cm::{FriendAction, Relation, SocialError};
use gpui::{ClipboardItem, KeyDownEvent};
mod aliases;
mod friends;
mod steam_alias;
pub(crate) use friends::{FriendRoute, FriendVisit};
use std::{
    future::Future,
    time::{Duration, Instant},
};

const CHANGED: &str = "Список друзей изменился. Проверьте его ещё раз.";
const LOGIN: &str = "Подключите аккаунт в настройках DASH.";
const INPUT: &str = "Укажите код друга, SteamID или ссылку на профиль.";
const UNKNOWN: &str = "Steam не подтвердил действие. Проверьте список друзей.";
const NO_LOBBY: &str = "Игра, лобби или статус друга изменились. Проверьте приглашение ещё раз.";
const NOT_QUEUED: &str = "Запрос не отправлен. Подключение Steam занято или закрыто.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Add(Store),
    Requests { outgoing: bool, page: usize },
    Lobby(u64),
    Confirm(u64),
    Alias(u64),
}

#[derive(Clone, Copy)]
pub enum Action {
    Star(crate::accounts::profiles::FriendMark),
    Mute(crate::accounts::profiles::FriendMark),
    Friend(FriendVisit, FriendRoute),
    Add(Store),
    Paste,
    CopyCode,
    CopyEpicId(u64, u64),
    EpicSteam(u64, u64, u64),
    Alias(u64, u64),
    SteamAlias(u64, u64, u64),
    SaveAlias(u64, bool),
    BackAlias(u64),
    Search,
    Review(Store, u64, FriendAction),
    Request(Store, u64, u64, FriendAction),
    Lobby(u64),
    Submit(u64),
}

#[derive(Clone, PartialEq, Eq)]
enum Session {
    Steam(u64, u64),
    Epic(String, u64),
}

#[derive(Clone)]
pub enum Target {
    Steam(u64, String),
    Epic(epic::Peer),
}

impl Target {
    pub fn store(&self) -> Store {
        match self {
            Self::Steam(..) => Store::Steam,
            Self::Epic(_) => Store::Epic,
        }
    }

    pub fn id(&self) -> u64 {
        match self {
            Self::Steam(id, _) => *id,
            Self::Epic(p) => p.id,
        }
    }

    pub fn name(&self) -> String {
        let name = match self {
            Self::Steam(_, name) => name,
            Self::Epic(p) => &p.name,
        };
        let name = name
            .chars()
            .filter(|c| !unsafe_char(*c))
            .take(80)
            .collect::<String>();
        if name.trim().is_empty() {
            self.address()
        } else {
            name
        }
    }

    pub fn address(&self) -> String {
        match self {
            Self::Steam(id, _) => format!("SteamID  {id}"),
            Self::Epic(p) => format!("Epic ID  {}", p.account),
        }
    }
}

#[derive(Clone)]
pub struct Review {
    pub target: Target,
    pub action: FriendAction,
    session: Session,
}

#[derive(Default)]
pub struct State {
    pub query: crate::messenger::Editor,
    pub error: Option<&'static str>,
    pub copied: bool,
    epic_copied: Option<(u64, u64, Instant)>,
    alias: Option<aliases::Edit>,
    steam_alias: Option<steam_alias::Edit>,
    pub busy: bool,
    pub review: Option<Review>,
    lobby_window: Option<(u64, Session, Instant)>,
    serial: u64,
    submitting: Option<u64>,
}

fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

impl State {
    fn reset(&mut self) {
        *self = Self {
            serial: self.serial.wrapping_add(1),
            submitting: self.submitting,
            ..Self::default()
        };
    }

    fn insert(&mut self, text: &str) {
        if self.busy {
            return;
        }
        if text.len() > 720 || text.chars().any(unsafe_char) || !self.query.replace(text, 180) {
            self.error = Some("Проверьте длину и символы в поле поиска.");
            return;
        }
        self.error = None;
    }
}

/// Numeric friend codes are account IDs, not SteamIDs. Never fetch the URL
/// supplied by the user. Reconstruct a single path under steamcommunity.com.
#[derive(Debug, PartialEq, Eq)]
enum SteamProfile {
    Id(u64),
    Vanity(String),
}

fn steam_profile(input: &str) -> Option<SteamProfile> {
    let input = input.trim();
    if input.bytes().all(|b| b.is_ascii_digit()) {
        let n = input.parse::<u64>().ok()?;
        let id = if n <= u32::MAX as u64 {
            0x0110_0001_0000_0000 | n
        } else {
            n
        };
        return dash_cm::is_person(id).then_some(SteamProfile::Id(id));
    }
    let path = input
        .strip_prefix("https://")
        .unwrap_or(input)
        .strip_prefix("steamcommunity.com/")?
        .trim_end_matches('/');
    let (kind, key) = path.split_once('/')?;
    if key.is_empty()
        || key.len() > 64
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return None;
    }
    match kind {
        "profiles" => key
            .parse::<u64>()
            .ok()
            .filter(|&id| dash_cm::is_person(id))
            .map(SteamProfile::Id),
        "id" => Some(SteamProfile::Vanity(key.into())),
        _ => None,
    }
}

fn steam_identity(expected: &SteamProfile, xml: &[u8]) -> Option<Target> {
    let doc = roxmltree::Document::parse_with_options(
        std::str::from_utf8(xml).ok()?,
        roxmltree::ParsingOptions {
            nodes_limit: 24000,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if !root.has_tag_name("profile") {
        return None;
    }
    let value = |key: &str| {
        root.children()
            .find(|e| e.has_tag_name(key))
            .and_then(|e| e.text())
    };
    let id = value("steamID64")?.parse().ok()?;
    match expected {
        SteamProfile::Id(expected) if id != *expected => return None,
        SteamProfile::Vanity(slug) if !value("customURL")?.eq_ignore_ascii_case(slug) => {
            return None
        }
        _ => {}
    }
    let name = value("steamID")?.trim();
    (dash_cm::is_person(id) && !name.is_empty()).then(|| Target::Steam(id, name.to_owned()))
}

fn lookup_steam(query: &str) -> Result<Target> {
    let expected = steam_profile(query).ok_or(INPUT)?;
    let path = match &expected {
        SteamProfile::Id(id) => format!("/profiles/{id}/?xml=1"),
        SteamProfile::Vanity(name) => format!("/id/{name}/?xml=1"),
    };
    let xml = native::fetch("steamcommunity.com", &path, false)
        .ok_or("Steam не отвечает. Повторите поиск позже.")?;
    steam_identity(&expected, &xml).ok_or("Не удалось проверить профиль Steam. Проверьте код.")
}

async fn epic_task<T: Send + 'static>(
    job: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    crate::accounts::service()
        .ok_or(LOGIN)?
        .spawn(async move {
            tokio::time::timeout(Duration::from_secs(30), job)
                .await
                .map_err(|_| "Нет подтверждения от Epic Games. Обновите список.")?
        })
        .await
        .map_err(|_| LOGIN)?
}

fn success(action: FriendAction) -> &'static str {
    match action {
        FriendAction::Add => "Заявка в друзья отправлена.",
        FriendAction::Accept => "Заявка принята. Теперь вы друзья.",
        FriendAction::Decline => "Заявка отклонена.",
        FriendAction::Cancel => "Заявка отозвана.",
        FriendAction::Remove => "Игрок удалён из друзей.",
        FriendAction::Invite(_) => {
            "Запрос отправлен в Steam. Доставка приглашения не подтверждается."
        }
    }
}

fn steam_error(action: FriendAction, error: SocialError) -> &'static str {
    match error {
        SocialError::Changed if matches!(action, FriendAction::Invite(_)) => NO_LOBBY,
        SocialError::Unconfirmed if matches!(action, FriendAction::Invite(_)) => {
            "Не удалось проверить отправку запроса в Steam. Повторно запрос не отправлялся."
        }
        SocialError::Changed => CHANGED,
        SocialError::Unconfirmed => UNKNOWN,
        SocialError::Rejected(15) => "Steam не разрешил это действие.",
        SocialError::Rejected(25) => "В Steam достигнут лимит друзей.",
        SocialError::Rejected(84) => "Слишком много запросов. Повторите позже.",
        SocialError::Rejected(_) => "Steam отклонил запрос. Проверьте список друзей.",
    }
}

impl Launcher {
    fn social_session(&self, store: Store) -> Option<Session> {
        if self.demo {
            return None;
        }
        match store {
            Store::Steam if self.rt.steam.connected() && self.rt.steam.social.is_some() => {
                Some(Session::Steam(self.rt.steam.id?, self.rt.steam.generation))
            }
            Store::Epic if self.rt.egs.session.is_some() && !self.rt.egs.id.is_empty() => Some(
                Session::Epic(self.rt.egs.id.clone(), self.rt.egs.generation),
            ),
            _ => None,
        }
    }

    pub fn social_connected(&self, store: Store) -> bool {
        self.social_session(store).is_some()
    }

    pub fn review_active(&self, review: &Review) -> bool {
        self.social_session(review.target.store()).as_ref() == Some(&review.session)
    }

    pub fn request_generation(&self, store: Store) -> u64 {
        match store {
            Store::Steam => self.rt.steam.generation,
            Store::Epic => self.rt.egs.generation,
            Store::Local => 0,
        }
    }

    pub fn requests(&self, outgoing: bool) -> Vec<Target> {
        let mut rows = vec![];
        if let Some(api) = &self.rt.steam.social {
            rows.extend(
                api.pending(outgoing)
                    .into_iter()
                    .map(|(id, name)| Target::Steam(id, name)),
            );
        }
        if self.social_connected(Store::Epic) {
            let roster = &self.rt.egs.social;
            let peers = if outgoing {
                &roster.outgoing
            } else {
                &roster.incoming
            };
            rows.extend(peers.iter().cloned().map(Target::Epic));
        }
        rows
    }

    pub fn request_count(&self, outgoing: bool) -> usize {
        let steam = self
            .rt
            .steam
            .social
            .as_ref()
            .map_or(0, |s| s.pending_count(outgoing));
        if self.rt.egs.session.is_none() {
            return steam;
        }
        let epic = &self.rt.egs.social;
        steam
            + if outgoing {
                epic.outgoing.len()
            } else {
                epic.incoming.len()
            }
    }

    pub fn current_friend(&self, store: Store, id: u64) -> Option<Target> {
        self.social_session(store)?;
        match store {
            Store::Steam
                if self.rt.steam.social.as_ref()?.relation(id) == Some(Relation::Friend) =>
            {
                let person = self.rt.steam.people.get(&id)?;
                (person.store == store && person.id == id)
                    .then(|| Target::Steam(id, person.name.clone()))
            }
            Store::Epic => self.rt.egs.social.friend(id).cloned().map(Target::Epic),
            _ => None,
        }
    }

    fn friend_window(&self, store: Store, id: u64) -> bool {
        matches!(self.popup, D::Friend(i) if self.rt.contacts.get(i)
            .is_some_and(|f| f.id == id && f.store == store))
    }

    pub(crate) fn epic_friend_profile(&self, id: u64) -> Option<&epic::PublicProfile> {
        let account = &self.rt.egs;
        if self.rt.epic_live
            || self.epic_friend_subject(id).is_none()
            || (account.session.is_none() && !self.demo)
        {
            return None;
        }
        account.social.profile(&account.id, id)
    }

    pub(crate) fn epic_friend_steam(&self, id: u64) -> Option<u64> {
        let contact = self.epic_friend_subject(id)?;
        let steam = contact.linked_steam.filter(|id| dash_cm::is_person(*id))?;
        // EOS supplies its own verified links but uses opaque contact handles.
        // They are never keys into the signed-in store account's roster.
        if self.rt.epic_live && self.rt.egs.id.is_empty() && self.rt.egs.session.is_none() {
            return Some(steam);
        }
        (self.epic_friend_profile(id)?.steam == Some(steam)).then_some(steam)
    }

    pub(crate) fn epic_id_copied(&self, id: u64) -> bool {
        matches!(self.social.epic_copied, Some((peer, generation, _))
            if peer == id && generation == self.rt.egs.generation)
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_epic_friend(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        let (owner, roster) = epic::Roster::preview();
        if self.rt.contacts.is_empty() {
            self.rt.contacts = crate::runtime::Runtime::preview().contacts;
        }
        let Some(i) = self.rt.contacts.iter().position(|f| f.store == Store::Epic) else {
            return;
        };
        self.rt.contacts[i] = roster.contacts[0].clone();
        self.rt.egs.id = owner;
        self.rt.egs.social = roster;
        self.goto(crate::P::Friends);
        self.friends_filter = Some(Store::Epic);
        self.popup = D::Friend(i);
        cx.notify();
    }

    pub fn lobby_game(&self, lobby: dash_cm::Lobby) -> Option<&crate::Game> {
        if self.rt.steam.id != Some(self.rt.profile_key)
            || self.rt.steam.social.as_ref()?.lobby() != Some(lobby)
        {
            return None;
        }
        self.games.iter().find(|g| {
            g.steam == lobby.app
                && self.public_game(g)
                && self.rt.playing.contains(&g.uid)
                && !self.rt.starting.contains(&g.uid)
        })
    }

    pub fn invite_candidate(&self, id: u64) -> Option<dash_cm::Lobby> {
        let (peer, session, opened) = self.social.lobby_window.as_ref()?;
        if *peer != id
            || self.popup != D::Social(View::Lobby(id))
            || self.social_session(Store::Steam).as_ref() != Some(session)
        {
            return None;
        }
        let lobby = self.rt.steam.social.as_ref()?.lobby_since(*opened)?;
        self.lobby_game(lobby)?;
        Some(lobby)
    }

    fn review_friend(&mut self, target: Target, action: FriendAction) {
        if self.social.submitting.is_some() {
            self.notice("Дождитесь ответа на предыдущий запрос.");
            return;
        }
        let Some(session) = self.social_session(target.store()) else {
            self.notice(LOGIN);
            return;
        };
        self.social.reset();
        self.social.review = Some(Review {
            target,
            session,
            action,
        });
        self.popup = D::Social(View::Confirm(self.social.serial));
    }

    fn find_friend(&mut self, cx: &mut Cx) {
        let D::Social(View::Add(store)) = self.popup else {
            return;
        };
        let Some(session) = self.social_session(store) else {
            self.notice(LOGIN);
            return;
        };
        if self.social.busy {
            return;
        }
        let query = self.social.query.text.trim().to_owned();
        if query.is_empty() || query.chars().any(unsafe_char) {
            self.social.error = Some("Введите данные игрока.");
            return;
        }
        let serial = self.social.serial;
        self.social.busy = true;
        self.social.error = None;
        let epic = self.rt.egs.session.clone();
        let job =
            cx.background_executor().spawn(async move {
                match store {
                    Store::Steam => lookup_steam(&query),
                    Store::Epic => epic_task(async move {
                        epic::lookup(epic.as_deref().ok_or(LOGIN)?, &query).await
                    })
                    .await
                    .map(Target::Epic),
                    _ => Err(LOGIN),
                }
            });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |app, cx| {
                if app.social.serial != serial || app.popup != D::Social(View::Add(store)) {
                    return;
                }
                app.social.busy = false;
                let result = result.and_then(|target| {
                    if app.social_session(store).as_ref() != Some(&session) {
                        return Err(LOGIN);
                    }
                    let id = target.id();
                    match store {
                        Store::Steam if app.rt.steam.id == Some(id) => {
                            Err("Это ваш профиль Steam.")
                        }
                        Store::Steam => {
                            match app.rt.steam.social.as_ref().and_then(|s| s.relation(id)) {
                                Some(Relation::None) => Ok((target, FriendAction::Add)),
                                Some(Relation::Incoming) => Ok((target, FriendAction::Accept)),
                                Some(Relation::Outgoing) => Err("Заявка уже отправлена."),
                                Some(Relation::Friend) => Err("Вы уже друзья в Steam."),
                                Some(Relation::Restricted) => {
                                    Err("Этому игроку нельзя отправить заявку.")
                                }
                                None => Err("Список друзей Steam ещё загружается."),
                            }
                        }
                        Store::Epic if app.rt.egs.social.friend(id).is_some() => {
                            Err("Вы уже друзья в Epic Games.")
                        }
                        Store::Epic if app.rt.egs.social.outgoing.iter().any(|p| p.id == id) => {
                            Err("Заявка уже отправлена.")
                        }
                        Store::Epic if app.rt.egs.social.incoming.iter().any(|p| p.id == id) => {
                            Ok((target, FriendAction::Accept))
                        }
                        Store::Epic => Ok((target, FriendAction::Add)),
                        _ => Err(LOGIN),
                    }
                });
                match result {
                    Ok((target, action)) => app.review_friend(target, action),
                    Err(error) => app.social.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_friend(&mut self, serial: u64, cx: &mut Cx) {
        if self.popup != D::Social(View::Confirm(serial))
            || serial != self.social.serial
            || self.social.submitting.is_some()
        {
            return;
        }
        let Some(review) = self.social.review.clone() else {
            return;
        };
        let Review {
            action,
            target,
            session,
        } = review;
        let store = target.store();
        if self.social_session(store).as_ref() != Some(&session) {
            self.notice(LOGIN);
            return;
        }
        if let FriendAction::Invite(lobby) = action {
            if store != Store::Steam
                || self.lobby_game(lobby).is_none()
                || self.current_friend(Store::Steam, target.id()).is_none()
            {
                self.notice(NO_LOBBY);
                return;
            }
        }
        // Bind the command to this exact confirmation and CM sender before
        // yielding the GPUI thread. Never retry a write with an unknown result.
        let response = if let Session::Steam(owner, _) = &session {
            let Some(rx) = self
                .rt
                .steam
                .social
                .as_ref()
                .and_then(|s| s.submit(*owner, target.id(), action))
            else {
                self.notice(NOT_QUEUED);
                return;
            };
            Some(rx)
        } else {
            None
        };
        let epic = if let Target::Epic(peer) = &target {
            let Some(change) = self.rt.egs.begin_friend_change(peer.id) else {
                self.notice(LOGIN);
                return;
            };
            self.replace_contacts(Store::Epic, self.rt.egs.contacts.clone());
            Some(change)
        } else {
            None
        };
        self.social.busy = true;
        self.social.submitting = Some(serial);
        let job = cx.background_executor().spawn(async move {
            match target {
                Target::Steam(..) => response
                    .ok_or(NOT_QUEUED)?
                    .await
                    .unwrap_or(Err(SocialError::Unconfirmed))
                    .map_err(|error| steam_error(action, error)),
                Target::Epic(peer) => {
                    let op = match action {
                        FriendAction::Add => epic::Action::Add,
                        FriendAction::Accept => epic::Action::Accept,
                        FriendAction::Decline => epic::Action::Decline,
                        FriendAction::Cancel => epic::Action::Cancel,
                        FriendAction::Remove => epic::Action::Remove,
                        FriendAction::Invite(_) => return Err(CHANGED),
                    };
                    let (api, change) = epic.ok_or(LOGIN)?;
                    epic_task(async move { epic::apply(&api, op, &peer, change).await }).await
                }
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |app, cx| {
                let current = app.social_session(store).as_ref() == Some(&session);
                if app.social.submitting == Some(serial) {
                    app.social.submitting = None;
                }
                if serial != app.social.serial {
                    return;
                }
                app.social.reset();
                if app.popup == D::Social(View::Confirm(serial)) {
                    app.notice(if current {
                        result.err().unwrap_or_else(|| success(action))
                    } else {
                        LOGIN
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn social_action(&mut self, action: Action, cx: &mut Cx) {
        match action {
            Action::Star(change) | Action::Mute(change) => self.change_friend_mark(change, cx),
            Action::Friend(visit, route) => self.friend_route(visit, route, cx),
            Action::Alias(id, generation) => self.open_alias(id, generation),
            Action::SteamAlias(owner, id, generation) => {
                self.open_steam_alias(owner, id, generation)
            }
            Action::SaveAlias(serial, remove) => self.save_alias(serial, remove, cx),
            Action::BackAlias(serial) => self.back_alias(serial),
            Action::Add(store) => {
                self.social.reset();
                self.popup = D::Social(View::Add(store));
            }
            Action::Search => self.find_friend(cx),
            Action::Paste => {
                if matches!(self.popup, D::Social(View::Add(_))) {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        self.social.insert(text.trim());
                    }
                }
            }
            Action::CopyCode => {
                if let Some(Session::Steam(id, _)) = self.social_session(Store::Steam) {
                    cx.write_to_clipboard(ClipboardItem::new_string((id as u32).to_string()));
                    self.social.copied = true;
                }
            }
            Action::CopyEpicId(id, generation) => {
                if self.rt.egs.generation != generation {
                    return;
                }
                let Some(profile) = self.epic_friend_profile(id) else {
                    return;
                };
                cx.write_to_clipboard(ClipboardItem::new_string(profile.peer.account.clone()));
                let copied = Some((id, generation, Instant::now()));
                self.social.epic_copied = copied;
                cx.spawn(async move |weak, cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let _ = weak.update(cx, |app, cx| {
                        if app.social.epic_copied == copied {
                            app.social.epic_copied = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Action::EpicSteam(id, generation, steam) => {
                if self.rt.egs.generation == generation && self.epic_friend_steam(id) == Some(steam)
                {
                    self.show_steam_profile(steam);
                }
            }
            Action::Request(store, id, generation, action) => {
                let D::Social(View::Requests { outgoing, .. }) = self.popup else {
                    return;
                };
                let valid = matches!(
                    (outgoing, action),
                    (false, FriendAction::Accept | FriendAction::Decline)
                        | (true, FriendAction::Cancel)
                );
                if valid && self.request_generation(store) == generation {
                    if let Some(target) = self
                        .requests(outgoing)
                        .into_iter()
                        .find(|t| t.store() == store && t.id() == id)
                    {
                        self.review_friend(target, action);
                        return;
                    }
                }
                self.notice(CHANGED);
            }
            Action::Review(store, id, action) => {
                let target = match action {
                    FriendAction::Remove if self.friend_window(store, id) => {
                        self.current_friend(store, id)
                    }
                    FriendAction::Invite(lobby)
                        if store == Store::Steam && self.invite_candidate(id) == Some(lobby) =>
                    {
                        self.current_friend(store, id)
                    }
                    _ => None,
                };
                if let Some(target) = target {
                    self.review_friend(target, action)
                } else if matches!(action, FriendAction::Invite(_)) {
                    self.notice(NO_LOBBY)
                } else {
                    self.notice(CHANGED)
                }
            }
            Action::Lobby(id) => {
                let Some(session @ Session::Steam(owner, _)) = self.social_session(Store::Steam)
                else {
                    self.notice(LOGIN);
                    return;
                };
                let refresh = self.popup == D::Social(View::Lobby(id))
                    && self
                        .social
                        .lobby_window
                        .as_ref()
                        .is_some_and(|(peer, active, _)| *peer == id && active == &session);
                if (!refresh && !self.friend_window(Store::Steam, id))
                    || self.current_friend(Store::Steam, id).is_none()
                {
                    self.notice(CHANGED);
                    return;
                }
                let opened = Instant::now();
                if !self
                    .rt
                    .steam
                    .send(dash_cm::RunCommand::RequestFriendData(vec![owner]))
                {
                    self.notice(NOT_QUEUED);
                    return;
                }
                self.social.reset();
                self.social.lobby_window = Some((id, session, opened));
                self.popup = D::Social(View::Lobby(id));
            }
            Action::Submit(serial) => self.submit_friend(serial, cx),
        }
    }

    pub fn social_key(&mut self, event: &KeyDownEvent, cx: &mut Cx) -> bool {
        if let D::Social(View::Alias(serial)) = self.popup {
            self.alias_key(serial, event, cx);
            return true;
        }
        if !matches!(self.popup, D::Social(View::Add(_))) {
            return false;
        }
        let key = &event.keystroke;
        let ctrl = key.modifiers.control;
        match key.key.as_str() {
            "escape" => return false,
            _ if self.social.busy => return true,
            "enter" if !event.is_held => self.find_friend(cx),
            "v" if ctrl => self.social_action(Action::Paste, cx),
            "insert" if key.modifiers.shift => self.social_action(Action::Paste, cx),
            _ => {
                self.social.error = (!self.social.query.edit(key, 180, cx))
                    .then_some("Слишком длинное имя или ссылка.");
            }
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn epic_friend_card_copies_only_the_account_id_and_opens_verified_steam(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_friend(cx);
            let D::Friend(i) = a.popup else {
                panic!("missing friend preview")
            };
            let id = a.rt.contacts[i].id;
            let generation = a.rt.egs.generation;
            let steam = a.epic_friend_steam(id).unwrap();
            assert!(a.rt.steam.id.is_none());
            assert_eq!(a.contact_status(i).0, "Статус недоступен");
            let _ = a.popup_view(1280., 800., cx);
            let _ = a.popup_view(860., 530., cx);
            let _ = a.popup_view(390., 420., cx);
            a.social_action(Action::CopyEpicId(id, generation), cx);
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("86fc27d30a9648528bd14a0cc9396ffe")
            );
            assert!(a.epic_id_copied(id));
            a.social_action(Action::EpicSteam(id, generation, steam), cx);
            assert!(a.page == crate::P::Showcase && a.popup == D::None);
            assert_eq!(a.profile_id(), Some(steam));
            assert!(a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn epic_friend_card_rejects_stale_links_and_opaque_sdk_ids(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_friend(cx);
            let D::Friend(i) = a.popup else {
                panic!("missing friend preview")
            };
            let id = a.rt.contacts[i].id;
            let generation = a.rt.egs.generation;
            let steam = a.epic_friend_steam(id).unwrap();
            a.social_action(Action::EpicSteam(id, generation, steam + 1), cx);
            a.rt.contacts[i].linked_steam = Some(steam + 1);
            assert_eq!(a.epic_friend_steam(id), None);
            a.rt.contacts[i].linked_steam = Some(steam);
            a.rt.egs.generation = generation.wrapping_add(1);
            a.social_action(Action::EpicSteam(id, generation, steam), cx);
            a.social_action(Action::CopyEpicId(id, generation), cx);
            a.rt.egs.id = "c".repeat(32);
            assert!(a.epic_friend_profile(id).is_none());
            assert_eq!(a.epic_friend_steam(id), None);
            a.rt.egs.id.clear();
            a.rt.epic_live = true;
            let generation = a.rt.egs.generation;
            a.social_action(Action::CopyEpicId(id, generation), cx);
            assert!(!a.epic_id_copied(id) && cx.read_from_clipboard().is_none());
            assert_eq!(a.epic_friend_steam(id), Some(steam));
            a.rt.contacts[i].linked_steam = None;
            a.social_action(Action::EpicSteam(id, generation, steam), cx);
            let _ = a.popup_view(860., 530., cx);
            assert!(a.page == crate::P::Friends && a.popup == D::Friend(i));
            assert!(a.rt.opened.is_empty());
        });
    }

    #[test]
    fn steam_inputs_only_resolve_public_personal_accounts() {
        let id = 76561197960265770;
        for s in [
            "42",
            "76561197960265770",
            "https://steamcommunity.com/profiles/76561197960265770/",
        ] {
            assert_eq!(steam_profile(s), Some(SteamProfile::Id(id)));
        }
        assert_eq!(
            steam_profile("steamcommunity.com/id/Dash-42_"),
            Some(SteamProfile::Vanity("Dash-42_".into()))
        );
        for s in [
            "",
            "0",
            "4294967296",
            "76561197960265728",
            "109775241001000001",
            "https://steamcommunity.com@other.test/id/dash",
            "https://steamcommunity.com.evil/id/test",
            "steamcommunity.com/id/%2e%2e",
            "steamcommunity.com/id/name?x",
            "steamcommunity.com/profiles/42",
            "steamcommunity.com/id/../id/target",
            "steamcommunity.com/id/я",
            "+42",
        ] {
            assert_eq!(steam_profile(s), None, "{s}");
        }
    }

    #[test]
    fn confirmation_never_accepts_another_profile_or_malformed_xml() {
        let xml = b"<profile><steamID64>76561197960265770</steamID64><steamID><![CDATA[Player & Co]]></steamID><customURL>dash</customURL></profile>";
        let profile = steam_identity(&SteamProfile::Id(76561197960265770), xml).unwrap();
        assert_eq!(profile.name(), "Player & Co");
        assert_eq!(
            steam_identity(&SteamProfile::Vanity("DASH".into()), xml)
                .unwrap()
                .id(),
            profile.id()
        );
        assert!(steam_identity(&SteamProfile::Id(profile.id() + 1), xml).is_none());
        assert!(steam_identity(&SteamProfile::Vanity("someone".into()), xml).is_none());
        assert!(steam_identity(&SteamProfile::Id(profile.id()), &xml[..20]).is_none());
    }

    #[test]
    fn bounded_paste_and_modal_reset_preserve_submission_guards() {
        let mut state = State::default();
        state.insert("42");
        state.query.select_all();
        for invalid in ["4\n2", "7\u{202e}5", &"1".repeat(181)] {
            state.insert(invalid);
            assert_eq!(state.query.text, "42");
            assert!(state.error.is_some());
        }
        state.insert("123");
        assert_eq!(state.query.text, "123");
        assert!(state.error.is_none());
        state.submitting = Some(state.serial);
        state.reset();
        assert_eq!(state.submitting, Some(0));
        assert_ne!(state.serial, 0);
        assert!(state.query.text.is_empty());
    }
}
