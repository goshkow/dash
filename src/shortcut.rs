//! Desktop shortcuts authorize a single installed game in one DASH profile.
//! The shell and the second process receive only an opaque, random ticket.
use crate::{Cx, Launcher, Store, Target, D};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    path::PathBuf,
    time::{Duration, Instant},
};

mod shell;
mod storage;

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "Ярлык недоступен. Создайте его заново в свойствах игры.";
const CHANGED: &str = "Профиль или копия игры изменились. Проверьте выбор в свойствах игры.";
const UNAVAILABLE: &str = "Выберите установленную копию игры и аккаунт для запуска.";
const CREATED: &str = "Ярлык создан на рабочем столе.";
const UPDATED: &str = "Ярлык на рабочем столе обновлён.";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ticket(u128);

impl Ticket {
    fn new() -> Result<Self> {
        use ring::rand::{SecureRandom, SystemRandom};
        let mut bytes = [0; 16];
        SystemRandom::new().fill(&mut bytes).map_err(|_| INVALID)?;
        let value = u128::from_le_bytes(bytes);
        (value != 0).then_some(Self(value)).ok_or(INVALID)
    }

    fn arguments(self) -> String {
        format!("--play {:032x}", self.0)
    }

    pub(crate) fn words(self) -> (usize, isize) {
        (self.0 as usize, (self.0 >> 64) as isize)
    }

    pub(crate) fn from_words(lo: usize, hi: isize) -> Self {
        Self((lo as u128) | ((hi as usize as u128) << 64))
    }
}

pub(crate) fn argument(args: impl Iterator<Item = OsString>) -> std::io::Result<Option<Ticket>> {
    use std::io::ErrorKind::InvalidInput;
    let args: Vec<_> = args.collect();
    if !args.iter().any(|a| a == "--play") {
        return Ok(None);
    }
    let [flag, token] = &args[..] else {
        return Err(InvalidInput.into());
    };
    let token = token.to_str().ok_or(InvalidInput)?;
    if flag != "--play" || token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(InvalidInput.into());
    }
    let value = u128::from_str_radix(token, 16).map_err(|_| InvalidInput)?;
    if value == 0 {
        return Err(InvalidInput.into());
    }
    Ok(Some(Ticket(value)))
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Binding {
    profile: u64,
    uid: String,
    target: Target,
    owner: Option<String>,
}

impl Binding {
    fn capture(app: &Launcher, i: usize) -> Result<Self> {
        let game = app.games.get(i).ok_or(UNAVAILABLE)?;
        let source = game.sources.first().ok_or(UNAVAILABLE)?;
        if app.rt.loading
            || app.rt.profile_key != app.rt.selected_profile_key()
            || !app.visible(game)
            || !game.installed()
            || source.dir.as_os_str().is_empty()
            || app.needs_choice(i)
        {
            return Err(UNAVAILABLE);
        }
        let owner = if source.target.store() == Store::Local {
            None
        } else {
            // Never bind to a transient account picker or silently fall back to another login.
            let slot = app.rt.update_owner(&source.target).ok_or(UNAVAILABLE)?;
            if app.rt.preferred_owner(&source.target) != Some(slot) {
                return Err(UNAVAILABLE);
            }
            Some(app.rt.identity(slot).ok_or(UNAVAILABLE)?)
        };
        Ok(Self {
            profile: app.rt.profile_key,
            uid: game.uid.clone(),
            target: source.target.clone(),
            owner,
        })
    }

    fn resolve(&self, app: &Launcher) -> Result<usize> {
        let i = app
            .games
            .iter()
            .position(|g| g.uid == self.uid)
            .ok_or(CHANGED)?;
        if Self::capture(app, i)? != *self {
            return Err(CHANGED);
        }
        let game = &app.games[i];
        if app.game_in_use(game) || app.rt.starting.contains(&game.uid) {
            return Err("Игра уже запущена или запускается.");
        }
        // The normal Play button can also control a transfer. A shortcut never may.
        if app.transfer_for(game).is_some() || app.needs_repair(&game.sources[0]) {
            return Err("Сначала завершите загрузку или проверку файлов игры в DASH.");
        }
        Ok(i)
    }
}

struct Job {
    binding: Binding,
    title: String,
    icon: Option<PathBuf>,
    create: bool,
}

impl Job {
    fn capture(app: &Launcher, i: usize, create: bool) -> Result<Self> {
        let binding = Binding::capture(app, i)?;
        Ok(Self {
            binding,
            title: app.games[i].title.clone(),
            icon: crate::artwork::icon_path(app, i),
            create,
        })
    }
}

pub(crate) fn create(app: &mut Launcher, i: usize, cx: &mut Cx) {
    if app.demo || cfg!(any(test, feature = "previews")) {
        app.notice("Создание ярлыков доступно в обычном режиме DASH.");
        cx.notify();
        return;
    }
    let job = match Job::capture(app, i, true) {
        Ok(job) => job,
        Err(message) => {
            app.notice(message);
            cx.notify();
            return;
        }
    };
    let profile = job.binding.profile;
    let parent = app.popup;
    let result = storage::submit(job);
    cx.spawn(async move |weak, cx| {
        let message = result
            .recv()
            .await
            .unwrap_or(Err(INVALID))
            .unwrap_or_else(|e| e);
        let _ = weak.update(cx, |app, cx| {
            if app.rt.profile_key == profile
                && !app.changing_profile()
                && (app.popup == parent || app.popup == D::None)
            {
                app.notice(message);
                cx.notify();
            }
        });
    })
    .detach();
}

pub(crate) fn refresh(app: &Launcher, i: usize, _cx: &mut Cx) {
    if !app.demo && !cfg!(any(test, feature = "previews")) {
        if let Ok(job) = Job::capture(app, i, false) {
            drop(storage::submit(job));
        }
    }
}

pub(crate) struct Request {
    ticket: Ticket,
    received: Instant,
}

impl Request {
    pub(crate) fn new(ticket: Ticket) -> Self {
        Self {
            ticket,
            received: Instant::now(),
        }
    }
}

pub(crate) fn listen(requests: async_channel::Receiver<Request>, cx: &mut Cx) {
    if cfg!(any(test, feature = "previews")) {
        return;
    }
    cx.spawn(async move |weak, cx| {
        while let Ok(request) = requests.recv().await {
            let _ = weak.update(cx, |app, _| app.rt.background_games.cancel_close());
            let ticket = request.ticket;
            let permit = cx
                .background_executor()
                .spawn(async move { storage::lookup(ticket) })
                .await;
            loop {
                let waiting = weak.update(cx, |app, cx| {
                    // Trying the link immediately after creation can leave its success
                    // notice open. Never dismiss a different modal or a login prompt.
                    let success = app.popup == D::Notice
                        && matches!(app.rt.status.as_str(), CREATED | UPDATED);
                    if app.demo
                        || (app.popup != D::None && !success)
                        || app.rt.login.active()
                        || app.agreement.is_some()
                    {
                        return false;
                    }
                    if request.received.elapsed() > Duration::from_secs(20) {
                        app.notice("Библиотека ещё загружается. Повторите запуск из ярлыка.");
                    } else if app.rt.loading || app.changing_profile() {
                        return true;
                    } else if app.needs_welcome() {
                        return false;
                    } else if let Ok(binding) = &permit {
                        match binding.resolve(app) {
                            Ok(i) => {
                                app.popup = D::None;
                                app.execute(i, cx);
                            }
                            Err(message) => app.notice(message),
                        }
                    } else {
                        app.notice(INVALID);
                    }
                    cx.notify();
                    false
                });
                if !matches!(waiting, Ok(true)) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;

    #[test]
    fn play_accepts_only_one_nonzero_fixed_width_ticket() {
        let parse = |s: &str| argument(s.split_whitespace().map(OsString::from));
        assert!(parse("--measure").unwrap().is_none());
        let ticket = Ticket(0xf0123456789abcdef0123456789abcde);
        assert!(parse(&ticket.arguments()).unwrap() == Some(ticket));
        #[cfg(target_pointer_width = "64")]
        {
            let (lo, hi) = ticket.words();
            assert!(Ticket::from_words(lo, hi) == ticket);
        }
        for raw in [
            "--play",
            "--play 7",
            "--play 00000000000000000000000000000000",
            "--play +1234567890123456789012345678901",
            "--play C:\\Games\\game.exe",
            "--play steam://run/1",
            "--play 11111111111111111111111111111111 --flag",
            "--measure --play 11111111111111111111111111111111",
        ] {
            assert!(parse(raw).is_err());
        }
    }

    #[gpui::test]
    fn ticket_matches_live_profile_visible_game_and_exact_installed_copy(
        cx: &mut gpui::TestAppContext,
    ) {
        let launcher = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |a, _| {
            a.rt = Default::default();
            a.rt.loading = false;
            a.rt.profile_key = a.rt.selected_profile_key();
            let game = &mut a.games[0];
            game.owned = true;
            game.drive = 'D';
            game.sources = vec![crate::Launch {
                target: Target::File(r"D:\Games\Test\game.exe".into()),
                dir: r"D:\Games\Test".into(),
                bytes: 42,
            }];
            let binding = Binding::capture(a, 0).unwrap();
            assert_eq!(binding.resolve(a), Ok(0));
            a.rt.profile_key = a.rt.profile_key.wrapping_add(1);
            assert!(binding.resolve(a).is_err());
            a.rt.profile_key = binding.profile;
            a.rt.prefs.hidden.insert(binding.uid.clone());
            assert!(binding.resolve(a).is_err());
            a.rt.prefs.hidden.remove(&binding.uid);
            a.games[0].drive = '-';
            assert!(binding.resolve(a).is_err());
            a.games[0].drive = 'D';
            a.games[0].sources[0].target = Target::File(r"D:\Games\Test\other.exe".into());
            assert!(binding.resolve(a).is_err());
            a.games[0].sources[0].target = binding.target.clone();
            a.rt.starting.insert(binding.uid.clone());
            assert!(binding.resolve(a).is_err());
        });
    }
}
