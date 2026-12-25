use super::{library, native, Cx, D};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::windows::process::CommandExt,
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

fn release<'a>(data: &'a Value, current: &str) -> Option<(&'a str, &'a str, u64)> {
    let tag = data["tag_name"].as_str()?;
    if data["draft"] != false
        || data["prerelease"] != false
        || version(tag.strip_prefix('v')?)? <= version(current)?
    {
        return None;
    }
    let asset = data["assets"]
        .as_array()?
        .iter()
        .find(|a| a["name"] == ASSET && a["state"] == "uploaded")?;
    let hash = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    let size = asset["size"].as_u64()?;
    (hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && (1..=192 * 1024 * 1024).contains(&size))
    .then_some((tag, hash, size))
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
    if data["draft"] == false
        && data["prerelease"] == false
        && version(data["tag_name"].as_str()?.strip_prefix('v')?)?
            <= version(env!("CARGO_PKG_VERSION"))?
    {
        return Some(Check::Current);
    }
    let (tag, hash, size) = release(&data, env!("CARGO_PKG_VERSION"))?;
    let dir = library::data_path().join("updates");
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join(ASSET);
    let valid = |bytes: &[u8]| {
        bytes.len() as u64 == size
            && Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                == hash
    };
    // Keep a checked installer across restarts if a game was active.
    if !fs::read(&path).is_ok_and(|bytes| valid(&bytes)) {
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
        if !valid(&bytes) {
            return None;
        }
        let tmp = path.with_extension("part");
        fs::write(&tmp, bytes).ok()?;
        fs::rename(tmp, &path).ok()?;
    }
    let mut child = Command::new(path)
        .arg("--upgrade")
        .arg(std::process::id().to_string())
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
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
                    let Ok(idle) = weak.update(cx, |a, cx| {
                        use library::downloads::Phase;
                        let reason = if !a.rt.playing.is_empty()
                            || !a.rt.starting.is_empty()
                            || !a.rt.external_epic.is_empty()
                            || a.rt.steam_game != 0
                        {
                            Some("Игра запущена")
                        } else if a.rt.transfer_busy
                            || a.rt.transfers.iter().any(|t| {
                                matches!(
                                    t.phase,
                                    Phase::Downloading | Phase::Staging | Phase::Verifying
                                )
                            })
                        {
                            Some("Идёт загрузка игры")
                        } else if a.rt.loading {
                            Some("Обновляется библиотека")
                        } else if a.editing || a.popup != D::None || a.studio.rearrange {
                            Some("Завершите редактирование или закройте диалог")
                        } else {
                            None
                        };
                        let idle = reason.is_none();
                        let next = if let Some(reason) = reason {
                            State::Busy(tag.clone(), reason)
                        } else {
                            State::Ready(tag.clone())
                        };
                        if a.rt.updater.state != next {
                            native::log(&format!(
                                "DASH update {tag}: {}",
                                reason.unwrap_or("ready")
                            ));
                            a.rt.updater.activity();
                            a.rt.updater.state = next;
                            cx.notify();
                        }
                        idle && (commit || a.rt.updater.idle())
                    }) else {
                        return;
                    };
                    if !matches!(pending.try_wait(), Ok(None)) {
                        break;
                    }
                    if idle {
                        if pending
                            .stdin
                            .take()
                            .is_some_and(|mut pipe| pipe.write_all(&[1]).is_ok())
                        {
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
    assert!(release(&value, "0.3.9").is_some());
    assert!(release(&value, "0.3.10").is_none());
    assert!(release(&value, "0.4.0").is_none());
    value["prerelease"] = true.into();
    assert!(release(&value, "0.3.9").is_none());
    value["prerelease"] = false.into();
    value["tag_name"] = "v0.4.0-beta".into();
    assert!(release(&value, "0.3.9").is_none());
    value["tag_name"] = "v0.4.0".into();
    value["assets"][0]["digest"] = Value::Null;
    assert!(release(&value, "0.3.9").is_none());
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
