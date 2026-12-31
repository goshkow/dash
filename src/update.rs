use super::{library, native, Cx, Launcher, D};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

const ASSET: &str = "DASH-Setup-x64.exe";

fn version(s: &str) -> Option<[u32; 3]> {
    let mut fields = s.split('.');
    let mut result = [0; 3];
    for n in &mut result {
        let field = fields.next()?;
        if !field.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *n = field.parse().ok()?;
    }
    fields.next().is_none().then_some(result)
}

#[derive(Debug, PartialEq)]
enum Release<'a> {
    Current,
    Installer(&'a str, [u8; 32], u64),
}

fn release<'a>(data: &'a Value, current: &str) -> Option<Release<'a>> {
    let tag = data["tag_name"].as_str()?;
    if data["draft"] != false || data["prerelease"] != false {
        return None;
    }
    if version(tag.strip_prefix('v')?)? <= version(current)? {
        return Some(Release::Current);
    }
    let asset = data["assets"]
        .as_array()?
        .iter()
        .find(|a| a["name"] == ASSET && a["state"] == "uploaded")?;
    let hash = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    let size = asset["size"].as_u64()?;
    if !(1..=native::MAX_INSTALLER_BYTES as u64).contains(&size)
        || hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let mut digest = [0; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hash[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(Release::Installer(tag, digest, size))
}

// Keep the verified file open without write or delete sharing until spawn.
// Check the length first and stream the digest even for a large cached setup.
fn verified_installer(path: &Path, hash: [u8; 32], size: u64) -> Option<fs::File> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
    let mut file = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() || info.len() != size {
        return None;
    }
    let mut digest = Sha256::new();
    let mut buf = [0; 65536];
    let mut remaining = size;
    while remaining > 0 {
        let n = remaining.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n]).ok()?;
        digest.update(&buf[..n]);
        remaining -= n as u64;
    }
    (<[u8; 32]>::from(digest.finalize()) == hash).then_some(file)
}

#[derive(Default, Clone, Debug, PartialEq)]
pub enum State {
    #[default]
    Off,
    Checking,
    Current,
    Downloading(String, u8),
    Verifying(String),
    Ready(String),
    Busy(String, &'static str),
    Failed,
}
#[derive(Default)]
pub struct Updater {
    pub state: State,
    last_input: Option<std::time::Instant>,
    wake: Option<async_channel::Sender<()>>,
}
impl Updater {
    pub fn activity(&mut self) {
        self.last_input = Some(std::time::Instant::now());
    }
    fn idle(&self) -> bool {
        self.last_input
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(30))
    }
    pub fn request(&mut self) {
        if self.action().is_some() {
            if let Some(tx) = &self.wake {
                if tx.try_send(()).is_ok() && !matches!(self.state, State::Ready(_)) {
                    self.state = State::Checking;
                }
            }
        }
    }
    pub fn action(&self) -> Option<&'static str> {
        match self.state {
            State::Current => Some("Проверить"),
            State::Failed => Some("Повторить"),
            State::Ready(_) => Some("Перезапустить"),
            _ => None,
        }
    }
    pub fn badge(&self) -> Option<String> {
        match self.state {
            State::Downloading(_, p) => Some(format!("DASH · {p}%")),
            State::Verifying(_) => Some("Проверка…".into()),
            State::Ready(_) => Some("Обновить DASH".into()),
            State::Busy(..) => Some("DASH · Ожидание".into()),
            State::Failed => Some("Сбой обновления".into()),
            _ => None,
        }
    }
    pub fn label(&self) -> String {
        match &self.state {
            State::Off => String::new(),
            State::Current => format!(
                "DASH {} · Установлена последняя версия",
                env!("CARGO_PKG_VERSION")
            ),
            State::Checking => "DASH · Проверяем обновления…".into(),
            State::Downloading(v, p) => format!("DASH {v} · Скачивание · {p}%"),
            State::Verifying(v) => format!("DASH {v} · Проверка установщика…"),
            State::Ready(v) => format!("DASH {v} · Перезапуск после 30 с без действий в DASH"),
            State::Busy(v, reason) => format!("DASH {v} · {reason}"),
            State::Failed => "DASH · Не удалось обновить приложение".into(),
        }
    }
}
enum Check {
    Current,
    Prepared(String, Child),
}
fn prepare(events: async_channel::Sender<State>) -> Option<Check> {
    let data: Value = serde_json::from_slice(&native::fetch(
        "api.github.com",
        "/repos/goshkow/dash/releases/latest",
        false,
    )?)
    .ok()?;
    let Release::Installer(tag, hash, size) = release(&data, env!("CARGO_PKG_VERSION"))? else {
        return Some(Check::Current);
    };
    let dir = library::data_path().join("updates");
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join(ASSET);
    // Keep a checked installer across restarts if a game was active.
    let verified = verified_installer(&path, hash, size).or_else(|| {
        let mut last = 0;
        let _ = events.try_send(State::Downloading(tag.into(), 0));
        let bytes = native::fetch_progress(
            "github.com",
            &format!("/goshkow/dash/releases/download/{tag}/{ASSET}"),
            false,
            None,
            |n| {
                let p = ((n as u64 * 100 / size).min(100)) as u8;
                if p != last {
                    last = p;
                    let _ = events.try_send(State::Downloading(tag.into(), p));
                }
            },
        )?;
        let _ = events.try_send(State::Verifying(tag.into()));
        if bytes.len() as u64 != size || <[u8; 32]>::from(Sha256::digest(&bytes)) != hash {
            return None;
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&dir).ok()?;
        tmp.write_all(&bytes).ok()?;
        drop(tmp.persist(&path).ok()?);
        verified_installer(&path, hash, size)
    })?;
    let mut child = Command::new(&path)
        .arg("--upgrade")
        .arg(std::process::id().to_string())
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    drop(verified);
    let mut ready = [0];
    child.stdout.take()?.read_exact(&mut ready).ok()?;
    (ready == [1]).then_some(Check::Prepared(tag.into(), child))
}

async fn wait(rx: &async_channel::Receiver<()>, cx: &gpui::AsyncApp, seconds: u64) -> Option<bool> {
    use std::future::{poll_fn, Future};
    let mut timer = std::pin::pin!(cx.background_executor().timer(Duration::from_secs(seconds)));
    let mut event = std::pin::pin!(rx.recv());
    poll_fn(|ctx| {
        if let std::task::Poll::Ready(result) = event.as_mut().poll(ctx) {
            std::task::Poll::Ready(result.ok().map(|_| true))
        } else {
            timer.as_mut().poll(ctx).map(|_| Some(false))
        }
    })
    .await
}

fn restart_blocker(a: &Launcher, cx: &gpui::App) -> Option<&'static str> {
    use library::downloads::Phase;
    if a.rt.background_games.closing() {
        Some("DASH завершает работу")
    } else if !a.rt.playing.is_empty()
        || !a.rt.starting.is_empty()
        || !a.rt.external_games.is_empty()
        || a.rt.steam_game != 0
        || a.rt.background_games.active()
    {
        Some("Игра запущена")
    } else if a.overlay_steam_call(cx).is_some() {
        Some("Идёт голосовой звонок Steam")
    } else if a.rt.login.active() {
        Some("Завершите вход в аккаунт")
    } else if a.agreement.is_some() {
        // The agreement reader owns its pending launch or install separately
        // from the normal popup. Reading a long document can look like idle.
        Some("Открыто соглашение игры")
    } else if a.rt.steam_bootstrapping || a.rt.installs.steam_component_active {
        Some("Обновляются компоненты Steam")
    } else if a.rt.transfers.iter().any(|t| {
        matches!(
            t.phase,
            Phase::Downloading | Phase::Staging | Phase::Verifying
        )
    }) {
        Some("Идёт загрузка игры")
    } else if a.rt.cloud.copying.is_some() {
        Some("Работа с облачными сохранениями")
    } else if a.rt.background_games.writes_pending() {
        Some("Идёт запись файлов")
    } else if a.rt.loading {
        Some("Обновляется библиотека")
    } else if a.rt.messenger.has_unsent_messages(cx) || a.has_couch_drafts() {
        Some("Есть неотправленные сообщения")
    } else if a.editing || a.popup != D::None || a.studio.rearrange || a.editor_open() {
        Some("Завершите редактирование или закройте диалог")
    } else {
        None
    }
}

impl Updater {
    // A click is valid only for the same uninterrupted Ready state.
    fn can_restart(&mut self, tag: &str, reason: Option<&'static str>, clicked: bool) -> bool {
        let next = match reason {
            Some(reason) => State::Busy(tag.into(), reason),
            None => State::Ready(tag.into()),
        };
        if self.state != next {
            self.activity();
            self.state = next;
            return false;
        }
        reason.is_none() && (clicked || self.idle())
    }
}

pub fn watch(cx: &mut Cx) -> Updater {
    let (wake, rx) = async_channel::bounded(1);
    cx.spawn(async move |weak, cx| loop {
        let (events, progress) = async_channel::unbounded();
        let job = cx
            .background_executor()
            .spawn(async move { prepare(events) });
        while let Ok(state) = progress.recv().await {
            if weak
                .update(cx, |a, cx| {
                    a.rt.updater.state = state;
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
        }
        let state = match job.await {
            Some(Check::Current) => State::Current,
            Some(Check::Prepared(tag, mut pending)) => {
                let mut commit = false;
                loop {
                    if !matches!(pending.try_wait(), Ok(None)) {
                        break;
                    }
                    let Ok(sent) = weak.update(cx, |a, cx| {
                        let reason = restart_blocker(a, cx);
                        let previous = a.rt.updater.state.clone();
                        let ready = a.rt.updater.can_restart(&tag, reason, commit);
                        if a.rt.updater.state != previous {
                            native::log(&format!(
                                "DASH update {tag}: {}",
                                reason.unwrap_or("ready")
                            ));
                            cx.notify();
                        }
                        // Commit on this same UI turn, before another action can start.
                        ready.then(|| {
                            pending
                                .stdin
                                .take()
                                .is_some_and(|mut pipe| pipe.write_all(&[1]).is_ok())
                        })
                    }) else {
                        return;
                    };
                    if let Some(sent) = sent {
                        if sent {
                            cx.update(|app| app.quit());
                            return;
                        }
                        break;
                    }
                    let Some(clicked) = wait(&rx, cx, 5).await else {
                        return;
                    };
                    commit = clicked;
                }
                State::Failed
            }
            None => State::Failed,
        };
        let failed = state == State::Failed;
        if failed {
            native::log("DASH update check or preparation failed");
        }
        if weak
            .update(cx, |a, cx| {
                a.rt.updater.state = state;
                cx.notify();
            })
            .is_err()
        {
            return;
        }
        if wait(&rx, cx, if failed { 300 } else { 4 * 3600 })
            .await
            .is_none()
        {
            return;
        }
        if weak
            .update(cx, |a, cx| {
                a.rt.updater.state = State::Checking;
                cx.notify();
            })
            .is_err()
        {
            return;
        }
    })
    .detach();
    Updater {
        state: State::Checking,
        wake: Some(wake),
        last_input: None,
    }
}

#[test]
fn selects_only_newer_stable_verified_installers() {
    let mut value = serde_json::json!({"tag_name":"v0.3.10","draft":false,"prerelease":false,
        "assets":[{"name":ASSET,"digest":format!("sha256:{}","a".repeat(64)),"state":"uploaded","size":100}]});
    assert_eq!(
        release(&value, "0.3.9"),
        Some(Release::Installer("v0.3.10", [0xaa; 32], 100))
    );
    assert_eq!(release(&value, "0.3.10"), Some(Release::Current));
    assert_eq!(release(&value, "0.4.0"), Some(Release::Current));
    value["assets"][0]["digest"] = format!("sha256:{}", "A".repeat(64)).into();
    value["assets"][0]["size"] = native::MAX_INSTALLER_BYTES.into();
    assert_eq!(
        release(&value, "0.3.9"),
        Some(Release::Installer(
            "v0.3.10",
            [0xaa; 32],
            native::MAX_INSTALLER_BYTES as u64
        ))
    );
    for size in [0, native::MAX_INSTALLER_BYTES + 1] {
        value["assets"][0]["size"] = size.into();
        assert!(release(&value, "0.3.9").is_none());
    }
    value["assets"][0]["size"] = 100.into();
    value["prerelease"] = true.into();
    assert!(release(&value, "0.3.9").is_none());
    value["prerelease"] = false.into();
    value["tag_name"] = "v0.4.0-beta".into();
    assert!(release(&value, "0.3.9").is_none());
    value["tag_name"] = "v0.4.0".into();
    value["assets"][0]["digest"] = format!("sha256:{}", "+1".repeat(32)).into();
    assert!(release(&value, "0.3.9").is_none());
    value["assets"][0]["digest"] = Value::Null;
    assert!(release(&value, "0.3.9").is_none());
}

#[test]
fn cached_installer_requires_exact_bytes_and_stays_locked_until_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(ASSET);
    let data = vec![42u8; 65537];
    let hash = Sha256::digest(&data).into();
    let size = data.len() as u64;
    fs::write(&path, data).unwrap();
    assert!(verified_installer(&path, hash, size - 1).is_none());
    assert!(verified_installer(&path, [0; 32], size).is_none());
    let checked = verified_installer(&path, hash, size).unwrap();
    assert!(fs::write(&path, b"changed").is_err());
    assert!(fs::remove_file(&path).is_err());
    drop(checked);
    fs::remove_file(&path).unwrap();
}

#[test]
fn update_actions_follow_status() {
    let (wake, rx) = async_channel::bounded(1);
    let mut u = Updater {
        state: State::Current,
        wake: Some(wake),
        last_input: None,
    };
    u.activity();
    assert!(!u.idle());
    u.last_input = Some(std::time::Instant::now() - Duration::from_secs(31));
    assert!(u.idle());
    u.request();
    assert_eq!(u.state, State::Checking);
    assert!(rx.try_recv().is_ok());
    u.state = State::Downloading("v1.0.0".into(), 51);
    assert!(u.badge().unwrap().contains("51%"));
    u.request();
    assert!(rx.try_recv().is_err());
    u.state = State::Busy("v1.0.0".into(), "Игра запущена");
    assert!(u.action().is_none());
    u.state = State::Ready("v1.0.0".into());
    u.request();
    assert!(rx.try_recv().is_ok());
}

#[test]
fn restart_waits_for_an_uninterrupted_idle_period_after_a_call() {
    let tag = "v2.0.1";
    let call = Some("Идёт голосовой звонок Steam");
    let idle = || Some(std::time::Instant::now() - Duration::from_secs(31));
    let mut u = Updater::default();
    assert!(!u.can_restart(tag, None, false));
    u.last_input = idle();
    // A call starting after Ready also vetoes a queued manual restart.
    assert!(!u.can_restart(tag, call, true));
    assert!(u.label().contains("звонок Steam"));
    assert!(u.action().is_none());
    u.last_input = idle();
    assert!(!u.can_restart(tag, call, false));
    assert!(!u.can_restart(tag, None, true));
    assert!(!u.idle());
    assert!(!u.can_restart(tag, None, false));
    assert!(u.can_restart(tag, None, true));
    u.last_input = idle();
    assert!(u.can_restart(tag, None, false));
}

#[cfg(all(test, feature = "previews"))]
#[gpui::test]
fn restart_checks_live_activity_even_without_a_popup(cx: &mut gpui::TestAppContext) {
    use crate::{cloud::CopyJob, runtime::Runtime, Store, Target};
    use gpui::AppContext;
    use library::downloads::{Phase, Transfer};

    let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
    owner.update(cx, |a, cx| {
        a.rt = Runtime::preview();
        a.rt.contacts[0].store = Store::Steam;
        a.rt.contacts[0].id = 41;
        assert_eq!(restart_blocker(a, cx), None);
        a.agreement = Some(crate::agreements::example_dialog());
        assert_eq!(restart_blocker(a, cx), Some("Открыто соглашение игры"));
        a.agreement = None;
        assert_eq!(restart_blocker(a, cx), None);
        let uid = a.games[0].uid.clone();
        let token = a.preview_incoming(0);
        a.connect_overlay_call(a.peer(0), &uid, Some(token), cx)
            .unwrap();
        assert_eq!(restart_blocker(a, cx), Some("Идёт голосовой звонок Steam"));
        a.end_voice_on_quit(cx);
        assert_eq!(restart_blocker(a, cx), None);

        a.rt.login.started(1, false);
        assert!(restart_blocker(a, cx).is_some());
        a.rt.login.epic(2);
        assert!(restart_blocker(a, cx).is_some());
        a.rt.login = Default::default();
        a.rt.steam_game = 42;
        assert_eq!(restart_blocker(a, cx), Some("Игра запущена"));
        a.rt.steam_game = 0;
        a.rt.steam_bootstrapping = true;
        assert_eq!(restart_blocker(a, cx), Some("Обновляются компоненты Steam"));
        a.rt.steam_bootstrapping = false;
        assert_eq!(restart_blocker(a, cx), None);
        let mut component = Transfer::pending(Target::Steam(228980), String::new(), None);
        component.phase = Phase::Downloading;
        let mut rows = vec![component];
        a.rt.installs.merge(&mut rows);
        assert!(rows.is_empty() && a.rt.transfers.is_empty());
        assert_eq!(restart_blocker(a, cx), Some("Обновляются компоненты Steam"));
        a.rt.installs.merge(&mut rows);
        assert_eq!(restart_blocker(a, cx), None);
        a.rt.transfers
            .push(Transfer::pending(Target::Steam(42), String::new(), None));
        for phase in [Phase::Downloading, Phase::Verifying, Phase::Staging] {
            a.rt.transfers[0].phase = phase;
            assert!(restart_blocker(a, cx).is_some());
        }
        a.rt.transfers[0].phase = Phase::Paused;
        for job in [
            CopyJob::File(0),
            CopyJob::Archive,
            CopyJob::Compare(0),
            CopyJob::Restore(0),
        ] {
            a.rt.cloud.copying = Some(job);
            assert_eq!(restart_blocker(a, cx), Some("Работа с облачными сохранениями"));
        }
        a.rt.cloud.copying = None;
        assert_eq!(restart_blocker(a, cx), None);
        let write = a.rt.background_games.begin_write();
        assert_eq!(restart_blocker(a, cx), Some("Идёт запись файлов"));
        drop(write);
        assert_eq!(restart_blocker(a, cx), None);
    });
}
