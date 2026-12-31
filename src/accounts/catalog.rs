//! Account-scoped presentation data only. This module cannot create a license,
//! choose a launch owner, supply an executable path or authorize an update.
use super::{epic, profiles, ProtocolGame, SteamLibrary};
use crate::{library, runtime::Runtime};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const MAX_BYTES: u64 = 24 * 1024 * 1024;
const MAX_AGE: u64 = 7 * 86400;
const STEAM: u8 = 1;
const EPIC: u8 = 2;
pub(crate) const STARTUP_WAIT: Duration = Duration::from_secs(8);
pub(crate) const STARTUP_ACTIONS: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Startup {
    pub started: Option<Instant>,
    pub missing: u8,
    pub skip: bool,
}
impl Startup {
    pub fn active(&self) -> bool {
        self.started.is_some()
    }
    pub fn can_skip(&self, start: Instant) -> bool {
        self.started == Some(start)
            && !self.skip
            && self.missing != 0
            && start.elapsed() >= STARTUP_ACTIONS
    }
    pub fn deadline(&mut self, start: Instant) -> bool {
        if self.started != Some(start) || self.skip {
            return false;
        }
        self.skip = true;
        self.missing = 0;
        true
    }
    pub fn status(&self) -> &'static str {
        match self.missing {
            0 => "Открываем библиотеку…",
            STEAM => "Получаем список игр Steam…",
            EPIC => "Получаем список игр Epic Games…",
            _ => "Получаем списки игр Steam и Epic Games…",
        }
    }
    pub fn wait_for(&mut self, missing: u8) -> bool {
        if missing == 0 {
            *self = Self::default();
            return false;
        }
        // A gated worker may return after the deadline. Keep the same start
        // and skip flag until its ungated replacement publishes the report.
        if !self.active() || self.skip {
            return false;
        }
        self.missing = missing;
        true
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    owner: String,
    at: u64,
    name: String,
    country: Option<String>,
    rows: Rows,
}
#[derive(Serialize, Deserialize)]
enum Rows {
    Steam(Vec<Tile>),
    Epic(Vec<epic::GameLicense>),
}
#[derive(Serialize, Deserialize)]
struct Tile {
    id: u32,
    title: String,
    minutes: i32,
    last: u32,
    icon: Option<String>,
}
impl From<Tile> for ProtocolGame {
    fn from(x: Tile) -> Self {
        Self {
            appid: x.id,
            name: x.title,
            playtime_forever: x.minutes,
            rtime_last_played: x.last,
            img_icon_url: x.icon,
            app_type: Some("game".into()),
            public_build_id: None,
            installdir: None,
            launch: Vec::new(),
        }
    }
}

fn root() -> PathBuf {
    library::data_path().join("catalog-v1")
}
fn file(root: &Path, owner: &str) -> Option<PathBuf> {
    (profiles::epic_id(owner)
        || (owner.bytes().all(|b| b.is_ascii_digit())
            && owner.parse::<u64>().is_ok_and(dash_cm::is_person)))
    .then(|| root.join(format!("{owner}.json")))
}
fn valid_art(link: &str) -> bool {
    link.is_empty()
        || (link.len() <= 4096
            && url::Url::parse(link).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.port().is_none()
                    && url.host_str().is_some_and(|h| {
                        [".epicgames.com", ".unrealengine.com", ".epicgamescdn.com"]
                            .iter()
                            .any(|suffix| h.ends_with(suffix))
                    })
            }))
}
impl Stored {
    fn read(root: &Path, owner: &str, now: u64) -> Option<Self> {
        let path = file(root, owner)?;
        let metadata = fs::symlink_metadata(&path).ok()?;
        if !metadata.is_file() || metadata.len() > MAX_BYTES {
            return None;
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        fs::File::open(path)
            .ok()?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_BYTES {
            return None;
        }
        let data: Self = serde_json::from_slice(&bytes).ok()?;
        if data.owner != owner
            || now.checked_sub(data.at)? > MAX_AGE
            || data.name.len() > 512
            || data.country.as_ref().is_some_and(|s| {
                !s.is_empty() && (s.len() != 2 || !s.bytes().all(|c| c.is_ascii_alphabetic()))
            })
        {
            return None;
        }
        let title = |s: &str| !s.trim().is_empty() && s.len() <= 1024;
        let ok = match &data.rows {
            Rows::Steam(rows) => {
                !profiles::epic_id(owner)
                    && rows.len() <= 100_000
                    && rows.iter().all(|g| {
                        library::is_steam_game_id(g.id)
                            && title(&g.title)
                            && g.icon.as_ref().is_none_or(|s| s.len() <= 128)
                    })
            }
            Rows::Epic(rows) => {
                profiles::epic_id(owner)
                    && rows.len() <= 50_000
                    && rows.iter().all(|g| {
                        title(&g.title)
                            && g.app.len() <= 512
                            && g.app.split(':').count() == 3
                            && g.app.split(':').all(|s| {
                                !s.is_empty()
                                    && !s.contains(['/', '\\'])
                                    && !s.chars().any(char::is_control)
                            })
                            && [&g.icon, &g.hero, &g.cover, &g.logo]
                                .into_iter()
                                .all(|v| valid_art(v))
                    })
            }
        };
        ok.then_some(data)
    }

    fn read_epic(root: &Path, owner: &str, now: u64) -> Option<epic::Library> {
        let data = Self::read(root, owner, now)?;
        let Rows::Epic(games) = data.rows else {
            return None;
        };
        Some(epic::Library {
            id: data.owner,
            name: data.name,
            country: data.country.unwrap_or_default(),
            games,
        })
    }

    fn from_steam(lib: SteamLibrary) -> Self {
        let games = lib
            .games
            .iter()
            .filter(|g| super::catalog_game(g))
            .map(|g| Tile {
                id: g.appid,
                title: g.name.clone(),
                minutes: g.playtime_forever,
                last: g.rtime_last_played,
                icon: g.img_icon_url.clone(),
            })
            .collect();
        Self {
            owner: lib.id.to_string(),
            at: library::now(),
            name: lib.name,
            country: lib.country,
            rows: Rows::Steam(games),
        }
    }
}

// A slow serialization cannot overwrite a newer update or resurrect an
// unlinked profile. Only the final atomic rename shares the unlink lock.
fn writes() -> &'static Mutex<HashMap<String, u64>> {
    static TICKETS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    TICKETS.get_or_init(Default::default)
}
fn ticket(owner: &str) -> u64 {
    let mut tickets = writes().lock().unwrap_or_else(|e| e.into_inner());
    let seq = tickets.entry(owner.to_owned()).or_default();
    *seq = seq.wrapping_add(1);
    *seq
}
fn commit(root: &Path, data: Stored, seq: u64) -> Option<()> {
    let path = file(root, &data.owner)?;
    fs::create_dir_all(root).ok()?;
    let bytes = serde_json::to_vec(&data).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut tmp = tempfile::NamedTempFile::new_in(root).ok()?;
    tmp.write_all(&bytes).ok()?;
    let latest = writes().lock().ok()?;
    if latest.get(&data.owner) != Some(&seq) {
        return None;
    }
    tmp.persist(path).ok()?;
    Some(())
}
pub(super) fn forget(owner: &str) {
    if cfg!(any(test, feature = "previews")) {
        return;
    }
    ticket(owner);
    if let Some(path) = file(&root(), owner) {
        let _ = fs::remove_file(path);
    }
}
fn restore_steam_playtime_at(root: &Path, now: u64, owner: u64, games: &mut [ProtocolGame]) {
    let Some(Stored {
        rows: Rows::Steam(rows),
        ..
    }) = Stored::read(root, &owner.to_string(), now)
    else {
        return;
    };
    super::preserve_playtime(rows.into_iter().map(|g| (g.id, (g.minutes, g.last))), games);
}

pub(super) fn restore_steam_playtime(owner: u64, games: &mut [ProtocolGame]) {
    if !cfg!(any(test, feature = "previews")) {
        restore_steam_playtime_at(&root(), library::now(), owner, games);
    }
}

pub(super) fn save_steam(lib: SteamLibrary) {
    if cfg!(any(test, feature = "previews")) {
        return;
    }
    if let Some(pool) = super::service() {
        let seq = ticket(&lib.id.to_string());
        pool.spawn_blocking(move || commit(&root(), Stored::from_steam(lib), seq));
    }
}
/// Display metadata only. Live Epic entitlements decide which rows can be used.
pub(super) fn cached_epic(owner: &str) -> Option<epic::Library> {
    if cfg!(any(test, feature = "previews")) {
        return None;
    }
    Stored::read_epic(&root(), owner, library::now())
}
pub(super) fn save_epic(lib: Arc<epic::Library>) {
    if cfg!(any(test, feature = "previews")) {
        return;
    }
    if let Some(pool) = super::service() {
        let seq = ticket(&lib.id);
        pool.spawn_blocking(move || {
            commit(
                &root(),
                Stored {
                    owner: lib.id.clone(),
                    at: library::now(),
                    name: lib.name.clone(),
                    country: Some(lib.country.clone()),
                    rows: Rows::Epic(lib.games.clone()),
                },
                seq,
            )
        });
    }
}

// Capture exact identities on the UI thread. Read optional disk data on the
// scan worker, and only for a restored or newly authenticated DASH account.
pub(crate) struct Plan {
    steam: Vec<SteamLibrary>,
    epic: Vec<Arc<epic::Library>>,
    // A restored identity may still read its own display cache after a
    // failure. Only wait for a missing cache while a first result is pending.
    wait_steam: HashMap<u64, bool>,
    wait_epic: HashMap<String, bool>,
}
impl Runtime {
    pub(crate) fn catalog_plan(&self) -> Plan {
        let (steam, epic) = self.snapshots();
        Plan {
            steam,
            epic,
            wait_steam: self
                .all_steam()
                .filter(|a| {
                    (a.games.is_none() || a.pending_playtime)
                        && (a.busy || a.session.is_some() || a.stop.is_some())
                })
                .filter_map(|a| {
                    let waiting =
                        a.busy || a.session.is_some() && a.error != Some(super::LIBRARY_ERROR);
                    Some((a.id?, waiting))
                })
                .collect(),
            wait_epic: self
                .all_epic()
                .filter(|a| {
                    !a.id.is_empty()
                        && (a.library.is_none() || a.pending_catalog)
                        && (a.busy || a.session.is_some() || a.restoring())
                })
                .map(|a| (a.id.clone(), a.busy || a.pending_catalog))
                .collect(),
        }
    }
}
impl Plan {
    fn hydrate(&mut self, root: &Path, now: u64) -> u8 {
        let mut missing = 0;
        for lib in &mut self.steam {
            let Some(&waiting) = self.wait_steam.get(&lib.id) else {
                continue;
            };
            let Some(Stored {
                rows: Rows::Steam(games),
                name,
                country,
                ..
            }) = Stored::read(root, &lib.id.to_string(), now)
            else {
                if waiting {
                    missing |= STEAM;
                }
                continue;
            };
            lib.games = Arc::new(games.into_iter().map(Into::into).collect());
            if lib.name.trim().is_empty() {
                lib.name = name;
            }
            if lib.country.is_none() {
                lib.country = country;
            }
        }
        for lib in &mut self.epic {
            let Some(&waiting) = self.wait_epic.get(&lib.id) else {
                continue;
            };
            let Some(cached) = Stored::read_epic(root, &lib.id, now) else {
                if waiting {
                    missing |= EPIC;
                }
                continue;
            };
            *lib = Arc::new(cached);
        }
        missing
    }

    pub(crate) fn scan(
        mut self,
        sources: &library::Sources,
        gate: bool,
    ) -> Result<library::Report, u8> {
        let missing = self.hydrate(&root(), library::now());
        if gate && missing != 0 {
            return Err(missing);
        }
        let mut report = sources.scan_profiles(self.steam, self.epic);
        // Discovery can cache file metadata by timestamp. A previously confirmed
        // alias requires the exact bytes on every scan, even at the same mtime.
        report
            .epic_probes
            .retain(crate::install::epic::alias_current);
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Target;
    use std::collections::HashSet;
    const ME: u64 = 76561198000000235;
    const EGS: &str = "0123456789abcdef0123456789abcdef";

    fn steam(owner: u64, ids: impl IntoIterator<Item = u32>) -> Stored {
        Stored {
            owner: owner.to_string(),
            at: 10,
            name: "My games".into(),
            country: Some("UA".into()),
            rows: Rows::Steam(
                ids.into_iter()
                    .map(|id| Tile {
                        id,
                        title: format!("Game {id}"),
                        minutes: 120,
                        last: 17,
                        icon: None,
                    })
                    .collect(),
            ),
        }
    }

    #[test]
    fn warm_snapshots_fill_only_waiting_display_rows_and_never_grants() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        let mut rt = Runtime::default();
        rt.steam.id = Some(ME);
        rt.steam.busy = true;
        rt.egs.id = EGS.into();
        rt.egs.busy = true;
        assert_eq!(rt.catalog_plan().hydrate(dir, 10), STEAM | EPIC);
        commit(dir, steam(ME, [730, 1422450]), ticket(&ME.to_string())).unwrap();
        assert_eq!(rt.catalog_plan().hydrate(dir, 10), EPIC);
        let app = "game:base:win";
        let record = Stored {
            owner: EGS.into(),
            at: 10,
            name: "Guest".into(),
            country: None,
            rows: Rows::Epic(vec![epic::GameLicense {
                app: app.into(),
                title: "Local fixture".into(),
                version: "NEVER_COPY".into(),
                ..Default::default()
            }]),
        };
        commit(dir, record, ticket(EGS)).unwrap();
        assert!(cached_epic(EGS).is_none());
        assert!(Stored::read_epic(dir, &ME.to_string(), 100).is_none());
        assert!(Stored::read_epic(dir, EGS, MAX_AGE + 11).is_none());
        let mut warm = rt.catalog_plan();
        assert_eq!(warm.hydrate(dir, 100), 0);
        assert_eq!(warm.steam[0].games.len(), 2);
        assert!(warm.steam[0].games[0].launch.is_empty());
        assert_eq!(warm.epic[0].games[0].app, app);
        assert!(warm.epic[0].games[0].version.is_empty());
        assert!(rt.owners(&Target::Steam(730)).is_empty());
        assert!(rt.owners(&Target::Epic(app.into())).is_empty());
        assert!(!rt.steam.grant_catalog_ready());
        rt.steam.games = Some(Arc::default());
        rt.egs.library = Some(Arc::new(epic::Library {
            id: EGS.into(),
            ..Default::default()
        }));
        let mut authoritative = rt.catalog_plan();
        assert_eq!(authoritative.hydrate(dir, 100), 0);
        assert!(authoritative.epic[0].games.is_empty() && authoritative.steam[0].games.is_empty());
    }

    #[test]
    fn corrupt_changed_owner_future_and_expired_rows_stay_out() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        let id = (ME + 1).to_string();
        let old = ticket(&id);
        commit(dir, steam(ME + 1, [1]), ticket(&id)).unwrap();
        assert!(commit(dir, steam(ME + 1, [2]), old).is_none());
        assert!(Stored::read(dir, &id, 10 + MAX_AGE).is_some());
        assert!(Stored::read(dir, &id, 11 + MAX_AGE).is_none());
        assert!(Stored::read(dir, &id, 9).is_none());
        let other = (ME + 2).to_string();
        fs::copy(file(dir, &id).unwrap(), file(dir, &other).unwrap()).unwrap();
        assert!(Stored::read(dir, &other, 10).is_none());
        fs::write(file(dir, &id).unwrap(), b"{broken").unwrap();
        assert!(Stored::read(dir, &id, 10).is_none());
        assert!(file(dir, "../other").is_none());
        assert!(!valid_art("https://cdn.epicgames.com.attacker.test/a.png"));
    }

    #[gpui::test]
    fn first_playtime_timeout_preserves_only_cached_times_for_confirmed_games(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::Event;
        use gpui::AppContext;
        let dir = tempfile::tempdir().unwrap();
        let owner = ME + 100;
        let key = owner.to_string();
        let launcher = cx.new(|cx| crate::Launcher::new(cx.focus_handle(), Instant::now()));
        for provisional in [false, true] {
            commit(dir.path(), steam(owner, [42, 99]), ticket(&key)).unwrap();
            launcher.update(cx, |app, cx| {
                app.demo = false;
                app.rt = Runtime::default();
                app.rt.loading = true;
                let _rx = app.rt.steam.test_update_catalog(42, 777);
                app.rt.steam.id = Some(owner);
                let slot = app.rt.steam.generation;
                let row = app.rt.steam.games.take().unwrap()[0].clone();
                app.rt.steam.invalidate_pics();
                let snapshot = |pending_playtime, playtime_available| Event::Library {
                    owner,
                    games: vec![
                        ProtocolGame {
                            appid: 7,
                            ..row.clone()
                        },
                        row.clone(),
                    ],
                    dlc: Default::default(),
                    personal: Default::default(),
                    pending_playtime,
                    playtime_available,
                };
                if provisional {
                    let mut early = snapshot(true, false);
                    assert!(early.missing_playtime().is_none());
                    app.steam_event(slot, early, cx);
                }
                let mut reply = snapshot(false, false);
                let (id, games) = reply.missing_playtime().unwrap();
                assert!(app.rt.needs_cached_playtime(slot, id));
                assert!(!app.rt.needs_cached_playtime(slot, id + 1));
                restore_steam_playtime_at(dir.path(), 10, id, games);
                app.steam_event(slot, reply, cx);
                assert!(!app.rt.needs_cached_playtime(slot, id));
                let lib = app.rt.steam.snapshot().unwrap();
                let first = &lib.games[0];
                assert_eq!(
                    (first.appid, first.playtime_forever, first.rtime_last_played),
                    (42, 120, 17)
                );
                assert_eq!(first.public_build_id, Some(777));
                assert_eq!(first.name, "Test");
                assert_eq!((lib.games[1].appid, lib.games[1].playtime_forever), (7, 0));
                assert!(app.rt.owners(&Target::Steam(99)).is_empty());
                commit(dir.path(), Stored::from_steam(lib), ticket(&key)).unwrap();

                let mut restarted = Runtime::default();
                restarted.steam.id = Some(id);
                restarted.steam.busy = true;
                let mut plan = restarted.catalog_plan();
                assert_eq!(plan.hydrate(dir.path(), library::now()), 0);
                assert_eq!(plan.steam[0].games.len(), 2);
                assert_eq!(plan.steam[0].games[0].playtime_forever, 120);
                assert!(restarted.owners(&Target::Steam(42)).is_empty());

                let mut empty = snapshot(false, true);
                assert!(empty.missing_playtime().is_none());
                app.steam_event(slot, empty, cx);
                assert!(app
                    .rt
                    .steam
                    .games
                    .as_ref()
                    .unwrap()
                    .iter()
                    .all(|g| g.playtime_forever == 0 && g.rtime_last_played == 0));
            });
        }
    }

    #[test]
    fn failed_secondary_does_not_hold_a_healthy_profile_or_grant_its_cache() {
        let folder = tempfile::tempdir().unwrap();
        let mut rt = Runtime::default();
        rt.steam.id = Some(ME);
        rt.steam.games = Some(Arc::new(vec![ProtocolGame::from(Tile {
            id: 730,
            title: "Game".into(),
            minutes: 0,
            last: 0,
            icon: None,
        })]));
        let guest = ME + 7;
        let mut secondary = super::super::Steam::default();
        secondary.id = Some(guest);
        secondary.busy = true;
        secondary.stop = Some(tokio::sync::oneshot::channel().0);
        rt.accounts.steam.push(secondary);
        assert_eq!(rt.catalog_plan().hydrate(folder.path(), 10), STEAM);
        let mut old_plan = rt.catalog_plan();
        rt.accounts.steam[0].busy = false;
        rt.accounts.steam[0].error = Some("Offline");
        assert_eq!(old_plan.hydrate(folder.path(), 10), STEAM);
        let mut ready = rt.catalog_plan();
        assert_eq!(ready.hydrate(folder.path(), 10), 0);
        assert_eq!(ready.steam[0].id, ME);
        assert_eq!(ready.steam[0].games[0].appid, 730);
        assert!(ready.steam[1].games.is_empty());
        commit(
            folder.path(),
            steam(guest, [42]),
            ticket(&guest.to_string()),
        )
        .unwrap();
        let mut warm = rt.catalog_plan();
        assert_eq!(warm.hydrate(folder.path(), 10), 0);
        assert_eq!(warm.steam[1].games[0].appid, 42);
        assert!(rt.owners(&Target::Steam(42)).is_empty());
    }

    #[test]
    fn startup_deadline_is_bound_to_one_profile_and_survives_an_inflight_scan() {
        let start = Instant::now();
        let mut gate = Startup {
            started: Some(start),
            ..Default::default()
        };
        assert!(gate.wait_for(STEAM | EPIC));
        assert!(gate.wait_for(STEAM) && !gate.can_skip(start));
        assert!(!gate.deadline(start - STARTUP_WAIT));
        assert!(gate.deadline(start));
        assert!(!gate.deadline(start));
        assert!(!gate.wait_for(STEAM));
        assert!(gate.active() && gate.skip);
        assert!(!gate.wait_for(0) && !gate.active());
        gate.started = Some(start);
        assert!(gate.deadline(start));
        assert!(!gate.wait_for(EPIC) && gate.skip);
    }

    #[test]
    fn slow_start_actions_precede_deadline_and_belong_only_to_that_scan() {
        let start = Instant::now() - STARTUP_ACTIONS;
        let mut gate = Startup {
            started: Some(start),
            ..Default::default()
        };
        assert!(STARTUP_ACTIONS < STARTUP_WAIT);
        assert!(!gate.can_skip(start));
        assert!(gate.wait_for(STEAM | EPIC));
        assert!(gate.can_skip(start));
        assert!(!gate.can_skip(start - STARTUP_ACTIONS));
        assert!(gate.deadline(start));
        assert!(!gate.can_skip(start));
        assert!(!gate.wait_for(STEAM));
    }

    #[test]
    #[ignore = "read-only local Steam manifests, isolated DASH data root"]
    fn installed_library_warm_start() {
        assert!(std::env::var_os("DASH_SCAN_ISOLATED").is_some());
        let source = library::Sources::detect();
        let initial = source.scan();
        let mut ids = Vec::new();
        let mut installed = HashSet::new();
        for game in &initial.games {
            for s in &game.sources {
                if let Target::Steam(id) = s.target {
                    ids.push(id);
                    if s.dir.is_absolute() {
                        installed.insert(id);
                    }
                }
            }
        }
        assert!(!installed.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let id = ME + 42;
        let mut store = steam(id, ids);
        store.at = library::now();
        commit(dir.path(), store, ticket(&id.to_string())).unwrap();
        let mut rt = Runtime::default();
        rt.steam.id = Some(id);
        rt.steam.busy = true;
        for _ in 0..3 {
            let start = Instant::now();
            let mut plan = rt.catalog_plan();
            assert_eq!(plan.hydrate(dir.path(), library::now()), 0);
            let restored = start.elapsed();
            let steam_count = plan.steam[0].games.len();
            let sources = library::Sources::detect();
            let report = sources.scan_profiles(plan.steam, plan.epic);
            let _ = sources.fingerprint();
            let elapsed = start.elapsed();
            let found = report
                .games
                .iter()
                .flat_map(|g| g.sources.iter())
                .filter(|s| s.dir.is_absolute())
                .filter_map(|s| match s.target {
                    Target::Steam(id) => Some(id),
                    _ => None,
                })
                .collect::<HashSet<_>>();
            assert_eq!(found, installed);
            println!(
                "Cache {:?}, total scan {:?}, Steam {}, installed {}",
                restored,
                elapsed,
                steam_count,
                found.len()
            );
        }
    }
}
