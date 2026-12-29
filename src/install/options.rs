//! Local game settings only. Pass the result to Command::args, never raw_arg.
//! The launcher supplies language, client identity, credentials and lobby separately.

pub(crate) const MAX: usize = 256;
pub(crate) const TOO_LONG: &str = "В поле помещается до 256 символов";
const QUOTES: &str = "Проверьте кавычки в параметрах запуска";

enum Value {
    Switch,
    Number(u32, u32),
    Quality,
}

impl Value {
    fn valid(&self, value: &str) -> bool {
        match self {
            Self::Switch => false,
            Self::Number(min, max) => {
                value.bytes().all(|b| b.is_ascii_digit())
                    && value
                        .parse::<u32>()
                        .is_ok_and(|n| (*min..=*max).contains(&n))
            }
            // Even a game that re-splits its command line cannot see a new
            // switch, a console command or a path inside a quality name.
            Self::Quality => value
                .split([' ', '-', '_'])
                .all(|word| !word.is_empty() && word.chars().all(char::is_alphanumeric)),
        }
    }
}

fn take_value(input: &str) -> Result<(&str, &str), &'static str> {
    if let Some(quoted) = input.strip_prefix('"') {
        let (value, rest) = quoted.split_once('"').ok_or(QUOTES)?;
        if !rest.is_empty() && !rest.starts_with(' ') {
            return Err(QUOTES);
        }
        Ok((value, rest))
    } else {
        Ok(input.split_once(' ').unwrap_or((input, "")))
    }
}

struct Argument<'a> {
    group: &'static str,
    raw: &'a str,
    key: &'a str,
    value: Option<&'a str>,
    inline: bool,
}

// Aliases share a setting. Preserve the game's original spelling in argv.
fn option_spec(key: &str) -> Option<(&'static str, Value)> {
    use Value::*;
    Some(match key.to_ascii_lowercase().as_str() {
        "-windowed" | "-window" | "-sw" | "-fullscreen" | "-full" => ("mode", Switch),
        "-screen-fullscreen" => ("mode", Number(0, 1)),
        "-noborder" | "-borderless" | "-popupwindow" => ("border", Switch),
        "-dx11" | "-d3d11" | "-force-d3d11" | "-dx12" | "-d3d12" | "-force-d3d12" | "-vulkan"
        | "-force-vulkan" | "-opengl" | "-force-glcore" => ("renderer", Switch),
        "-vsync" | "-novsync" | "-no-vsync" => ("vsync", Switch),
        "-novid" | "-nostartupmovies" => ("intro", Switch),
        "-nojoy" => ("joystick", Switch),
        "-nosound" | "-noaudio" => ("sound", Switch),
        "-w" | "-width" | "-resx" | "-screen-width" => ("width", Number(1, 32768)),
        "-h" | "-height" | "-resy" | "-screen-height" => ("height", Number(1, 32768)),
        "-monitor" => ("monitor", Number(0, 63)),
        "-refresh" | "-refreshrate" | "-freq" => ("refresh", Number(1, 1000)),
        "+fps_max" | "-fps_max" | "-maxfps" | "-fpslimit" => ("fps", Number(0, 1000)),
        "+fps_max_ui" | "+fps_max_menu" => ("menu-fps", Number(0, 1000)),
        "+cl_showfps" => ("show-fps", Number(0, 5)),
        "-screen-quality" | "-quality" => ("quality", Quality),
        _ => return None,
    })
}

fn scan(text: &str) -> Result<Vec<Argument<'_>>, &'static str> {
    if text.chars().nth(MAX).is_some() {
        return Err(TOO_LONG);
    }
    if text.contains(char::is_control) || text.contains(['\u{2028}', '\u{2029}']) {
        return Err("Укажите параметры запуска одной строкой");
    }

    let mut args = Vec::<Argument>::new();
    let mut rest = text.trim_matches(' ');
    while !rest.is_empty() {
        let (key, tail) = rest.split_at(rest.find([' ', '=']).unwrap_or(rest.len()));
        let (setting, kind) =
            option_spec(key).ok_or("Неизвестный параметр. Примеры ввода — -novid, -dx12")?;
        if args.iter().any(|a| a.group == setting) {
            return Err(match setting {
                "mode" => "Выберите один режим окна",
                "renderer" => "Выберите один графический API, например -dx12",
                "fps" => "Укажите только один лимит FPS для игры",
                _ => "Уберите повторяющиеся или несовместимые параметры",
            });
        }

        let inline = tail.strip_prefix('=');
        let (value, after) = if matches!(kind, Value::Switch) {
            if inline.is_some() {
                return Err("Уберите знак = и значение после этого параметра");
            }
            (None, tail)
        } else {
            let (value, after) =
                take_value(inline.unwrap_or_else(|| tail.trim_start_matches(' ')))?;
            if !kind.valid(value) {
                return Err(match setting {
                    "fps" | "menu-fps" => "Лимит FPS должен быть целым числом от 0 до 1000",
                    "show-fps" => "Для +cl_showfps укажите число от 0 до 5",
                    "width" | "height" => "Размер в пикселях должен быть от 1 до 32 768",
                    "refresh" => "Частота обновления должна быть от 1 до 1000 Гц",
                    "monitor" => "Укажите номер монитора от 0 до 63",
                    "mode" => "Для -screen-fullscreen укажите 0 или 1",
                    _ => "Укажите уровень качества, например -quality \"Very High\"",
                });
            }
            (Some(value), after)
        };
        args.push(Argument {
            group: setting,
            raw: rest[..rest.len() - after.len()].trim_end_matches(' '),
            key,
            value,
            inline: inline.is_some(),
        });
        rest = after.trim_start_matches(' ');
    }
    Ok(args)
}

pub(crate) fn parse(text: &str) -> Result<Vec<String>, &'static str> {
    let mut args = Vec::new();
    for arg in scan(text)? {
        match arg.value {
            Some(value) if arg.inline => args.push(format!("{}={value}", arg.key)),
            Some(value) => args.extend([arg.key.to_owned(), value.to_owned()]),
            None => args.push(arg.key.to_owned()),
        }
    }
    Ok(args)
}

// Only drop complete, known defaults replaced by the validated profile.
// Publisher argv may also contain arbitrary game-specific syntax.
pub(super) fn publisher_defaults<'a>(args: &'a [String], extras: &[String]) -> Vec<&'a String> {
    fn spec(arg: &str) -> Option<(&'static str, Value, Option<&str>)> {
        let mut parts = arg.splitn(2, '=');
        let (group, kind) = option_spec(parts.next()?)?;
        Some((group, kind, parts.next()))
    }

    let selected: Vec<_> = extras
        .iter()
        .filter_map(|arg| spec(arg).map(|(group, _, _)| group))
        .collect();
    let mut defaults = Vec::new();
    let mut args = args.iter().peekable();
    while let Some(arg) = args.next() {
        if let Some((_, kind, inline)) = spec(arg).filter(|(group, _, _)| selected.contains(group))
        {
            match inline {
                None if matches!(kind, Value::Switch) => continue,
                Some(v) if kind.valid(v) => continue,
                None if args.next_if(|v| kind.valid(v)).is_some() => continue,
                _ => {}
            }
        }
        defaults.push(arg);
    }
    defaults
}

/// A preset replaces just the conflicting option. Keep the spelling, quotes
/// and argument boundaries of everything else, including inline values.
pub(super) fn toggle(text: &str, flag: &str) -> Result<String, &'static str> {
    let presets = scan(flag)?;
    let [preset] = presets.as_slice() else {
        return Err("Выберите один параметр");
    };
    let args = scan(text)?;
    let mut parts = args
        .iter()
        .filter(|a| a.group != preset.group)
        .map(|a| a.raw)
        .collect::<Vec<_>>();
    if !args.iter().any(|a| a.key.eq_ignore_ascii_case(flag)) {
        parts.push(flag);
    }
    let result = parts.join(" ");
    if result.chars().nth(MAX).is_some() {
        return Err(TOO_LONG);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_argv_boundaries_and_case() {
        assert!(parse("   ").unwrap().is_empty());
        assert_eq!(
            parse(" -novid  -windowed -noborder -w 1920 -h 1080 +fps_max 120 ").unwrap(),
            [
                "-novid",
                "-windowed",
                "-noborder",
                "-w",
                "1920",
                "-h",
                "1080",
                "+fps_max",
                "120"
            ]
        );
        assert_eq!(
            parse(r#"-dx12 -ResX=1280 -ResY=720 -screen-quality "Очень высокое""#).unwrap(),
            [
                "-dx12",
                "-ResX=1280",
                "-ResY=720",
                "-screen-quality",
                "Очень высокое"
            ]
        );
        assert_eq!(
            parse(r#"-quality="Very High" -screen-fullscreen 0"#).unwrap(),
            ["-quality=Very High", "-screen-fullscreen", "0"]
        );
    }

    #[test]
    fn game_arguments_keep_quoted_values_and_replace_only_the_preset_group() {
        let args = r#"-DX11 -quality="Very High" +fps_max 144 +fps_max_ui 60 +cl_showfps 1"#;
        let dx12 = toggle(args, "-dx12").unwrap();
        assert_eq!(
            parse(&dx12).unwrap(),
            [
                "-quality=Very High",
                "+fps_max",
                "144",
                "+fps_max_ui",
                "60",
                "+cl_showfps",
                "1",
                "-dx12"
            ]
        );
        assert_eq!(toggle(&dx12, "-DX12").unwrap(), &args[6..]);
        assert_eq!(
            toggle("-screen-fullscreen 1 -w=1920 -h=1080", "-windowed").unwrap(),
            "-w=1920 -h=1080 -windowed"
        );
        assert!(toggle("-quality \"High", "-novid").is_err());
        assert!(parse("+fps_max 0 +fps_max_ui 1000").is_ok());
        assert!(parse("+fps_max 1001").unwrap_err().contains("FPS"));
        assert!(parse("+cl_showfps 6").is_err());
    }

    #[test]
    fn rejects_foreign_commands_and_client_options() {
        for text in [
            r#"--cwd client_pc\root\bin\pc"#,
            "-insecure",
            "+exec autoexec.cfg",
            "+cl_showfps 1;quit",
            "+fps_max_menu 60 +connect example.org",
            "%command% -windowed",
            "cmd.exe /c start",
            "powershell",
            "-exec a.cfg",
            "+connect 127.0.0.1",
            "+connect_lobby 1234",
            "-novid +CoNnEcT_LoBbY 1234",
            "-auth_password=x",
            "-AUTH_LOGIN=unused",
            "-EpicPortal",
            "-epiclocale=ru",
            "-steam",
            "-steamid=1",
            "-login x",
            "-password x",
            "-language english",
            "-quality steam://run/1",
            "-quality https://example.org",
            "-quality ..\\a.bat",
            "-quality %command%",
            "-quality script.ps1",
            "-quality @file",
            r#"-quality "High -AUTH_TYPE=x""#,
            r#"-quality "High -EpicPortal""#,
            r#"-quality "High +connect 1""#,
            "-quality High;quit",
            "-windowed & echo",
        ] {
            assert!(parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn rejects_malformed_or_conflicting_settings() {
        for text in [
            "-novid\n-windowed",
            "-quality x\0y",
            "-w\t1",
            "-w",
            "-w=",
            "-w -h 720",
            "-w +10",
            "-w 0",
            "-h 99999999999",
            "-screen-fullscreen 2",
            "-windowed=1",
            "-quality \"\"",
            "-quality \"High",
            "-quality \"High\"Extra",
            "-quality Very High",
            "-windowed -fullscreen",
            "-DX11 -force-vulkan",
            "-w 1280 -ResX=1920",
            "-novid -NoVid",
            "-vsync -novsync",
        ] {
            assert!(parse(text).is_err(), "{text:?}");
        }
        let exact = format!("-quality {}", "Я".repeat(MAX - "-quality ".len()));
        assert!(parse(&exact).is_ok());
        assert!(parse(&(exact + "Я")).is_err());
    }
}
