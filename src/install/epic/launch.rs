use super::{Duration, Instant, Result, NO_ENTRY, PATH_ERROR};
use crate::install::{options, play};
use std::{path::PathBuf, process::Command};

mod descriptor;
pub(super) use descriptor::{descriptor, install_manifest, remember};

pub(super) const TIMEOUT: &str = "Время ожидания запуска Epic Games истекло";

// Tokio's timeout can only interrupt at yield points. File reads and spawn
// also enforce the same absolute budget, including the trip back to the UI.
#[derive(Clone, Copy)]
pub(super) struct Deadline(pub(super) Instant);

impl Deadline {
    pub(super) fn start() -> Self {
        Self(Instant::now() + Duration::from_secs(60))
    }

    fn limit(self, start: Instant, ttl: Duration) -> Self {
        // Compare before adding an untrusted lifetime to avoid overflow.
        if ttl < self.0.saturating_duration_since(start) {
            Self(start + ttl)
        } else {
            self
        }
    }

    pub(super) fn for_session(self, expiry: Option<chrono::DateTime<chrono::Utc>>) -> Result<Self> {
        let Some(expiry) = expiry else {
            return Ok(self);
        };
        let start = Instant::now();
        let ttl = (expiry - chrono::Utc::now()).to_std().unwrap_or_default();
        if ttl.is_zero() {
            return Err("Сеанс Epic Games истёк. Повторите запуск");
        }
        Ok(self.limit(start, ttl))
    }

    pub(super) fn for_exchange(self, requested: Instant, seconds: i64) -> Self {
        // Count the response transit time against the code's lifetime.
        self.limit(requested, Duration::from_secs(seconds.max(0) as u64))
    }

    pub(super) fn check(self) -> Result<()> {
        (Instant::now() < self.0).then_some(()).ok_or(TIMEOUT)
    }
}

// Validate the profile data before asking Epic for a short-lived exchange code.
pub(super) struct Options {
    language: Option<String>,
    extras: Vec<String>,
}

impl Options {
    pub(super) fn parse(language: Option<String>, extras: &str) -> Result<Self> {
        if language
            .as_deref()
            .is_some_and(|s| play::epic_language(s).is_none())
        {
            return Err("Выберите язык запуска Epic Games из списка");
        }
        Ok(Self {
            language,
            extras: options::parse(extras)?,
        })
    }

    pub(super) fn command(
        self,
        (exe, root): (PathBuf, PathBuf),
        official: &str,
        app: &str,
        account: &str,
        name: Option<&str>,
        code: &str,
    ) -> Result<Command> {
        if code.is_empty() || code.contains(char::is_whitespace) || code.contains(['\0', '"']) {
            return Err("Пустой ответ Epic Games");
        }
        let (namespace, rest) = app.split_once(':').ok_or(PATH_ERROR)?;
        let (_, artifact) = rest.split_once(':').ok_or(PATH_ERROR)?;
        // Nested game executables look up adjacent resources relative to CWD.
        let work = exe
            .parent()
            .filter(|dir| dir.starts_with(&root))
            .ok_or(PATH_ERROR)?;
        let mut cmd = Command::new(&exe);
        cmd.current_dir(work)
            .envs(crate::native::steam_client::NO_OVERLAY_ENV.iter().copied());
        let (publisher, locale) = publisher_options(official)?;
        // Keep positional arguments after the option terminator. Appending
        // session switches there would turn them into positional data too.
        let end = publisher
            .iter()
            .position(|v| v == "--")
            .unwrap_or(publisher.len());
        if self.extras.is_empty() {
            cmd.args(&publisher[..end]);
        } else {
            cmd.args(options::publisher_defaults(&publisher[..end], &self.extras));
        }
        cmd.arg("-AUTH_LOGIN=unused")
            .arg(format!("-AUTH_PASSWORD={code}"))
            .arg("-AUTH_TYPE=exchangecode")
            .arg(format!("-epicapp={artifact}"))
            .arg("-epicenv=Prod")
            .arg("-EpicPortal")
            .arg(format!("-epicuserid={account}"))
            .arg(format!("-epicsandboxid={namespace}"));
        if let Some(name) = name {
            // Format `-epicusername="Name With Spaces"` using raw_arg on Windows
            // so Unreal Engine FParse::Value reads the value cleanly without
            // trailing/leading quotes around the switch itself.
            if name.contains(char::is_whitespace)
                && !name.contains(['"', '\0', '\r', '\n'])
                && !name.ends_with('\\')
            {
                use std::os::windows::process::CommandExt;
                cmd.raw_arg(format!("-epicusername=\"{name}\""));
            } else {
                cmd.arg(format!("-epicusername={name}"));
            }
        }
        let language = self.language.or(locale).unwrap_or_else(system_language);
        cmd.arg(format!("-epiclocale={language}"));
        cmd.args(self.extras).args(&publisher[end..]);
        Ok(cmd)
    }
}

// Some manifests use Windows-style switches, double dashes or a quoted
// assignment. Match the complete key so e.g. EpicDeploymentId survives.
fn session_arg(arg: &str) -> Option<(String, Option<&str>)> {
    let arg = arg.trim_start();
    let arg = arg
        .strip_prefix("--")
        .or_else(|| arg.strip_prefix(['-', '/']))?;
    let (key, inline) = arg
        .split_once(['=', ':'])
        .map_or((arg, None), |(key, value)| {
            (key.trim_end(), Some(value.trim()))
        });
    let key = key.to_ascii_lowercase();
    match key.as_str() {
        "auth_login" | "auth_password" | "auth_type" | "epicapp" | "epicenv" | "epicuserid"
        | "epicsandboxid" | "epicusername" | "epiclocale" | "epicportal" | "epicovt" => {
            Some((key, inline))
        }
        _ => None,
    }
}

// Never append a raw publisher command line before the session arguments.
// In particular, a dangling quote could take the login switches as its value.
fn publisher_options(line: &str) -> Result<(Vec<String>, Option<String>)> {
    let mut args = manifest_args(line)?.into_iter().peekable();
    let mut publisher = Vec::new();
    let mut locale = None;
    while let Some(arg) = args.next() {
        let Some((key, inline)) = session_arg(&arg) else {
            publisher.push(arg);
            continue;
        };
        if key == "epicportal"
            && inline.is_none()
            && !args.peek().is_some_and(|s| s.starts_with(['=', ':']))
        {
            continue;
        }
        // + and / are legal in a detached value. Don't swallow a following
        // /Epic... switch, as that could expose its value to the game.
        let detached = |v: &String| !v.starts_with('-') && session_arg(v).is_none();
        let value = match inline {
            Some(v) if !v.is_empty() => Some(v.to_owned()),
            _ => match args.next_if(detached) {
                Some(v) if v == "=" || v == ":" => args.next_if(detached),
                Some(v) if v.starts_with(['=', ':']) => Some(v[1..].to_owned()),
                v => v,
            },
        };
        if key == "epiclocale" && locale.is_none() {
            locale = value.filter(|v| valid_locale(v));
        }
    }
    Ok((publisher, locale))
}

fn valid_locale(s: &str) -> bool {
    let mut parts = s.split(['-', '_']);
    s.len() <= 32
        && parts.next().is_some_and(|v| {
            (2..=3).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_alphabetic())
        })
        && parts.all(|v| (1..=8).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_alphanumeric()))
}

fn locale_language(s: &str) -> String {
    if !valid_locale(s) {
        return "en".into();
    }
    let lower = s.to_ascii_lowercase().replace('_', "-");
    let parts: Vec<_> = lower.split('-').collect();
    match parts[0] {
        "es" if parts.get(1) == Some(&"es") => "es-ES",
        "pt" if parts.get(1) == Some(&"br") => "pt-BR",
        "zh" if parts
            .iter()
            .any(|v| matches!(*v, "tw" | "hk" | "mo" | "hant")) =>
        {
            "zh-Hant"
        }
        "zh" => "zh-CN",
        code => code,
    }
    .to_owned()
}

fn system_language() -> String {
    const LOCALE_NAME_MAX_LENGTH: usize = 85;
    let mut name = [0u16; LOCALE_NAME_MAX_LENGTH];
    // SAFETY: the length is the number of writable UTF-16 elements, including NUL.
    let len = unsafe {
        windows_sys::Win32::Globalization::GetUserDefaultLocaleName(
            name.as_mut_ptr(),
            name.len() as i32,
        )
    };
    if len <= 1 {
        return "en".into();
    }
    locale_language(&String::from_utf16_lossy(&name[..len as usize - 1]))
}

fn manifest_args(line: &str) -> Result<Vec<String>> {
    if line.is_empty() {
        return Ok(Vec::new());
    }
    if line.contains(['\r', '\n', '\0']) {
        return Err(NO_ENTRY);
    }
    use windows_sys::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};
    // Windows parses argv[0] specially. Supply and then discard a dummy name.
    let wide: Vec<_> = "game.exe "
        .encode_utf16()
        .chain(line.encode_utf16())
        .chain([0])
        .collect();
    let mut count = 0;
    // SAFETY: wide is NUL terminated. The system returns a single allocation
    // of count pointers to terminated strings, copied before LocalFree.
    unsafe {
        let argv = CommandLineToArgvW(wide.as_ptr(), &mut count);
        if argv.is_null() {
            return Err(NO_ENTRY);
        }
        let args = std::slice::from_raw_parts(argv, count as usize)
            .iter()
            .skip(1)
            .map(|&s| {
                windows_core::PCWSTR::from_raw(s)
                    .to_string()
                    .map_err(|_| NO_ENTRY)
            })
            .collect();
        LocalFree(argv.cast());
        args
    }
}

#[cfg(test)]
mod tests {
    use super::super::DownloadManifest;
    use super::*;
    use crate::install::Entry;
    use std::{fs, path::Path};

    #[test]
    fn epic_session_expiry_caps_the_launch_before_requesting_a_grant() {
        let deadline = Deadline::start();
        let now = chrono::Utc::now();
        assert!(deadline
            .for_session(Some(now - chrono::Duration::minutes(1)))
            .is_err());
        assert_eq!(deadline.for_session(None).unwrap().0, deadline.0);
        let short = deadline
            .for_session(Some(now + chrono::Duration::seconds(30)))
            .unwrap();
        assert!(short.0 < deadline.0);
        assert_eq!(short.for_exchange(Instant::now(), 300).0, short.0);
    }

    #[test]
    fn epic_exchange_expiry_starts_at_request_and_never_extends_the_launch() {
        let requested = Instant::now();
        let deadline = Deadline(requested + Duration::from_secs(45));
        assert_eq!(
            deadline.for_exchange(requested, 5).0,
            requested + Duration::from_secs(5)
        );
        for seconds in [0, -1, i64::MIN] {
            assert_eq!(
                deadline.for_exchange(requested, seconds).check(),
                Err(TIMEOUT)
            );
        }
        for seconds in [45, 300, i64::MAX] {
            assert_eq!(deadline.for_exchange(requested, seconds).0, deadline.0);
        }
    }

    fn fixture(root: &Path, official: &str, language: Option<&str>, extras: &str) -> Command {
        let manifest = DownloadManifest {
            app_name_string: "artifact".into(),
            launch_exe_string: r"Bin 64\Пример.exe".into(),
            launch_command: official.into(),
            ..Default::default()
        };
        fs::create_dir_all(root.join("Bin 64")).unwrap();
        fs::write(root.join(&manifest.launch_exe_string), b"inert fixture").unwrap();
        let entry = Entry {
            exe: manifest.launch_exe_string.clone(),
            args: manifest.launch_command.clone(),
            ..Default::default()
        };
        Options::parse(language.map(str::to_owned), extras)
            .unwrap()
            .command(
                entry.resolve(root).unwrap(),
                &manifest.launch_command,
                "sandbox:catalog:artifact",
                "fixture-id",
                Some("Игрок 1 & 2"),
                "fixture-only",
            )
            .unwrap()
    }

    fn args(cmd: &Command) -> Vec<&str> {
        cmd.get_args().map(|s| s.to_str().unwrap()).collect()
    }

    #[test]
    fn epic_command_keeps_manifest_session_working_dir_and_local_arguments() {
        let root = tempfile::tempdir().unwrap();
        let official = r#"-publisher -path="Данные игры""#;
        let cmd = fixture(
            root.path(),
            official,
            Some("ru"),
            r#"-windowed -ResX=1280 -screen-quality "Очень высокое""#,
        );
        assert_eq!(
            cmd.get_program(),
            root.path().join(r"Bin 64\Пример.exe").as_os_str()
        );
        for &(name, value) in crate::native::steam_client::NO_OVERLAY_ENV {
            assert!(cmd
                .get_envs()
                .any(|(key, v)| key == name && v == Some(value.as_ref())));
        }
        assert_eq!(
            cmd.get_current_dir(),
            Some(root.path().join("Bin 64").as_path())
        );
        assert_eq!(
            args(&cmd),
            [
                "-publisher",
                "-path=Данные игры",
                "-AUTH_LOGIN=unused",
                "-AUTH_PASSWORD=fixture-only",
                "-AUTH_TYPE=exchangecode",
                "-epicapp=artifact",
                "-epicenv=Prod",
                "-EpicPortal",
                "-epicuserid=fixture-id",
                "-epicsandboxid=sandbox",
                "-epicusername=\"Игрок 1 & 2\"",
                "-epiclocale=ru",
                "-windowed",
                "-ResX=1280",
                "-screen-quality",
                "Очень высокое",
            ]
        );
    }

    #[test]
    fn epic_locale_only_overrides_the_publishers_default_when_selected() {
        let root = tempfile::tempdir().unwrap();
        let plain = fixture(root.path(), "", None, "");
        assert!(args(&plain).contains(&format!("-epiclocale={}", system_language()).as_str()));
        let official = r#"-path="Game Files" "-EpicLocale=en" -keep"#;
        let default = fixture(root.path(), official, None, "");
        assert_eq!(&args(&default)[..2], ["-path=Game Files", "-keep"]);
        assert!(args(&default).contains(&"-epiclocale=en"));
        let split = fixture(
            root.path(),
            "-epiclocale en-US -keep -EpicLocale -other",
            Some("fr"),
            "",
        );
        assert_eq!(&args(&split)[..2], ["-keep", "-other"]);
        assert!(args(&split).contains(&"-epiclocale=fr"));
        let chosen = fixture(root.path(), official, Some("ru"), "");
        let args = args(&chosen);
        assert_eq!(&args[..2], ["-path=Game Files", "-keep"]);
        let locales: Vec<_> = args
            .iter()
            .copied()
            .filter(|s| s.to_ascii_lowercase().starts_with("-epiclocale"))
            .collect();
        assert_eq!(locales, ["-epiclocale=ru"]);
    }

    #[test]
    fn epic_profile_and_session_have_priority_over_publisher_defaults() {
        let root = tempfile::tempdir().unwrap();
        let cmd = fixture(
            root.path(),
            r#"-EPICAPP=foreign -EpicUserName "Other Person" -EpicPortal -epicuserid=other -auth_password stale -AUTH_LOGIN=test -AUTH_TYPE=none -epicsandboxid=s -epicenv=Dev -EpicLocale es-ES -EpicLocale=uk -flag "путь с пробелами" -epicdeploymentid=test"#,
            None,
            "",
        );
        let actual = args(&cmd);
        assert_eq!(
            &actual[..3],
            ["-flag", "путь с пробелами", "-epicdeploymentid=test"]
        );
        assert_eq!(
            &actual[3..],
            [
                "-AUTH_LOGIN=unused",
                "-AUTH_PASSWORD=fixture-only",
                "-AUTH_TYPE=exchangecode",
                "-epicapp=artifact",
                "-epicenv=Prod",
                "-EpicPortal",
                "-epicuserid=fixture-id",
                "-epicsandboxid=sandbox",
                "-epicusername=\"Игрок 1 & 2\"",
                "-epiclocale=es-ES",
            ]
        );
        assert!(publisher_options("bad\0args").is_err());
        let (args, language) =
            publisher_options(r#"-epiclocale="uk -EpicPortal" -flag "незакрытая кавычка"#).unwrap();
        assert_eq!(args, ["-flag", "незакрытая кавычка"]);
        assert!(language.is_none());
    }

    #[test]
    fn publisher_defaults_cannot_supply_a_stale_ownership_token_file() {
        let (args, _) = publisher_options(
            r#"-EpicOVT="C:\old account\old.ovt" /epicovt:other --EPICOVT stale.ovt -epicovtSuffix=ok -flag"#,
        )
        .unwrap();
        assert_eq!(args, ["-epicovtSuffix=ok", "-flag"]);
    }

    #[test]
    fn epic_manifest_aliases_cannot_override_selected_account() {
        let root = tempfile::tempdir().unwrap();
        let cmd = fixture(
            root.path(),
            r#"--EpicUserID=other /EpicSandboxId:foreign "-EpicUserName = other" /EpicPortal --EpicApp : wrong /EpicLocale:fr --EpicDeploymentId=test -EpicUserIdSuffix=ok"#,
            None,
            "",
        );
        let baseline = fixture(
            root.path(),
            "--EpicDeploymentId=test -EpicUserIdSuffix=ok",
            Some("fr"),
            "",
        );
        assert_eq!(args(&cmd), args(&baseline));
    }

    #[test]
    fn epic_profile_replaces_conflicting_manifest_options_by_group() {
        let root = tempfile::tempdir().unwrap();
        let official = r#"-windowed -D3D11 -ResX=1280 -h 720 -quality "Very High" +fps_max 60 +fps_max_ui 30 -publisher"#;
        let extras = "-fullscreen -dx12 -width 1920 -screen-quality=High -maxfps=120";
        let cmd = fixture(root.path(), official, Some("ru"), extras);
        let session = fixture(root.path(), "", Some("ru"), "");
        let mut expected = vec!["-h", "720", "+fps_max_ui", "30", "-publisher"];
        expected.extend(args(&session));
        expected.extend([
            "-fullscreen",
            "-dx12",
            "-width",
            "1920",
            "-screen-quality=High",
            "-maxfps=120",
        ]);
        assert_eq!(args(&cmd), expected);
        let defaults = fixture(root.path(), official, Some("ru"), "");
        assert!(args(&defaults).starts_with(&[
            "-windowed",
            "-D3D11",
            "-ResX=1280",
            "-h",
            "720",
            "-quality",
            "Very High",
            "+fps_max",
            "60",
            "+fps_max_ui",
            "30",
            "-publisher",
        ]));
    }

    #[test]
    fn epic_overrides_preserve_unknown_values_and_positional_arguments() {
        let root = tempfile::tempdir().unwrap();
        let cmd = fixture(
            root.path(),
            r#"-screen-fullscreen 1 -path="Путь к игре" -w auto -w=wide -windowedMode -w -other -- -fullscreen -w 640"#,
            Some("en"),
            "-windowed -ResX=1920",
        );
        let actual = args(&cmd);
        assert!(actual.starts_with(&[
            "-path=Путь к игре",
            "-w",
            "auto",
            "-w=wide",
            "-windowedMode",
            "-w",
            "-other",
        ]));
        assert!(actual.ends_with(&["-windowed", "-ResX=1920", "--", "-fullscreen", "-w", "640"]));
    }

    #[test]
    fn epic_session_and_local_options_precede_manifests_end_of_options() {
        let root = tempfile::tempdir().unwrap();
        let cmd = fixture(
            root.path(),
            r#"-publisher -- "путь с пробелами" -tail"#,
            Some("ru"),
            "-windowed",
        );
        let baseline = fixture(root.path(), "-publisher", Some("ru"), "-windowed");
        let mut expected = args(&baseline);
        expected.extend(["--", "путь с пробелами", "-tail"]);
        assert_eq!(args(&cmd), expected);
    }

    #[test]
    fn detached_publisher_session_values_never_reach_game_arguments() {
        for line in [
            "--EpicUserID /AUTH_PASSWORD stale -keep",
            "/AUTH_PASSWORD : +stale -keep",
            r#""--AUTH_PASSWORD = stale" -keep"#,
            "-AUTH_PASSWORD +stale -keep",
            "-AUTH_PASSWORD /stale -keep",
            "-AUTH_PASSWORD = +stale -keep",
            "-AUTH_PASSWORD= /stale -keep",
            "-AUTH_PASSWORD =/stale -keep",
            "-EpicPortal = false -keep",
        ] {
            let (params, locale) = publisher_options(line).unwrap();
            assert_eq!(params, ["-keep"]);
            assert!(locale.is_none());
        }
        for line in [
            "-epiclocale = ru -keep",
            "-epiclocale =ru -keep",
            "-epiclocale= ru -keep",
        ] {
            let (params, locale) = publisher_options(line).unwrap();
            assert_eq!(params, ["-keep"]);
            assert_eq!(locale.as_deref(), Some("ru"));
        }
    }

    #[test]
    fn windows_language_maps_region_variants_to_epic_locales() {
        for (locale, expected) in [
            ("ru-RU", "ru"),
            ("uk-UA", "uk"),
            ("es-ES", "es-ES"),
            ("es-MX", "es"),
            ("pt_BR", "pt-BR"),
            ("pt-PT", "pt"),
            ("zh-Hans-CN", "zh-CN"),
            ("zh-TW", "zh-Hant"),
            ("zh-Hant-HK", "zh-Hant"),
            ("pl-PL", "pl"),
            ("", "en"),
            ("bad -input", "en"),
        ] {
            assert_eq!(locale_language(locale), expected);
        }
    }

    #[test]
    fn epic_local_settings_cannot_replace_session_or_language() {
        for arg in [
            "-AUTH_PASSWORD=other",
            "-auth_type=other",
            "-EpicPortal",
            "-epicapp=other",
            "-epicuserid=other",
            "-epicsandboxid=other",
            "-EpicLocale=en",
        ] {
            assert!(Options::parse(Some("ru".into()), arg).is_err());
        }
        for language in ["", "unknown", "en -EpicPortal", "ru\n"] {
            assert!(Options::parse(Some(language.into()), "").is_err());
        }
    }
}
