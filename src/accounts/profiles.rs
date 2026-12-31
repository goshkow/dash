//! Durable IDs identify account credentials. Runtime slots only route UI and worker events.
use super::*;
use crate::runtime::Runtime;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

mod stars;
pub(super) mod wallet;
pub(crate) use stars::Change as FriendMark;

pub(super) fn slot() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Book {
    steam: Vec<u64>,
    epic: Vec<String>,
    preferred: HashMap<String, String>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    steam_status: HashMap<u64, u8>,
    #[serde(
        default,
        deserialize_with = "stars::read",
        skip_serializing_if = "HashSet::is_empty"
    )]
    friend_stars: HashSet<stars::Pair>,
    #[serde(
        default,
        deserialize_with = "stars::read",
        skip_serializing_if = "HashSet::is_empty"
    )]
    muted_chats: HashSet<stars::Pair>,
}

impl Book {
    pub fn status(&self, owner: u64) -> Status {
        let Some(&value) = self.steam_status.get(&owner) else {
            return Status::Online;
        };
        Status::ALL
            .into_iter()
            .find(|state| *state as u8 == value)
            .unwrap_or(Status::Invisible)
    }

    fn update_status(
        &mut self,
        steam: &Steam,
        owner: u64,
        generation: u64,
        status: Status,
    ) -> bool {
        if !dash_cm::is_person(owner)
            || steam.id != Some(owner)
            || steam.generation != generation
            || self.status(owner) == status
        {
            return false;
        }
        self.steam_status.insert(owner, status as u8);
        if let Some(presence) = &steam.presence {
            presence.send_if_modified(|p| p.set_status(owner, status));
        }
        true
    }
}
pub struct Accounts {
    pub steam: Vec<Steam>,
    pub epic: Vec<epic::Epic>,
    pub welcome_focus: Option<Store>,
    pub(super) book: Book,
    stars_version: u64,
    star_keys: stars::Cache,
    pub remember: bool,
    pub pending_install: Option<(crate::install::Request, crate::model::Launch)>,
    secondary_polls: HashMap<u64, Instant>,
    last_secondary_probe: Option<Instant>,
    contact_polls: [Option<(u64, Instant)>; 2],
    pub chosen: Option<(Target, u64)>,
    owners: std::cell::OnceCell<HashMap<Target, Vec<u64>>>,
}
impl Default for Accounts {
    fn default() -> Self {
        Self {
            steam: Vec::new(),
            epic: Vec::new(),
            welcome_focus: None,
            book: Book::default(),
            stars_version: 0,
            star_keys: Default::default(),
            remember: true,
            pending_install: None,
            secondary_polls: HashMap::new(),
            last_secondary_probe: None,
            contact_polls: [None; 2],
            chosen: None,
            owners: Default::default(),
        }
    }
}
pub struct Card {
    pub slot: u64,
    pub store: Store,
    pub name: String,
    pub avatar: Option<PathBuf>,
    pub selected: bool,
    pub unread: usize,
    pub status: String,
    pub balance: Option<String>,
    pub balance_note: Option<String>,
}
pub(crate) fn currency_code(code: i32) -> Option<&'static str> {
    let currencies = [
        "", "USD", "GBP", "EUR", "CHF", "RUB", "PLN", "BRL", "JPY", "NOK", "IDR", "MYR", "PHP",
        "SGD", "THB", "VND", "KRW", "TRY", "UAH", "MXN", "CAD", "AUD", "NZD", "CNY", "INR", "CLP",
        "PEN", "COP", "ZAR", "HKD", "TWD", "SAR", "AED", "SEK", "ARS", "ILS", "BYN", "KZT", "KWD",
        "QAR", "CRC", "UYU",
    ];
    let unit = currencies.get(usize::try_from(code).ok()?)?;
    (!unit.is_empty()).then_some(*unit)
}

pub(super) fn steam_balance(row: &dash_cm::Wallet) -> Option<String> {
    if row.has_wallet == Some(false) {
        return None;
    }
    let amount = row.balance64.or_else(|| row.balance.map(i64::from))?;
    let code = row.currency?;
    let unit = currency_code(code)?;
    if amount < 0 {
        return None;
    }
    Some(format!("{},{:02} {}", amount / 100, amount % 100, unit))
}
pub(super) fn key(id: &str) -> Vec<u16> {
    format!("DASH.Account.v2.{id}\0").encode_utf16().collect()
}
pub(crate) fn epic_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())
}
fn book_path() -> PathBuf {
    library::data_path().join("accounts-v2.json")
}
impl Accounts {
    pub fn steam_status(&self, owner: u64) -> Status {
        self.book.status(owner)
    }
    pub(crate) fn invalidate_owners(&mut self) {
        self.owners.take();
    }
}
impl Book {
    // Keep the staging file on the same volume even for redirected AppData.
    // A failed replace must leave the previous account book intact.
    fn persist_book(&self, path: &std::path::Path) -> std::io::Result<()> {
        use std::io::Write;
        let root = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(root)?;
        let data = serde_json::to_vec(self)?;
        let mut stage = tempfile::NamedTempFile::new_in(root)?;
        stage.write_all(&data)?;
        stage.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub(super) fn save(&self) -> bool {
        if cfg!(any(test, feature = "previews")) {
            return true;
        }
        if self.persist_book(&book_path()).is_ok() {
            return true;
        }
        native::log("Не удалось сохранить список аккаунтов DASH");
        false
    }
    // A rotating credential for an already indexed account stays usable even
    // if persisting a change of active account fails. Do not leave a new,
    // unindexed credential behind if the first write of the book fails.
    pub(super) fn remember_steam(&mut self, id: u64, selected: bool) -> bool {
        let known = self.steam.contains(&id);
        if known && (!selected || self.steam.first() == Some(&id)) {
            return true;
        }
        let previous = self.steam.clone();
        self.steam.retain(|v| *v != id);
        self.steam
            .insert(if selected { 0 } else { self.steam.len() }, id);
        if !self.save() {
            self.steam = previous;
            return known;
        }
        true
    }
    pub(super) fn remember_epic(&mut self, id: &str, selected: bool) -> bool {
        let known = self.epic.iter().any(|v| v == id);
        if known && (!selected || self.epic.first().is_some_and(|v| v == id)) {
            return true;
        }
        let previous = self.epic.clone();
        self.epic.retain(|v| v != id);
        self.epic
            .insert(if selected { 0 } else { self.epic.len() }, id.into());
        if !self.save() {
            self.epic = previous;
            return known;
        }
        true
    }
}
impl Accounts {
    pub(super) fn forget(&mut self, id: &str) -> bool {
        super::catalog::forget(id);
        self.forget_stars(id);
        self.invalidate_owners();
        self.book.steam.retain(|v| v.to_string() != id);
        self.book
            .steam_status
            .retain(|steamid, _| steamid.to_string() != id);
        self.book.epic.retain(|v| v != id);
        self.book.preferred.retain(|_, v| v != id);
        self.chosen = None;
        let removed = delete_login(key(id).as_ptr());
        self.book.save() && removed
    }
}
fn game_count(n: usize) -> String {
    let unit = match (n % 100, n % 10) {
        (11..=14, _) => "игр",
        (_, 1) => "игра",
        (_, 2..=4) => "игры",
        _ => "игр",
    };
    format!("{n} {unit}")
}
impl Runtime {
    pub fn all_steam(&self) -> impl Iterator<Item = &Steam> {
        std::iter::once(&self.steam).chain(&self.accounts.steam)
    }
    pub fn all_epic(&self) -> impl Iterator<Item = &epic::Epic> {
        std::iter::once(&self.egs).chain(&self.accounts.epic)
    }
    fn steam_unread(&self, steam: &Steam) -> usize {
        let Some(owner) = steam.id else { return 0 };
        if steam.generation == self.steam.generation && self.steam.id == Some(owner) {
            self.messenger.store_unread(Store::Steam)
        } else {
            steam.inbox.total((owner, steam.generation))
        }
    }

    fn epic_unread(&self, slot: u64) -> usize {
        if slot == self.egs.generation && !self.egs.id.is_empty() {
            self.messenger.store_unread(Store::Epic)
        } else {
            0
        }
    }

    pub(crate) fn account_unread(&self, slot: u64) -> usize {
        self.all_steam()
            .find(|s| s.generation == slot && s.id.is_some())
            .map_or_else(|| self.epic_unread(slot), |s| self.steam_unread(s))
    }

    pub fn account_cards(&self) -> Vec<Card> {
        let mut cards = Vec::new();
        for s in self.all_steam().filter(|s| s.id.is_some()) {
            let id = s.id.unwrap();
            cards.push(Card {
                slot: s.generation,
                store: Store::Steam,
                name: if s.name.is_empty() {
                    format!("Steam · {:04}", id % 10000)
                } else {
                    s.name.clone()
                },
                avatar: s.avatar.clone(),
                selected: s.generation == self.steam.generation,
                unread: self.steam_unread(s),
                status: if s.busy {
                    "Подключение".into()
                } else if s.session.is_none() {
                    "Нужен вход".into()
                } else {
                    game_count(s.games.as_ref().map_or(0, |g| g.len()))
                },
                balance: s.balance.clone(),
                balance_note: None,
            });
        }
        for e in self.all_epic().filter(|e| !e.id.is_empty()) {
            let (balance, balance_note) = wallet::display(e);
            cards.push(Card {
                slot: e.generation,
                store: Store::Epic,
                name: e
                    .library
                    .as_ref()
                    .map_or_else(|| "Epic Games".into(), |l| l.name.clone()),
                avatar: None,
                selected: e.generation == self.egs.generation,
                unread: self.epic_unread(e.generation),
                status: if e.busy {
                    "Подключение".into()
                } else if e.session.is_none() {
                    "Нужен вход".into()
                } else {
                    game_count(e.library.as_ref().map_or(0, |g| g.games.len()))
                },
                balance,
                balance_note,
            });
        }
        cards
    }
    pub fn owners(&self, target: &Target) -> Vec<u64> {
        self.accounts
            .owners
            .get_or_init(|| {
                let mut owners = HashMap::<Target, Vec<u64>>::new();
                let mut add = |target, slot| {
                    let slots = owners.entry(target).or_default();
                    if slots.last() != Some(&slot) {
                        slots.push(slot);
                    }
                };
                for s in self.all_steam().filter(|s| s.id.is_some()) {
                    if let Some(games) = &s.games {
                        for g in games.iter().filter(|g| library::is_steam_game_id(g.appid)) {
                            add(Target::Steam(g.appid), s.generation);
                        }
                    }
                }
                for e in self.all_epic().filter(|e| !e.id.is_empty()) {
                    if let Some(lib) = e.library.as_ref().filter(|lib| lib.id == e.id) {
                        for g in lib.games.iter().filter(|g| !g.app.is_empty()) {
                            add(Target::Epic(g.app.clone()), e.generation);
                        }
                    }
                }
                owners
            })
            .get(target)
            .cloned()
            .unwrap_or_default()
    }
    pub fn identity(&self, slot: u64) -> Option<String> {
        self.all_steam()
            .find(|s| s.generation == slot)
            .and_then(|s| s.id)
            .map(|id| id.to_string())
            .or_else(|| {
                self.all_epic()
                    .find(|e| e.generation == slot && !e.id.is_empty())
                    .map(|e| e.id.clone())
            })
    }
    pub fn preferred_owner(&self, target: &Target) -> Option<u64> {
        let owned = self.owners(target);
        if let Some((t, slot)) = &self.accounts.chosen {
            if target == t {
                // A catalog can change while the installation dialog is open.
                // A lost choice requires another explicit selection.
                return owned.contains(slot).then_some(*slot);
            }
        }
        self.settled_owner(target, owned)
    }

    /// Background tasks must never borrow a choice made for a single launch.
    pub(crate) fn update_owner(&self, target: &Target) -> Option<u64> {
        self.settled_owner(target, self.owners(target))
    }

    /// Read-only matching of a local Epic manifest needs a valid licence,
    /// not a decision about which account will later play the game.
    pub(crate) fn epic_probe_owners(&self, target: &Target) -> Vec<u64> {
        if !matches!(target, Target::Epic(_)) {
            return Vec::new();
        }
        let owned = self.owners(target);
        if self.accounts.book.preferred.contains_key(&crate::install::key(target)) {
            return self.settled_owner(target, owned).into_iter().collect();
        }
        owned
    }

    fn settled_owner(&self, target: &Target, owned: Vec<u64>) -> Option<u64> {
        if let Some(id) = self
            .accounts
            .book
            .preferred
            .get(&crate::install::key(target))
        {
            return owned
                .into_iter()
                .find(|s| self.identity(*s).as_ref() == Some(id));
        }
        if owned.len() == 1 && !self.unsettled_licenses(target.store(), Some(owned[0])) {
            Some(owned[0])
        } else {
            None
        }
    }

    /// A partial list cannot establish that the first account to reply is
    /// the only owner. Explicit choices above are still usable.
    pub(crate) fn unsettled_licenses(&self, store: Store, confirmed: Option<u64>) -> bool {
        match store {
            Store::Steam => self
                .all_steam()
                .any(|a| a.licenses_changing || (a.busy || a.id.is_some()) && a.games.is_none()),
            Store::Epic => self.all_epic().any(|a| {
                // A provisional Epic catalog confirms the assets in it, but
                // absence from that first batch is not evidence of non-ownership.
                a.pending_catalog && confirmed != Some(a.generation)
                    || (a.busy || !a.id.is_empty())
                        && a.library.as_ref().is_none_or(|lib| lib.id != a.id)
            }),
            Store::Local => false,
        }
    }
    pub fn select_owner(&mut self, target: &Target, slot: u64) -> bool {
        if !self.owners(target).contains(&slot) {
            return false;
        }
        let Some(id) = self.identity(slot) else {
            return false;
        };
        let key = crate::install::key(target);
        let next = self.accounts.remember.then_some(id);
        let book = &mut self.accounts.book;
        if book.preferred.get(&key) != next.as_ref() {
            let previous = match next {
                Some(id) => book.preferred.insert(key.clone(), id),
                None => book.preferred.remove(&key),
            };
            if !book.save() {
                if let Some(id) = previous {
                    book.preferred.insert(key, id);
                } else {
                    book.preferred.remove(&key);
                }
                self.accounts.chosen = None;
                return false;
            }
        }
        self.accounts.chosen = Some((target.clone(), slot));
        true
    }
    /// Match the identity used by scan_profiles, even before a catalog arrives.
    /// An unconfirmed login contributes no ID. Without any linked account, DASH
    /// uses the local profile at key zero.
    pub(crate) fn selected_profile_key(&self) -> u64 {
        self.all_steam()
            .find_map(|s| s.id)
            .or_else(|| {
                self.all_epic()
                    .find(|e| !e.id.is_empty())
                    .map(|e| library::epic_profile_key(&e.id))
            })
            .unwrap_or_default()
    }
    pub fn snapshots(&self) -> (Vec<SteamLibrary>, Vec<Arc<epic::Library>>) {
        (
            self.all_steam().filter_map(Steam::snapshot).collect(),
            self.all_epic()
                .filter(|s| !s.id.is_empty())
                .map(|s| {
                    s.library
                        .as_ref()
                        .filter(|lib| lib.id == s.id)
                        .cloned()
                        .unwrap_or_else(|| {
                            Arc::new(epic::Library {
                                id: s.id.clone(),
                                name: "Epic Games".into(),
                                ..Default::default()
                            })
                        })
                })
                .collect(),
        )
    }
    /// Manual refresh never scans disks, switches owners or fetches licences.
    /// Steam sends roster changes over CM; ask only for fresh friend personas.
    pub(crate) fn refresh_contact_status(&mut self, selected: Option<Store>, now: Instant) -> bool {
        let due = |slot: &mut Option<(u64, Instant)>, generation| {
            if slot.is_some_and(|(previous, time)| {
                previous == generation
                    && now.saturating_duration_since(time) < Duration::from_secs(5)
            }) {
                return false;
            }
            *slot = Some((generation, now));
            true
        };
        if selected.is_none_or(|s| s == Store::Epic)
            && self.egs.session.is_some()
            && due(&mut self.accounts.contact_polls[1], self.egs.generation)
        {
            self.egs.refresh_friends();
        }
        if selected.is_some_and(|s| s != Store::Steam)
            || !self.steam.connected()
            || !due(&mut self.accounts.contact_polls[0], self.steam.generation)
        {
            return false;
        }
        let friends: Vec<_> = self.steam.members.iter().copied().collect();
        for ids in friends.chunks(100) {
            if !self.steam.send(RunCommand::RequestFriendData(ids.to_vec())) {
                break;
            }
        }
        true
    }

    pub fn refresh_linked(&mut self, manual: bool) {
        self.egs.refresh();
        self.steam.send(RunCommand::GetLibrary);
        if !manual {
            return;
        }
        self.egs.refresh_friends();
        let now = Instant::now();
        self.accounts.secondary_polls.clear();
        self.accounts.last_secondary_probe = Some(now);
        for e in &self.accounts.epic {
            e.refresh();
            self.accounts.secondary_polls.insert(e.generation, now);
        }
        for s in &self.accounts.steam {
            s.send(RunCommand::GetLibrary);
            self.accounts.secondary_polls.insert(s.generation, now);
        }
    }

    // The local watcher also wakes on transfer events. Space out remote
    // requests even for a burst of wakes, and visit the oldest eligible slot.
    pub(crate) fn poll_linked(&mut self, watching: bool) {
        self.poll_linked_at(watching, Instant::now());
    }

    fn poll_linked_at(&mut self, watching: bool, now: Instant) {
        let checkout = self.checkout.is_some_and(|started| {
            now.saturating_duration_since(started) < Duration::from_secs(180)
        });
        let (spacing, cooldown) = if checkout {
            (3, 20)
        } else if watching {
            (5, 60)
        } else {
            (15, 300)
        };
        let accounts = &mut self.accounts;
        if accounts
            .last_secondary_probe
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(spacing))
        {
            return;
        }
        let steam = &accounts.steam;
        let epic = &accounts.epic;
        let polls = &mut accounts.secondary_polls;
        polls.retain(|slot, _| {
            steam.iter().any(|a| a.generation == *slot)
                || epic.iter().any(|a| a.generation == *slot)
        });
        let candidates = steam
            .iter()
            .filter(|s| !s.busy && s.connected() && s.session.is_some())
            .map(|s| (s.generation, s.pics_received))
            .chain(
                epic.iter()
                    .filter(|e| !e.busy && !e.id.is_empty() && e.session.is_some())
                    .map(|e| (e.generation, e.latest_catalog)),
            );
        let next = candidates
            .filter_map(|(slot, received)| {
                let last = polls.entry(slot).or_insert(received.unwrap_or(now));
                if let Some(at) = received {
                    *last = (*last).max(at);
                }
                (now.saturating_duration_since(*last) >= Duration::from_secs(cooldown))
                    .then_some((*last, slot))
            })
            .min();
        let Some((_, slot)) = next else {
            return;
        };
        if let Some(s) = steam.iter().find(|a| a.generation == slot) {
            s.send(RunCommand::GetLibrary);
        } else if let Some(e) = epic.iter().find(|a| a.generation == slot) {
            e.refresh();
        }
        polls.insert(slot, now);
        accounts.last_secondary_probe = Some(now);
    }
}
pub fn merged_steam(mut accounts: Vec<SteamLibrary>) -> Option<SteamLibrary> {
    if accounts.is_empty() {
        return None;
    }
    let mut active = accounts.remove(0);
    if accounts.is_empty() {
        return Some(active);
    }
    let mut ids: HashSet<_> = active.games.iter().map(|g| g.appid).collect();
    let games = Arc::make_mut(&mut active.games);
    for source in accounts {
        for game in source.games.iter().filter(|g| ids.insert(g.appid)) {
            // A second license contributes access, never another player's personal statistics.
            let mut extra = game.clone();
            extra.playtime_forever = 0;
            extra.rtime_last_played = 0;
            games.push(extra);
        }
    }
    Some(active)
}
pub fn merged_epic(mut accounts: Vec<Arc<epic::Library>>) -> Option<Arc<epic::Library>> {
    if accounts.is_empty() {
        return None;
    }
    let mut active = accounts.remove(0);
    if accounts.is_empty() {
        return Some(active);
    }
    let games = &mut Arc::make_mut(&mut active).games;
    let mut positions: HashMap<_, _> = games
        .iter()
        .enumerate()
        .map(|(i, game)| (game.app.clone(), i))
        .collect();
    let mut conflicts = HashSet::new();
    for source in accounts {
        for game in &source.games {
            let Some(&i) = positions.get(&game.app) else {
                positions.insert(game.app.clone(), games.len());
                games.push(game.clone());
                continue;
            };
            // A display cache omits builds. Keep the first account's labels,
            // but recover a disk copy only when all known builds agree.
            if game.version.is_empty() || conflicts.contains(&i) {
                continue;
            }
            let version = &mut games[i].version;
            if version.is_empty() {
                version.clone_from(&game.version);
            } else if *version != game.version {
                version.clear();
                conflicts.insert(i);
            }
        }
    }
    Some(active)
}
impl Launcher {
    pub fn set_steam_status(&mut self, owner: u64, generation: u64, status: Status) {
        if self.demo
            || self.page != P::Settings
            || self.studio.settings_tab != 0
            || self.popup != D::None
        {
            return;
        }
        if self
            .rt
            .accounts
            .book
            .update_status(&self.rt.steam, owner, generation, status)
            && !self.rt.accounts.book.save()
        {
            self.notice("Статус изменён только до перезапуска DASH.");
        }
    }

    pub fn restore_accounts(&mut self, cx: &mut Cx) {
        if self.demo {
            return;
        }
        self.rt.accounts.book = std::fs::read(book_path())
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        let mut seen = HashSet::new();
        for id in self
            .rt
            .accounts
            .book
            .steam
            .clone()
            .into_iter()
            .take(32)
            .rev()
        {
            if !dash_cm::is_person(id) || !seen.insert(id.to_string()) {
                continue;
            }
            if let Some(saved) = load_login(key(&id.to_string()).as_ptr()) {
                self.start_steam(Some(saved), Some(id), cx);
            } else {
                // A missing Windows credential must not silently promote the
                // next account or turn its licenses into the default choice.
                self.prepare_steam_slot();
                self.rt.steam.id = Some(id);
                self.rt.steam.error = Some("Войдите в Steam ещё раз");
            }
        }
        for id in self
            .rt
            .accounts
            .book
            .epic
            .clone()
            .into_iter()
            .take(32)
            .rev()
        {
            if !epic_id(&id) || !seen.insert(id.clone()) {
                continue;
            }
            if let Some(login) = load_login(key(&id).as_ptr()) {
                self.restore_epic_login(login, id, cx);
            } else {
                self.prepare_epic_slot();
                self.rt.egs.id = id;
                self.rt.egs.error = Some("Войдите в Epic Games ещё раз");
            }
        }
        if self.rt.accounts.book.steam.is_empty() {
            self.steam_login(true, cx);
        }
        if self.rt.accounts.book.epic.is_empty() {
            self.restore_epic(cx);
        }
    }
    pub(super) fn account_change_blocked(&mut self) -> bool {
        self.rt.cancel_license_checks();
        if self.rt.playing.is_empty() && self.rt.starting.is_empty() {
            return false;
        }
        self.notice("Сменить аккаунт можно после выхода из игры.");
        true
    }
    pub fn activate_account(&mut self, slot: u64, cx: &mut Cx) {
        if self.account_change_blocked() {
            return;
        }
        let steam = self
            .rt
            .all_steam()
            .find(|s| s.generation == slot && !s.busy && s.session.is_none())
            .and_then(|s| s.id);
        if let Some(id) = steam {
            self.goto(P::Settings);
            self.studio.settings_tab = 0;
            if !self.demo {
                self.start_steam(None, Some(id), cx);
            }
            return;
        }
        let epic = self
            .rt
            .all_epic()
            .find(|e| e.generation == slot && !e.busy && e.session.is_none() && !e.id.is_empty())
            .map(|e| e.id.clone());
        if let Some(id) = epic {
            self.begin_epic_for(id, cx);
            return;
        }
        if let Some(i) = self
            .rt
            .accounts
            .steam
            .iter()
            .position(|s| s.generation == slot)
        {
            self.rt.switch_steam_slot(i);
            self.rt.accounts.steam.retain(|s| s.id.is_some());
            if let Some(id) = self.rt.steam.id {
                self.rt.accounts.book.remember_steam(id, true);
            }
            self.rt.live = false;
            let friends = self.rt.steam.members.iter().copied().collect::<Vec<_>>();
            for ids in friends.chunks(100) {
                self.rt
                    .steam
                    .send(RunCommand::RequestFriendData(ids.to_vec()));
            }
            self.replace_contacts(Store::Steam, vec![]);
            self.rt.steam.refresh_avatars(cx);
        } else if let Some(i) = self
            .rt
            .accounts
            .epic
            .iter()
            .position(|e| e.generation == slot)
        {
            self.reset_epic_contacts();
            std::mem::swap(&mut self.rt.egs, &mut self.rt.accounts.epic[i]);
            self.rt.accounts.epic.retain(|e| !e.id.is_empty());
            self.rt.accounts.book.remember_epic(&self.rt.egs.id, true);
            self.replace_contacts(Store::Epic, self.rt.egs.contacts.clone());
        }
        self.rt.accounts.chosen = None;
        self.rt.accounts.stars_version = self.rt.accounts.stars_version.wrapping_add(1);
        self.popup = D::None;
        self.rt.revision += 1;
        self.sync_account(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        epic, game_count, merged_epic, merged_steam, slot, steam_balance, Arc, ProtocolGame,
        Runtime, Steam, Target,
    };
    use super::{watch, Book, Presence, Status};

    #[test]
    fn status_is_saved_per_owner_and_recovered_before_reconnect() {
        let owner = 0x0110_0001_ffff_fffe;
        let mut book: Book = serde_json::from_str(r#"{"steam":[42]}"#).unwrap();
        assert_eq!(book.status(owner), Status::Online);
        let mut steam = library(owner, 730);
        let old_slot = steam.generation;
        assert!(book.update_status(&steam, owner, old_slot, Status::Invisible));
        steam.reset();
        steam.id = Some(owner);
        let stored = serde_json::to_vec(&book).unwrap();
        let mut restored: Book = serde_json::from_slice(&stored).unwrap();
        assert_eq!(restored.status(owner), Status::Invisible);
        assert_eq!(restored.status(owner - 1), Status::Online);
        assert!(!restored.update_status(&steam, owner, old_slot, Status::Online));
        assert!(!restored.update_status(&steam, owner - 1, steam.generation, Status::Busy));
        assert_eq!(restored.status(owner), Status::Invisible);
        restored.steam_status.insert(owner, 250);
        assert_eq!(restored.status(owner), Status::Invisible);
    }

    #[test]
    fn visibility_and_running_game_updates_use_one_session_watch() {
        let owner = 0x0110_0001_ffff_fffe;
        let mut book = Book::default();
        let mut steam = library(owner, 730);
        let (sender, mut receiver) = watch::channel(Presence::new(owner, book.status(owner)));
        steam.presence = Some(sender);
        steam.playing(730, true);
        assert!(receiver.has_changed().unwrap());
        receiver.borrow_and_update();
        assert!(book.update_status(&steam, owner, steam.generation, Status::Invisible));
        assert!(receiver.has_changed().unwrap());
        receiver.borrow_and_update();
        steam.playing(730, true);
        assert!(!receiver.has_changed().unwrap());
        assert!(!book.update_status(&steam, owner, steam.generation, Status::Invisible));
        assert!(book.update_status(&steam, owner, steam.generation, Status::Away));
        receiver.borrow_and_update();
        steam.playing(730, true);
        assert!(receiver.has_changed().unwrap());
    }
    fn library(id: u64, unique: u32) -> Steam {
        let make = |appid| ProtocolGame {
            appid,
            public_build_id: None,
            name: format!("Game {appid}"),
            playtime_forever: 0,
            rtime_last_played: 0,
            img_icon_url: None,
            app_type: Some("game".into()),
            installdir: None,
            launch: vec![],
        };
        Steam {
            generation: slot(),
            id: Some(id),
            games: Some(Arc::new(vec![make(730), make(unique)])),
            name: format!("Player {id}"),
            ..Default::default()
        }
    }
    fn epic_profile(n: u64) -> epic::Epic {
        let mut profile = epic::Epic::default();
        profile.generation = slot();
        profile.id = format!("{n:032x}");
        let game = |app: String| epic::GameLicense {
            title: app.clone(),
            app,
            ..Default::default()
        };
        profile.library = Some(Arc::new(epic::Library {
            id: profile.id.clone(),
            name: format!("Epic {n}"),
            games: vec![game("shared".into()), game(format!("game{n}"))],
            ..Default::default()
        }));
        profile
    }

    #[gpui::test]
    fn installed_copies_choose_store_then_owner_and_keep_both_identities(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{model::Launch, Cmd, Launcher, D};
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let steam = Target::Steam(730);
            let epic = Target::Epic("shared".into());
            a.rt.steam = library(1, 1);
            a.rt.accounts.steam.push(library(2, 2));
            a.rt.egs = epic_profile(1);
            a.rt.accounts.epic.push(epic_profile(2));
            let g = &mut a.games[i];
            g.sources.clear();
            for target in [epic.clone(), steam.clone()] {
                let source = Launch {
                    dir: std::path::PathBuf::from(r"D:\Fixtures").join(target.store().label()),
                    target,
                    bytes: 42,
                };
                // Prevent a real launch after selection, even in a broken fixture.
                a.rt.repair
                    .insert((source.target.clone(), source.dir.clone()));
                crate::library::attach(g, source);
            }
            assert!(a.needs_choice(i));
            a.execute(i, cx);
            assert!(a.popup == D::Choose(i, true));
            a.command(Cmd::SelectSource(i, 1, true), cx);
            assert!(a.popup == D::Owners(i));
            assert_eq!(a.games[i].sources[0].target, epic);
            assert!(!a.needs_choice(i));
            a.command(Cmd::SelectSource(i, 1, true), cx); // Previous sheet's click.
            assert_eq!(a.games[i].sources[0].target, epic);
            let second = a.rt.accounts.epic[0].generation;
            a.command(Cmd::UseOwner(i, second), cx);
            a.rt.accounts.chosen = None;
            assert_eq!(a.rt.preferred_owner(&epic), Some(second));
            assert_eq!(a.rt.preferred_owner(&steam), None);
            assert_eq!(a.rt.egs.id, format!("{:032x}", 1));
            a.games[i].sources.swap(0, 1);
            assert!(a.needs_choice(i));
            a.rt.prefs.restore_source(&mut a.games[i]);
            assert_eq!(a.games[i].sources[0].target, epic);
            assert!(!a.needs_choice(i));
            a.command(Cmd::Primary(i, 1), cx);
            a.execute(i, cx);
            assert!(a.popup == D::Owners(i));
            a.command(Cmd::RememberOwner, cx);
            a.command(Cmd::UseOwner(i, a.rt.steam.generation), cx);
            a.rt.accounts.chosen = None;
            assert_eq!(a.rt.preferred_owner(&steam), None);
            assert!(a.rt.accounts.remember);
            assert_eq!(a.rt.preferred_owner(&epic), Some(second));
            a.games[i].sources.remove(0);
            assert!(a.needs_choice(i)); // Saved Steam copy has not arrived yet.
            assert!(a.rt.starting.is_empty() && a.rt.transfers.is_empty());
        });
    }

    #[test]
    fn sole_licenses_route_per_target_and_changing_or_foreign_catalogs_cannot_decide() {
        let mut r = Runtime::default();
        r.steam = library(1, 1);
        r.accounts.steam.push(library(2, 2));
        r.egs = epic_profile(1);
        r.accounts.epic.push(epic_profile(2));
        let steam = Target::Steam(2);
        let epic = Target::Epic("game2".into());
        assert_eq!(
            r.preferred_owner(&Target::Steam(1)),
            Some(r.steam.generation)
        );
        assert_eq!(
            r.preferred_owner(&steam),
            Some(r.accounts.steam[0].generation)
        );
        assert_eq!(
            r.preferred_owner(&epic),
            Some(r.accounts.epic[0].generation)
        );
        r.steam.licenses_changing = true;
        assert_eq!(r.preferred_owner(&steam), None);
        assert_eq!(
            r.preferred_owner(&epic),
            Some(r.accounts.epic[0].generation)
        );
        r.egs.pending_catalog = true;
        assert_eq!(r.preferred_owner(&epic), None);
        assert_eq!(
            r.preferred_owner(&Target::Epic("game1".into())),
            Some(r.egs.generation)
        );
        r.egs.pending_catalog = false;
        r.accounts.epic[0].id = format!("{:032x}", 3);
        r.accounts.invalidate_owners();
        assert!(r.owners(&epic).is_empty());
        assert_eq!(r.preferred_owner(&Target::Epic("shared".into())), None);
    }
    #[test]
    fn epic_alias_probe_cannot_set_or_override_a_launch_choice() {
        let mut r = Runtime::default();
        r.egs = epic_profile(1);
        r.accounts.epic.push(epic_profile(2));
        let shared = Target::Epic("shared".into());
        let first = r.egs.generation;
        let second = r.accounts.epic[0].generation;
        assert_eq!(r.epic_probe_owners(&shared), vec![first, second]);
        assert_eq!(r.preferred_owner(&shared), None);
        r.accounts.remember = true;
        assert!(r.select_owner(&shared, second));
        r.accounts.chosen = Some((shared.clone(), first));
        assert_eq!(r.epic_probe_owners(&shared), vec![second]);
        r.accounts.epic.clear();
        r.accounts.invalidate_owners();
        assert!(r.epic_probe_owners(&shared).is_empty());
    }

    #[test]
    fn update_owner_waits_for_same_store_and_ignores_one_time_choice() {
        let mut r = Runtime::default();
        r.steam = library(1, 1);
        r.egs = epic_profile(1);
        let shared = Target::Steam(730);
        let epic = Target::Epic("shared".into());
        let first = r.steam.generation;
        assert_eq!(r.update_owner(&shared), Some(first));
        r.accounts.steam.push(Steam {
            busy: true,
            ..Default::default()
        });
        assert_eq!(r.update_owner(&shared), None);
        assert_eq!(r.update_owner(&epic), Some(r.egs.generation));
        r.accounts.steam[0] = library(2, 2);
        r.accounts.invalidate_owners();
        r.accounts.chosen = Some((shared.clone(), first));
        assert_eq!(r.preferred_owner(&shared), Some(first));
        assert_eq!(r.update_owner(&shared), None);
        let second = r.accounts.steam[0].generation;
        r.accounts.remember = true;
        assert!(r.select_owner(&shared, second));
        r.accounts.chosen = Some((shared.clone(), first));
        assert_eq!(r.update_owner(&shared), Some(second));
        r.accounts.steam.clear();
        r.accounts.invalidate_owners();
        assert_eq!(r.update_owner(&shared), None);
    }
    #[test]
    fn secondary_polls_rotate_through_ten_live_slots_and_ignore_idle_wakes() {
        use super::{mpsc, Duration, Instant, RunCommand};
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut r = Runtime::default();
        let mut requests = Vec::new();
        for id in 1..=10 {
            let mut profile = library(id, id as u32);
            let (tx, rx) = mpsc::unbounded_channel();
            profile.commands = Some(tx);
            profile.session = Some(Arc::default());
            profile.pics_received = Some(start);
            requests.push(rx);
            r.accounts.steam.push(profile);
        }
        r.accounts.steam.push(library(11, 11));
        r.poll_linked_at(false, at(59));
        r.poll_linked_at(true, at(59));
        assert!(requests.iter().all(|rx| rx.is_empty()));
        for n in 0..10 {
            let tick = at(60 + n * 5);
            r.poll_linked_at(true, tick);
            r.poll_linked_at(true, tick);
            assert!(matches!(
                requests[n as usize].try_recv(),
                Ok(RunCommand::GetLibrary)
            ));
            assert!(requests.iter().all(|rx| rx.is_empty()));
        }
        r.poll_linked_at(false, at(359));
        assert!(requests.iter().all(|rx| rx.is_empty()));
        r.poll_linked_at(false, at(360));
        assert!(requests[0].try_recv().is_ok());
        r.checkout = Some(at(361));
        r.poll_linked_at(true, at(362));
        assert!(requests.iter().all(|rx| rx.is_empty()));
        r.poll_linked_at(true, at(363));
        assert!(requests[1].try_recv().is_ok());
        r.refresh_linked(true);
        assert!(requests.iter_mut().all(|rx| rx.try_recv().is_ok()));
    }

    #[test]
    fn friend_refresh_respects_service_session_and_does_not_reload_the_library() {
        use super::{mpsc, Duration, Instant, RunCommand, Store};
        let mut r = Runtime::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        r.steam.id = Some(76561198000000007);
        r.steam.commands = Some(tx);
        r.steam.members.extend(1..=245);
        let now = Instant::now();
        assert!(!r.refresh_contact_status(Some(Store::Epic), now));
        assert!(rx.is_empty());
        assert!(r.refresh_contact_status(None, now));
        assert!(!r.refresh_contact_status(Some(Store::Steam), now + Duration::from_secs(1)));
        let mut peers = Vec::new();
        for _ in 0..3 {
            let Ok(RunCommand::RequestFriendData(batch)) = rx.try_recv() else {
                panic!("expected friend data only")
            };
            assert!(batch.len() <= 100);
            peers.extend(batch);
        }
        peers.sort_unstable();
        assert_eq!(peers, (1..=245).collect::<Vec<_>>());
        assert!(rx.is_empty());
        r.steam.generation += 1;
        r.steam.members.clear();
        r.steam.members.insert(700);
        assert!(r.refresh_contact_status(Some(Store::Steam), now));
        assert!(matches!(rx.try_recv(),Ok(RunCommand::RequestFriendData(ids)) if ids == [700]));
        assert!(rx.is_empty());
    }

    #[test]
    fn secondary_checkout_respects_the_last_catalog_and_manual_refresh() {
        use super::{mpsc, Duration, Instant};
        let mut r = Runtime::default();
        let mut s = library(2, 2);
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.commands = Some(tx);
        s.session = Some(Arc::default());
        r.accounts.steam.push(s);
        r.refresh_linked(true);
        assert!(rx.try_recv().is_ok());
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        r.checkout = Some(start);
        r.poll_linked_at(true, at(19));
        assert!(rx.is_empty());
        r.poll_linked_at(true, at(20));
        assert!(rx.try_recv().is_ok());
        r.accounts.steam[0].pics_received = Some(at(25));
        r.poll_linked_at(true, at(44));
        assert!(rx.is_empty());
        r.poll_linked_at(true, at(45));
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn merged_epic_fills_a_cached_build_without_changing_owners_or_labels() {
        let mut r = Runtime::default();
        let mut first = epic_profile(1);
        let mut second = epic_profile(2);
        let app = "studio:base:Orbit";
        for p in [&mut first, &mut second] {
            let lib = Arc::make_mut(p.library.as_mut().unwrap());
            lib.games[0].app = app.into();
            lib.games[0].title = lib.name.clone();
        }
        Arc::make_mut(second.library.as_mut().unwrap()).games[0].version = "1.2.11".into();
        let (a, b) = (first.generation, second.generation);
        r.egs = first;
        r.accounts.epic.push(second);
        let target = Target::Epic(app.into());
        r.accounts.chosen = Some((target.clone(), b));
        let merged = merged_epic(r.snapshots().1).unwrap();
        assert_eq!(merged.id, r.egs.id);
        assert_eq!(merged.games[0].title, "Epic 1");
        assert_eq!(merged.games[0].version, "1.2.11");
        assert!(r.egs.library.as_ref().unwrap().games[0].version.is_empty());
        assert_eq!(r.owners(&target), vec![a, b]);
        assert_eq!(r.preferred_owner(&target), Some(b));
        assert!(r.owners(&Target::Epic("Orbit".into())).is_empty());
    }

    #[test]
    fn merged_epic_never_resolves_conflicting_builds_by_order_or_artifact() {
        let snapshot = |app: &str, version: &str| {
            Arc::new(epic::Library {
                games: vec![epic::GameLicense {
                    app: app.into(),
                    version: version.into(),
                    ..Default::default()
                }],
                ..Default::default()
            })
        };
        for (builds, expected) in [
            (["", "v1", "", "v1"], "v1"),
            (["v1", "", "v1", ""], "v1"),
            (["v1", "v2", "", "v1"], ""),
            (["", "v2", "v1", "v2"], ""),
            (["", "", "", ""], ""),
        ] {
            let mut rows = builds.map(|v| snapshot("studio:base:Orbit", v)).to_vec();
            rows.push(snapshot("other:base:Orbit", "v3"));
            let merged = merged_epic(rows).unwrap();
            assert_eq!(merged.games.len(), 2);
            assert_eq!(merged.games[0].version, expected);
            assert_eq!(merged.games[1].version, "v3");
        }
    }

    #[test]
    fn account_unread_follows_the_slot_for_a_friend_shared_by_two_owners() {
        use super::Store;

        let mut r = Runtime::default();
        r.steam = library(1, 1);
        r.accounts.steam.push(library(2, 2));
        r.egs = epic_profile(1);
        r.accounts.epic.push(epic_profile(2));
        let first = r.steam.generation;
        let second = r.accounts.steam[0].generation;
        let friend = 42;
        assert!(r.messenger.incoming_steam(friend, (30, 1)));
        r.messenger.incoming(Store::Epic, friend);
        let inbox = &mut r.accounts.steam[0].inbox;
        for ordinal in [1, 1, 2] {
            inbox.incoming((2, second), friend, (30, ordinal));
        }
        let counts = |r: &Runtime| {
            r.account_cards().into_iter().map(|card| {
                assert_eq!(r.account_unread(card.slot), card.unread);
                card.unread
            }).collect::<Vec<_>>()
        };
        assert_eq!(counts(&r), [1, 2, 1, 0]);
        r.switch_steam_slot(0);
        assert_eq!(r.steam.generation, second);
        assert_eq!(counts(&r), [2, 1, 1, 0]);
        assert!(!r.messenger.incoming_steam(friend, (30, 2)));
        assert_eq!(r.messenger.unread(Store::Steam, friend), 2);
        r.switch_steam_slot(0);
        assert_eq!(r.steam.generation, first);
        assert_eq!(counts(&r), [1, 2, 1, 0]);
        assert!(!r.messenger.incoming_steam(friend, (30, 1)));
        assert!(r.messenger.incoming_steam(friend, (30, 2)));
        assert_eq!(counts(&r), [2, 2, 1, 0]);
    }

    #[test]
    fn twenty_accounts_preserve_every_distinct_game_and_owner() {
        let mut r = Runtime::default();
        r.steam = library(1, 1);
        r.egs = epic_profile(1);
        for id in 2..=10 {
            r.accounts.steam.push(library(id, id as u32));
            r.accounts.epic.push(epic_profile(id));
        }
        let (steam, epic) = r.snapshots();
        assert_eq!(r.account_cards().len(), 20);
        assert_eq!(merged_steam(steam).unwrap().games.len(), 11);
        assert_eq!(merged_epic(epic).unwrap().games.len(), 11);
        let shared = Target::Steam(730);
        let common = Target::Epic("shared".into());
        for target in [&shared, &common] {
            assert_eq!(r.owners(target).len(), 10);
            assert!(r.preferred_owner(target).is_none());
            let owner = r.owners(target)[6];
            r.accounts.remember = true;
            assert!(r.select_owner(target, owner));
            r.accounts.chosen = None;
            assert_eq!(r.preferred_owner(target), Some(owner));
        }
        let first = r.steam.generation;
        assert!(!r.select_owner(&common, first));
        assert_eq!(r.preferred_owner(&Target::Steam(1)), Some(first));
        let prefs = serde_json::to_string(&r.accounts.book).unwrap();
        let mut restarted = Runtime::default();
        restarted.accounts.book = serde_json::from_str(&prefs).unwrap();
        restarted.steam = library(7, 7);
        restarted.accounts.steam.push(library(1, 1));
        assert_eq!(
            restarted.preferred_owner(&shared),
            Some(restarted.steam.generation)
        );
        restarted.accounts.remember = false;
        assert!(restarted.select_owner(&shared, restarted.accounts.steam[0].generation));
        restarted.accounts.chosen = None;
        assert!(restarted.preferred_owner(&shared).is_none());
    }
    #[test]
    fn background_renewal_preserves_saved_account_order() {
        let mut book = Book::default();
        let a = format!("{:032x}", 17);
        let b = format!("{:032x}", 29);
        assert!(book.remember_steam(17, true));
        assert!(book.remember_steam(29, false));
        assert!(book.remember_epic(&a, true));
        assert!(book.remember_epic(&b, false));
        assert!(book.remember_steam(17, false));
        assert!(book.remember_epic(&a, false));
        assert_eq!(book.steam, [17, 29]);
        assert_eq!(book.epic, [a, b]);
    }

    #[test]
    fn missing_primary_login_requires_explicit_choice_of_another_owner() {
        let mut r = Runtime::default();
        r.steam = library(1, 1);
        r.steam.games = None;
        r.accounts.steam.push(library(2, 2));
        r.egs = epic_profile(1);
        r.egs.library = None;
        r.accounts.epic.push(epic_profile(2));
        for target in [Target::Steam(730), Target::Epic("shared".into())] {
            assert_eq!(r.preferred_owner(&target), None);
            let other = r.owners(&target)[0];
            assert!(r.select_owner(&target, other));
            assert_eq!(r.preferred_owner(&target), Some(other));
        }
    }

    #[test]
    fn revoked_choice_does_not_fall_back_to_another_owner() {
        let mut r = Runtime::default();
        r.steam = library(1, 1);
        r.accounts.steam.push(library(2, 2));
        r.egs = epic_profile(1);
        r.accounts.epic.push(epic_profile(2));
        for target in [Target::Steam(730), Target::Epic("shared".into())] {
            let owners = r.owners(&target);
            assert!(r.select_owner(&target, owners[0]));
            match target {
                Target::Steam(_) => r.steam.games = Some(Arc::new(vec![])),
                Target::Epic(_) => r.egs.library = None,
                _ => unreachable!(),
            }
            r.accounts.invalidate_owners();
            assert_eq!(r.owners(&target), [owners[1]]);
            assert_eq!(r.preferred_owner(&target), None);
            assert!(r.select_owner(&target, owners[1]));
            assert_eq!(r.preferred_owner(&target), Some(owners[1]));
        }
    }
    #[test]
    fn slow_primary_profiles_keep_identity_and_preferred_launch() {
        let mut r = Runtime::default();
        assert_eq!(r.selected_profile_key(), 0);
        r.egs = epic_profile(42);
        r.egs.library = None;
        r.accounts.epic.push(epic_profile(53));
        assert_eq!(
            r.selected_profile_key(),
            crate::library::epic_profile_key(&r.egs.id)
        );
        r.steam = library(42, 1);
        r.steam.games = None;
        r.steam.busy = true;
        r.accounts.steam.push(library(53, 2));
        assert_eq!(r.selected_profile_key(), 42);
        let (steam, epic) = r.snapshots();
        assert_eq!(merged_steam(steam).unwrap().id, 42);
        assert_eq!(merged_epic(epic).unwrap().id, r.egs.id);
        let target = Target::Steam(730);
        assert_eq!(r.preferred_owner(&target), None);
        r.accounts
            .book
            .preferred
            .insert(crate::install::key(&target), "42".into());
        r.steam.busy = false;
        assert_eq!(r.preferred_owner(&target), None);
        r.steam = library(42, 1);
        r.accounts.invalidate_owners();
        assert_eq!(r.preferred_owner(&target), Some(r.steam.generation));
    }
    #[test]
    fn wallet_uses_exact_minor_units_and_does_not_invent_zero() {
        for code in [-1, 0, i32::MAX] {
            assert_eq!(super::currency_code(code), None);
        }
        assert_eq!(super::currency_code(1), Some("USD"));
        assert_eq!(super::currency_code(18), Some("UAH"));
        let mut msg = dash_cm::Wallet {
            balance: Some(200),
            balance64: Some(2438),
            currency: Some(18),
            ..Default::default()
        };
        assert_eq!(steam_balance(&msg).as_deref(), Some("24,38 UAH"));
        msg.currency = Some(1200);
        assert!(steam_balance(&msg).is_none());
        msg.has_wallet = Some(false);
        msg.currency = Some(1);
        assert!(steam_balance(&msg).is_none());
        assert_eq!(game_count(22), "22 игры");
        assert_eq!(game_count(111), "111 игр");
    }
}
