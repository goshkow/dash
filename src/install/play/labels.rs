use super::{Entry, LaunchEntry, Path};

fn clean(text: &str) -> String {
    text.trim()
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(92)
        .collect()
}

// Only recognize whole switches. A quoted path or option value containing
// "-dx12" is not a renderer selection. Never copy argument text into the UI.
fn switches(args: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    args.split(move |c: char| {
        if c == '"' {
            quoted = !quoted;
        }
        !quoted && matches!(c, ' ' | '\t')
    })
    .filter_map(|word| {
        let word = word
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(word);
        word.strip_prefix("--")
            .or_else(|| word.strip_prefix('-'))
            .or_else(|| word.strip_prefix('/'))
    })
}

pub(super) fn variant(row: &LaunchEntry, entry: &Entry) -> String {
    let mut name = clean(row.description.as_deref().unwrap_or_default());
    if name.trim().is_empty()
        || name.trim().starts_with(['#', '-', '+', '/'])
        || name.trim() == entry.args.trim()
    {
        name = clean(
            Path::new(&entry.exe)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default(),
        );
    }
    let title = if name.trim().is_empty() {
        "Игра"
    } else {
        name.trim()
    };
    let normalized = title.to_lowercase().replace([' ', '-'], "");
    let mut parts = Vec::new();
    let mut add = |label: &'static str, aliases: &[&str]| {
        if !parts.contains(&label) && !aliases.iter().any(|alias| normalized.contains(*alias)) {
            parts.push(label);
        }
    };
    let mut arch = row.osarch.as_deref().map(str::trim).unwrap_or_default();
    for arg in switches(&entry.args) {
        match arg.to_ascii_lowercase().as_str() {
            "dx11" | "directx11" | "d3d11" | "force-d3d11" => {
                add("DirectX 11", &["directx11", "dx11", "d3d11"])
            }
            "dx12" | "directx12" | "d3d12" | "force-d3d12" => {
                add("DirectX 12", &["directx12", "dx12", "d3d12"])
            }
            "opengl" | "gl" | "force-glcore" | "force-opengl" => add("OpenGL", &["opengl"]),
            "vulkan" | "force-vulkan" => add("Vulkan", &["vulkan"]),
            "safe" | "safe-mode" | "safemode" => {
                add("Безопасный режим", &["безопасныйрежим", "safemode"])
            }
            "32bit" | "32-bit" | "x86" if arch.is_empty() => arch = "32",
            "64bit" | "64-bit" | "x64" if arch.is_empty() => arch = "64",
            _ => {}
        }
    }
    match arch {
        "32" => add("32 бит", &["32бит", "32bit", "x86"]),
        "64" => add("64 бит", &["64бит", "64bit", "x64"]),
        _ => {}
    }
    // Both pickers truncate on the right. Keep distinguishing details visible.
    parts.push(title);
    parts.join("  ·  ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::play::{selected, variants};

    fn row(args: &str, description: Option<&str>, arch: Option<&str>) -> LaunchEntry {
        LaunchEntry {
            executable: "game.exe".into(),
            arguments: Some(args.into()),
            description: description.map(str::to_owned),
            osarch: arch.map(str::to_owned),
            ..Default::default()
        }
    }

    #[test]
    fn same_executable_has_readable_modes_without_changing_the_selection() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("game.exe"), "fixture").unwrap();
        let mut rows = vec![
            row("-DX11", Some("Играть"), None),
            row("-force-d3d12", Some("Играть"), None),
            row("--OpenGL", None, None),
            row(
                r#""-Vulkan" -auth=secret"#,
                Some("#Untranslated"),
                Some("64"),
            ),
            row("/safe", Some(" \u{202e} "), Some("32")),
            row("-DX11", Some("Повтор"), None),
        ];
        let choices = variants(&rows, dir.path(), None);
        assert_eq!(
            choices
                .iter()
                .map(|(_, label)| label.as_str())
                .collect::<Vec<_>>(),
            [
                "1. DirectX 11  ·  Играть",
                "2. DirectX 12  ·  Играть",
                "3. OpenGL  ·  game",
                "4. Vulkan  ·  64 бит  ·  game",
                "5. Безопасный режим  ·  32 бит  ·  game",
            ]
        );
        rows[3].description = Some("Новый заголовок".into());
        rows.reverse();
        assert_eq!(
            selected(&rows, dir.path(), None, &choices[3].0)
                .unwrap()
                .args,
            r#""-Vulkan" -auth=secret"#
        );
    }

    #[test]
    fn labels_do_not_repeat_details_or_infer_modes_from_unrelated_values() {
        for (args, title, arch, expected) in [
            (
                "-d3d12 -dx12",
                "Игра (DirectX 12, 64-bit)",
                Some("64"),
                "Игра (DirectX 12, 64-bit)",
            ),
            (
                "-vulkan -force-vulkan -x64",
                "Игра",
                None,
                "Vulkan  ·  64 бит  ·  Игра",
            ),
            (
                "-x86 -safemode",
                "Безопасный режим",
                None,
                "32 бит  ·  Безопасный режим",
            ),
            (
                r#"-key "some -vulkan text" -dx11debug -safe=0"#,
                "Игра",
                None,
                "Игра",
            ),
            ("-auth=secret", "-auth=secret", None, "game"),
        ] {
            let row = row(args, Some(title), arch);
            let entry = Entry {
                exe: row.executable.clone(),
                args: args.into(),
                working: String::new(),
            };
            assert_eq!(variant(&row, &entry), expected);
        }
    }
}
