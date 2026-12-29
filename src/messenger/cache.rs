//! A single background pass per Steam connection. CM history comes back
//! through RecentMessages, independently of the visible-thread read receipts.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use steam_cm_protocol::chat::GameInvite;

const PEERS: usize = 15;
const ROWS: usize = 32;
const MAX_TEXT: usize = 4096;
const MAX_BYTES: usize = 1024 * 1024;
const LIFETIME: u64 = 7 * 86400;

fn fresh(timestamp: u32, now: u64) -> bool {
    timestamp != 0
        && now
            .checked_sub(u64::from(timestamp))
            .is_some_and(|age| age <= LIFETIME)
}

pub(super) struct Preload {
    session: Session,
    social: dash_cm::Social,
    bodies: bool,
    pub(super) index: Option<bool>,
    _task: Task<()>,
}

impl Preload {
    pub(super) fn current(&self, app: &Launcher) -> bool {
        app.chat_profile() == Some(self.session)
            && self.bodies != app.rt.prefs.disable_chat_preload
            && app.rt.steam.connected()
            && app
                .rt
                .steam
                .social
                .as_ref()
                .is_some_and(|s| s.same_session(&self.social))
    }
}

fn newest(owner: u64, sessions: &HashMap<u64, u32>) -> Vec<(u64, u32)> {
    let mut peers: Vec<_> = sessions
        .iter()
        .filter_map(|(&id, &time)| {
            (id != owner && dash_cm::is_person(id) && time != 0).then_some((id, time))
        })
        .collect();
    peers.sort_unstable_by_key(|&(id, time)| (Reverse(time), id));
    peers.truncate(PEERS);
    peers
}

impl State {
    fn index_chats(
        &mut self,
        owner: u64,
        sessions: Vec<(u64, u32, u32)>,
        bodies: bool,
    ) -> Option<Vec<(u64, u32)>> {
        // Even in on-demand mode, keep Steam's ordering and unread counts.
        let latest = bodies.then(|| sessions.iter().map(|&(id, time, _)| (id, time)).collect());
        self.sessions(sessions);
        latest.map(|latest| newest(owner, &latest))
    }
}

impl Launcher {
    // Account switching can update the active connection before that profile's
    // preferences arrive. Never apply the previous profile's cache settings.
    pub(super) fn chat_profile(&self) -> Option<Session> {
        self.chat_account()
            .filter(|&(owner, _)| self.rt.profile_key == owner && dash_cm::is_person(owner))
    }

    fn cached_session(&self) -> Option<Session> {
        self.chat_profile()
            .filter(|_| !self.rt.prefs.disable_chat_cache)
    }

    pub(crate) fn apply_chat_preferences(&mut self, cx: &mut Cx) {
        if self.rt.prefs.hide_incoming_calls {
            self.rt.messenger.clear_rings();
        }
        if self.rt.prefs.hide_typing {
            self.rt.messenger.typing = Default::default();
        }
        self.preload_chats(cx);
        cx.notify();
    }

    pub(crate) fn preload_chats(&mut self, cx: &mut Cx) {
        // Apply this before the connection checks, including on offline startup.
        let profile = self.chat_profile();
        let disabled = profile.filter(|_| self.rt.prefs.disable_chat_cache);
        if disabled != self.rt.messenger.cache_disabled {
            self.rt.messenger.cache_disabled = disabled;
            if let Some((owner, _)) = disabled {
                self.rt.messenger.cache_write = None;
                if !forget(owner) {
                    self.notice("Не удалось удалить локальный кэш переписок Steam.");
                }
            }
        }
        if self
            .rt
            .messenger
            .preload
            .as_ref()
            .is_some_and(|p| p.current(self))
        {
            return;
        }
        // Drop the previous task even when the new connection isn't ready yet.
        self.rt.messenger.preload = None;
        if cfg!(any(test, feature = "previews"))
            || !self.rt.steam.connected()
            || self.rt.steam.people.is_empty()
        {
            return;
        }
        let (Some(session), Some(social)) = (profile, self.rt.steam.social.clone()) else {
            return;
        };
        let owner = session.0;
        let api = social.clone();
        let bodies = !self.rt.prefs.disable_chat_preload;
        let revision = self.cached_session().map(|_| current_ticket(owner));
        let task = cx.spawn(async move |weak, cx| {
            let current = |app: &Launcher| {
                app.rt.messenger.preload.as_ref().is_some_and(|load| {
                    load.session == session
                        && load.social.same_session(&api)
                        && load.bodies == bodies
                        && load.current(app)
                })
            };
            let result = api.recent_chats(owner).await;
            let Ok(Some(targets)) = weak.update(cx, |app, cx| {
                if !current(app) {
                    return None;
                }
                app.rt.messenger.preload.as_mut()?.index = Some(result.is_ok());
                cx.notify();
                let mut sessions = result.ok()?;
                sessions.retain(|&(id, _, _)| api.relation(id) == Some(Relation::Friend));
                app.rt.messenger.index_chats(owner, sessions, bodies)
            }) else {
                return;
            };
            // Only a successful index, including an authoritative empty one,
            // can retire old threads. A transport error returns above.
            if revision.is_some_and(|seq| current_ticket(owner) == seq) {
                let peers: HashSet<_> = targets.iter().map(|&(id, _)| id).collect();
                let revision = ticket(owner);
                let cached = cx
                    .background_executor()
                    .spawn(
                        async move { prune(&path(owner), owner, library::now(), &peers, revision) },
                    )
                    .await;
                if let Some(snapshot) = cached {
                    let _ = weak.update(cx, |app, cx| {
                        if current(app)
                            && app.cached_session() == Some(session)
                            && current_ticket(owner) == revision
                        {
                            for (id, rows) in snapshot.valid_rows(&targets) {
                                if api.relation(id) == Some(Relation::Friend) {
                                    app.rt.steam.insert_messages(id, rows);
                                }
                            }
                            cx.notify();
                        }
                    });
                }
            }
            // One page at a time. Stop immediately on throttle or session change;
            // tolerate up to 2 isolated unconfirmed replies before stopping.
            let mut consecutive_unconfirmed = 0u8;
            for (id, _) in targets {
                if !weak.update(cx, |app, _| current(app)).unwrap_or(false) {
                    break;
                }
                if api.relation(id) != Some(Relation::Friend) {
                    continue;
                }
                match api.history(owner, id, None).await {
                    Ok(_) => consecutive_unconfirmed = 0,
                    Err(SocialError::Rejected(84) | SocialError::Changed) => break,
                    Err(SocialError::Unconfirmed) => {
                        consecutive_unconfirmed = consecutive_unconfirmed.saturating_add(1);
                        if consecutive_unconfirmed >= 3 {
                            break;
                        }
                    }
                    Err(_) => {}
                }
            }
        });
        self.rt.messenger.preload = Some(Preload {
            session,
            social,
            bodies,
            index: None,
            _task: task,
        });
    }

    pub(crate) fn save_chats(&mut self, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews")) {
            return;
        }
        let Some(session) = self.cached_session() else {
            return;
        };
        let seq = ticket(session.0);
        self.rt.messenger.cache_write = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(900))
                .await;
            let Ok(Some(snapshot)) = weak.update(cx, |app, _| {
                (app.cached_session() == Some(session) && current_ticket(session.0) == seq)
                    .then(|| Snapshot::capture(session.0, &app.rt.steam.messages, library::now()))
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move {
                    let _ = store(&path(session.0), &snapshot, seq);
                })
                .await;
        }));
    }
}

type Row = (u32, u32, bool, String);

#[derive(Serialize, Deserialize)]
struct Snapshot {
    owner: u64,
    saved: u64,
    chats: Vec<(u64, Vec<Row>)>,
}

impl Snapshot {
    fn capture(owner: u64, messages: &HashMap<u64, Vec<ChatMessage>>, saved: u64) -> Self {
        let latest = messages
            .iter()
            .filter_map(|(&peer, rows)| Some((peer, rows.last()?.timestamp)))
            .collect();
        let mut chats = Vec::new();
        for (peer, _) in newest(owner, &latest) {
            let history = &messages[&peer];
            let rows: Vec<_> = history[history.len().saturating_sub(ROWS)..]
                .iter()
                .filter(|m| {
                    m.steamid == peer && fresh(m.timestamp, saved) && m.message.len() <= MAX_TEXT
                })
                .map(|m| {
                    (
                        m.timestamp,
                        m.ordinal,
                        m.from_local,
                        GameInvite::display_message(m.message.clone(), false),
                    )
                })
                .collect();
            if !rows.is_empty() {
                chats.push((peer, rows));
            }
        }
        Self {
            owner,
            saved,
            chats,
        }
    }

    // Never resurrect an old conversation solely because a file exists.
    // Require Steam's current session index and the exact latest timestamp.
    fn valid_rows(self, targets: &[(u64, u32)]) -> Vec<(u64, Vec<ChatMessage>)> {
        self.chats
            .into_iter()
            .filter_map(|(id, rows)| {
                let last = rows.last()?.0;
                if !targets.contains(&(id, last))
                    || rows.len() > ROWS
                    || rows
                        .iter()
                        .any(|(t, _, _, s)| *t == 0 || *t > last || s.len() > MAX_TEXT)
                {
                    return None;
                }
                let messages = rows
                    .into_iter()
                    .map(|(timestamp, ordinal, from_local, message)| ChatMessage {
                        steamid: id,
                        timestamp,
                        ordinal,
                        from_local,
                        message,
                    })
                    .collect();
                Some((id, messages))
            })
            .collect()
    }
}

fn path(owner: u64) -> PathBuf {
    library::data_path()
        .join("steam-chat-v1")
        .join(format!("{owner}.bin"))
}

fn crypt(bytes: &[u8], protect: bool) -> Option<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().ok()?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // DPAPI's default scope is the current Windows user. No machine-wide
    // fallback, no prompts, and no plaintext temporary file on failure.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let size = output.cbData as usize;
        let result =
            (size <= MAX_BYTES).then(|| std::slice::from_raw_parts(output.pbData, size).to_vec());
        LocalFree(output.pbData.cast());
        result
    }
}

fn read_snapshot(path: &Path, owner: u64) -> Option<Snapshot> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return None;
    }
    let data: Snapshot = serde_json::from_slice(&crypt(&bytes, false)?).ok()?;
    (data.owner == owner && data.chats.len() <= PEERS).then_some(data)
}

// Expire individual messages even in a snapshot rewritten just moments ago.
// Persist the smaller file (or remove it) before exposing any of its rows.
fn prune(path: &Path, owner: u64, now: u64, members: &HashSet<u64>, seq: u64) -> Option<Snapshot> {
    if current_ticket(owner) != seq {
        return None;
    }
    let mut data = read_snapshot(path, owner)?;
    let expired = now.checked_sub(data.saved)? > LIFETIME;
    let mut changed = false;
    data.chats.retain_mut(|(peer, rows)| {
        if expired || !members.contains(peer) || rows.len() > ROWS {
            changed = true;
            return false;
        }
        let count = rows.len();
        rows.retain(|(timestamp, _, _, text)| fresh(*timestamp, now) && text.len() <= MAX_TEXT);
        for (_, _, _, text) in rows.iter_mut() {
            if GameInvite::parse(text).is_some() {
                let clean = GameInvite::display_message(text.clone(), false);
                changed |= clean != *text;
                *text = clean;
            }
        }
        changed |= rows.len() != count || rows.is_empty();
        !rows.is_empty()
    });
    if changed || data.chats.is_empty() {
        store(path, &data, seq)?;
    }
    (!data.chats.is_empty()).then_some(data)
}

pub(crate) fn prune_friends(session: Session, members: &HashSet<u64>, cx: &mut Cx) {
    if cfg!(any(test, feature = "previews")) {
        return;
    }
    let owner = session.0;
    let seq = ticket(owner);
    let members = members.clone();
    cx.spawn(async move |weak, cx| {
        // A standby account's preferences are not loaded into this launcher.
        let current = weak.update(cx, |app, _| app.cached_session() == Some(session));
        if current.unwrap_or(false) {
            cx.background_executor()
                .spawn(async move {
                    let _ = prune(&path(owner), owner, library::now(), &members, seq);
                })
                .await;
        }
    })
    .detach();
}

// A background write may still be running when the account is unlinked.
fn tickets() -> &'static Mutex<HashMap<u64, u64>> {
    static TICKETS: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    TICKETS.get_or_init(Default::default)
}

fn ticket(owner: u64) -> u64 {
    let mut all = tickets().lock().unwrap_or_else(|e| e.into_inner());
    let seq = all.entry(owner).or_default();
    *seq = seq.wrapping_add(1);
    *seq
}

fn current_ticket(owner: u64) -> u64 {
    tickets()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&owner)
        .copied()
        .unwrap_or_default()
}

fn store(path: &Path, data: &Snapshot, seq: u64) -> Option<()> {
    if current_ticket(data.owner) != seq {
        return None;
    }
    if data.chats.is_empty() {
        let all = tickets().lock().ok()?;
        if all.get(&data.owner) == Some(&seq) {
            fs::remove_file(path).ok()?;
            return Some(());
        }
        return None;
    }
    let root = path.parent()?;
    let sealed = crypt(&serde_json::to_vec(data).ok()?, true)?;
    fs::create_dir_all(root).ok()?;
    let mut tmp = tempfile::NamedTempFile::new_in(root).ok()?;
    tmp.write_all(&sealed).ok()?;
    let all = tickets().lock().ok()?;
    if all.get(&data.owner) != Some(&seq) {
        return None;
    }
    tmp.persist(path).ok()?;
    Some(())
}

fn remove_snapshot(path: &Path, owner: u64) -> bool {
    // Revoke pending writes even when there is no file yet.
    ticket(owner);
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

pub(crate) fn forget(owner: u64) -> bool {
    cfg!(any(test, feature = "previews")) || remove_snapshot(&path(owner), owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "previews")]
    use ::core::prelude::v1::test;

    const OWNER: u64 = 0x0110_0001_0000_0001;
    const FRIEND: u64 = OWNER + 1;

    fn message(steamid: u64, timestamp: u32) -> ChatMessage {
        ChatMessage {
            steamid,
            timestamp,
            ordinal: 7,
            from_local: false,
            message: "Только тестовая переписка".to_owned(),
        }
    }

    #[::core::prelude::v1::test]
    fn on_demand_history_keeps_the_session_index_without_body_requests() {
        let mut state = State::default();
        let sessions = vec![(FRIEND, 70, 2), (FRIEND + 1, 80, 1)];
        assert_eq!(state.index_chats(OWNER, sessions.clone(), false), None);
        assert_eq!(state.recent[&FRIEND], 70);
        assert_eq!(state.total_unread(), 3);
        assert_eq!(
            state.index_chats(OWNER, sessions, true),
            Some(vec![(FRIEND + 1, 80), (FRIEND, 70)])
        );
        assert_eq!(state.total_unread(), 3);
        assert!(state.read_until.is_empty());
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn cache_switch_only_applies_to_the_matching_steam_profile(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let launcher = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |app, cx| {
            app.demo = false;
            app.rt.user = OWNER;
            app.rt.steam.id = Some(OWNER);
            app.rt.profile_key = OWNER;
            let session = (OWNER, app.rt.steam.generation);
            app.rt.prefs.disable_chat_preload = true;
            app.apply_chat_preferences(cx);
            assert_eq!(app.cached_session(), Some(session));
            app.rt.messenger.cache_write = Some(cx.spawn(async |_, _| {}));
            app.rt.prefs.disable_chat_cache = true;
            app.apply_chat_preferences(cx);
            assert_eq!(app.cached_session(), None);
            assert_eq!(app.rt.messenger.cache_disabled, Some(session));
            assert!(app.rt.messenger.cache_write.is_none());

            app.rt.steam.id = Some(FRIEND);
            app.rt.user = FRIEND;
            app.preload_chats(cx);
            assert_eq!(app.rt.messenger.cache_disabled, None);
            app.rt.prefs.disable_chat_cache = false;
            assert_eq!(app.cached_session(), None);
            app.rt.profile_key = FRIEND;
            assert_eq!(app.cached_session(), app.chat_account());
        });
    }

    #[::core::prelude::v1::test]
    fn purge_revokes_pending_writes_only_for_its_owner() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("active.bin");
        let other_file = folder.path().join("standby.bin");
        let (owner, other) = (OWNER + 200, OWNER + 201);
        let history = HashMap::from([(FRIEND, vec![message(FRIEND, 5)])]);
        let snapshot = Snapshot::capture(owner, &history, 10);
        let seq = ticket(owner);
        let other_seq = ticket(other);
        store(&file, &snapshot, seq).unwrap();
        store(
            &other_file,
            &Snapshot::capture(other, &history, 10),
            other_seq,
        )
        .unwrap();
        assert!(remove_snapshot(&file, owner));
        assert!(store(&file, &snapshot, seq).is_none());
        assert!(!file.exists());
        assert!(remove_snapshot(&file, owner));
        assert_eq!(current_ticket(other), other_seq);
        assert!(read_snapshot(&other_file, other).is_some());
    }

    #[::core::prelude::v1::test]
    fn preload_only_keeps_recent_people_and_never_acks_their_history() {
        let mut state = State::default();
        let sessions: Vec<_> = (0..20).map(|i| (FRIEND + i, 100 + i as u32, 2)).collect();
        state.sessions(sessions);
        state
            .recent
            .extend([(0, 900), (OWNER, 999), (FRIEND + 25, 0)]);
        let targets = newest(OWNER, &state.recent);
        assert_eq!(targets.len(), PEERS);
        assert_eq!(targets.first(), Some(&(FRIEND + 19, 119)));
        assert_eq!(targets.last(), Some(&(FRIEND + 5, 105)));
        assert_eq!(state.total_unread(), 40);
        assert!(state.read_until.is_empty() && state.pending.is_empty());
    }

    #[::core::prelude::v1::test]
    fn snapshots_are_bounded_by_conversation_and_match_the_current_index() {
        let mut history: Vec<_> = (1..=64).map(|t| message(FRIEND, t)).collect();
        history[35].steamid = FRIEND + 1;
        history[38].message = "x".repeat(MAX_TEXT + 1);
        let chats = HashMap::from([(FRIEND, history)]);
        let snapshot = || Snapshot::capture(OWNER, &chats, 99);
        assert!(snapshot().valid_rows(&[(FRIEND, 65)]).is_empty());
        assert!(snapshot().valid_rows(&[(FRIEND + 1, 64)]).is_empty());
        let restored = snapshot().valid_rows(&[(FRIEND, 64)]);
        assert_eq!(restored.len(), 1);
        let (peer, rows) = &restored[0];
        assert_eq!(*peer, FRIEND);
        assert_eq!(rows.len(), ROWS - 2);
        assert!(rows
            .iter()
            .all(|m| m.timestamp >= 33 && m.steamid == FRIEND));
    }

    #[::core::prelude::v1::test]
    fn encrypted_cache_rejects_another_owner_tamper_expiry_and_stale_writes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("test.bin");
        let chats = HashMap::from([(FRIEND, vec![message(FRIEND, 5)])]);
        let snapshot = || Snapshot::capture(OWNER, &chats, 10);
        let obsolete = ticket(OWNER);
        let current = ticket(OWNER);
        assert!(store(&path, &snapshot(), obsolete).is_none());
        assert!(!path.exists());
        store(&path, &snapshot(), current).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let text = chats[&FRIEND][0].message.as_bytes();
        assert!(!bytes.windows(text.len()).any(|window| window == text));
        let members = HashSet::from([FRIEND]);
        assert!(read_snapshot(&path, FRIEND).is_none());
        assert!(prune(&path, OWNER, 9, &members, current).is_none());
        let rows = prune(&path, OWNER, 10, &members, current)
            .unwrap()
            .valid_rows(&[(FRIEND, 5)]);
        assert_eq!(rows[0].1[0].message, chats[&FRIEND][0].message);
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(read_snapshot(&path, OWNER).is_none());
    }

    #[::core::prelude::v1::test]
    fn expiry_and_unfriend_rewrite_the_file_and_an_empty_index_removes_it() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("expiry.bin");
        let owner = OWNER + 100;
        let saved = LIFETIME + 5;
        let mut invite = message(FRIEND, saved as u32);
        invite.from_local = true;
        invite.message = "[gameinvite\r\n appid=730 connect=\"secret\"][/gameinvite]".into();
        let messages = HashMap::from([
            (FRIEND, vec![message(FRIEND, 2), message(FRIEND, 6), invite]),
            (FRIEND + 1, vec![message(FRIEND + 1, 7)]),
        ]);
        let snapshot = Snapshot::capture(owner, &messages, saved);
        let seq = ticket(owner);
        store(&file, &snapshot, seq).unwrap();
        let before = read_snapshot(&file, owner).unwrap();
        assert_eq!(before.chats.len(), 2);
        assert_eq!(before.chats[0].1.len(), 2);
        assert_eq!(
            before.chats[0].1[1].3,
            r#"[gameinvite appid="730"][/gameinvite]"#
        );
        let newer = ticket(owner);
        assert!(prune(&file, owner, saved + 2, &HashSet::new(), seq).is_none());
        assert_eq!(read_snapshot(&file, owner).unwrap().chats.len(), 2);
        prune(&file, owner, saved + 2, &HashSet::from([FRIEND]), newer).unwrap();
        let after = read_snapshot(&file, owner).unwrap();
        assert_eq!(after.chats.len(), 1);
        assert_eq!(after.chats[0].0, FRIEND);
        assert_eq!(after.chats[0].1.len(), 1);
        assert!(prune(&file, owner, saved + 3, &HashSet::new(), newer).is_none());
        assert!(!file.exists());
        store(&file, &snapshot, newer).unwrap();
        assert!(prune(
            &file,
            owner,
            saved + LIFETIME + 1,
            &HashSet::from([FRIEND]),
            newer
        )
        .is_none());
        assert!(!file.exists());
    }
}
