//! Select a Windows-registered application, never a command from a manifest.
use super::{ordinary, ordinary_dir, ordinary_file, Component, Path, PathBuf};
use std::{fs, io::Read};

pub(super) const MINECRAFT_LAUNCHER: &str = "Microsoft.4297127D64EC6_8wekyb3d8bbwe!Minecraft";

// Exact Windows registrations also identify these games when WindowsApps
// is protected or redirected and the on-disk markers cannot be inspected.
const STORE_TITLES: &[(&str, &str)] = &[
    (
        "Microsoft.MinecraftUWP_8wekyb3d8bbwe!Game",
        "Minecraft for Windows",
    ),
    (
        "Microsoft.MinecraftUWP_8wekyb3d8bbwe!App",
        "Minecraft for Windows",
    ),
    (MINECRAFT_LAUNCHER, "Minecraft Launcher"),
    (
        "Microsoft.MicrosoftSolitaireCollection_8wekyb3d8bbwe!App",
        "Solitaire & Casual Games",
    ),
];

pub(super) fn known_title(aumid: &str) -> Option<&'static str> {
    STORE_TITLES
        .iter()
        .find_map(|&(id, title)| id.eq_ignore_ascii_case(aumid).then_some(title))
}

pub(super) fn known_family(family: &str) -> bool {
    STORE_TITLES
        .iter()
        .any(|&(id, _)| application(family, id).is_some())
}

fn registered_slot(family: &str, ids: &[String]) -> Option<usize> {
    let mut matching = ids
        .iter()
        .enumerate()
        .filter(|(_, app)| application(family, app).is_some() && known_title(app).is_some());
    let (slot, _) = matching.next()?;
    matching.next().is_none().then_some(slot)
}

fn implicit_slot(family: &str, ids: &[String]) -> Option<usize> {
    if known_family(family) {
        return registered_slot(family, ids);
    }
    let [only] = ids else { return None };
    application(family, only).map(|_| 0)
}

pub(super) fn registered(
    root: &Path,
    family: &str,
    ids: &[String],
    artwork: bool,
) -> Option<(usize, Option<PathBuf>)> {
    let slot = registered_slot(family, ids)?;
    let cover = if artwork && super::local_dir(root) {
        uwp_art(root, application(family, &ids[slot])?, false)
    } else {
        None
    };
    Some((slot, cover))
}

pub(super) fn application<'a>(family: &str, aumid: &'a str) -> Option<&'a str> {
    let (package, app) = aumid.split_once('!')?;
    (!family.is_empty()
        && package.eq_ignore_ascii_case(family)
        && !app.is_empty()
        && app.len() <= 64
        && app.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'))
    .then_some(app)
}

pub(super) fn metadata(path: &Path) -> Option<String> {
    const LIMIT: u64 = 1024 * 1024;
    if !ordinary_file(path) {
        return None;
    }
    let mut body = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut body)
        .ok()?;
    if body.len() as u64 > LIMIT {
        return None;
    }
    if let Some(raw) = body.strip_prefix(&[0xff, 0xfe]) {
        let words = raw.chunks_exact(2);
        if !words.remainder().is_empty() {
            return None;
        }
        return String::from_utf16(
            &words
                .map(|s| u16::from_le_bytes([s[0], s[1]]))
                .collect::<Vec<_>>(),
        )
        .ok();
    }
    String::from_utf8(body).ok()
}

// Each image component stays below the validated package root. UWP resource
// variants may exist on disk even when the unqualified PNG is absent.
fn image(root: &Path, name: &str) -> Option<PathBuf> {
    image_variant(root, name, false)
}

fn image_variant(root: &Path, name: &str, icon: bool) -> Option<PathBuf> {
    let rel = Path::new(name);
    if !rel.extension()?.eq_ignore_ascii_case("png") {
        return None;
    }
    let mut dir = root.to_path_buf();
    for part in rel.parent()?.components() {
        let Component::Normal(folder) = part else {
            return None;
        };
        let folder = folder.to_str()?;
        if folder.contains(':') || folder.ends_with(['.', ' ']) {
            return None;
        }
        dir.push(folder);
        if !ordinary_dir(&dir) {
            return None;
        }
    }
    let stem = rel.file_stem()?.to_str()?;
    if stem.contains(':') || stem.ends_with(['.', ' ']) {
        return None;
    }
    const SCALED: &[&str] = &[
        "",
        ".scale-400",
        ".scale-200",
        ".scale-150",
        ".scale-125",
        ".scale-100",
    ];
    const UNPLATED: &[&str] = &[
        ".targetsize-256_altform-unplated",
        ".targetsize-128_altform-unplated",
        ".targetsize-64_altform-unplated",
        ".targetsize-48_altform-unplated",
        ".targetsize-32_altform-unplated",
    ];
    const TARGET: &[&str] = &[
        ".targetsize-256",
        ".targetsize-128",
        ".targetsize-64",
        ".targetsize-48",
        ".targetsize-32",
    ];
    let variants = if icon {
        [UNPLATED, TARGET, SCALED]
    } else {
        [SCALED, UNPLATED, TARGET]
    };
    variants
        .into_iter()
        .flatten()
        .map(|scale| dir.join(format!("{stem}{scale}.png")))
        .find(|file| {
            ordinary(file).is_some_and(|m| m.is_file() && (1..=8 * 1024 * 1024).contains(&m.len()))
        })
}

pub(super) fn document(body: &str) -> Option<roxmltree::Document<'_>> {
    roxmltree::Document::parse_with_options(
        body.trim_start_matches('\u{feff}'),
        roxmltree::ParsingOptions {
            nodes_limit: 16_384,
            ..Default::default()
        },
    )
    .ok()
}

fn uwp_art(root: &Path, id: &str, icon: bool) -> Option<PathBuf> {
    let body = metadata(&root.join("AppxManifest.xml"))?;
    let doc = document(&body)?;
    let app = doc
        .descendants()
        .find(|n| n.tag_name().name() == "Application" && n.attribute("Id") == Some(id))?;
    let visuals = app
        .children()
        .find(|n| n.tag_name().name() == "VisualElements")?;
    let keys = if icon {
        [
            "Square44x44Logo",
            "Square30x30Logo",
            "Square150x150Logo",
            "Logo",
        ]
    } else {
        [
            "Square150x150Logo",
            "Logo",
            "Square44x44Logo",
            "Square30x30Logo",
        ]
    };
    keys.into_iter()
        .find_map(|k| image_variant(root, visuals.attribute(k)?, icon))
}

pub(super) fn icon(root: &Path, aumid: &str) -> Option<PathBuf> {
    let (family, _) = aumid.split_once('!')?;
    let app = application(family, aumid)?;
    uwp_art(root, app, true).or_else(|| {
        if !ordinary_file(&root.join("MicrosoftGame.config")) {
            return None;
        }
        select(root, family, &[aumid.to_owned()], true)?.1
    })
}

fn pc_entry(n: &roxmltree::Node<'_, '_>) -> bool {
    n.tag_name().name() == "Executable"
        && matches!(n.attribute("IsDevOnly"), None | Some("false" | "0"))
        && matches!(
            n.attribute("TargetDeviceFamily"),
            None | Some("PC" | "Desktop")
        )
}

fn unique<T>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.next().is_none().then_some(first)
}

fn manifest_if_present(path: &Path) -> Option<Option<String>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
        Ok(_) => metadata(path).map(Some),
    }
}

fn publisher(root: roxmltree::Node<'_, '_>, name: &str) -> Option<String> {
    let id = unique(root.children().filter(|n| n.tag_name().name() == "Identity"))?;
    let publisher = id.attribute("Publisher")?;
    (id.attribute("Name")?.eq_ignore_ascii_case(name) && !publisher.trim().is_empty())
        .then(|| publisher.to_owned())
}

fn launch_helper(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("GameLaunchHelper.exe"))
}

// A single GDK PC entry can omit its Id when AppX registers one application.
// Shared executables cannot distinguish two activities by process image.
fn entry_path<'a, 'input: 'a>(
    entries: impl Iterator<Item = roxmltree::Node<'a, 'input>> + Clone,
    app: &str,
    attribute: &str,
    implicit: bool,
) -> Option<(PathBuf, bool)> {
    let mut iter = entries.clone();
    let first = iter.next()?;
    let only = iter.next().is_none();
    let selected = if implicit && only && first.attribute("Id").is_none() {
        first
    } else {
        unique(entries.clone().filter(|n| n.attribute("Id") == Some(app)))?
    };
    let rel = crate::install::relative(selected.attribute(attribute)?).ok()?;
    if !rel.extension()?.eq_ignore_ascii_case("exe") {
        return None;
    }
    if !launch_helper(&rel)
        && entries.filter(|n| *n != selected).any(|n| {
            n.attribute(attribute)
                .and_then(|value| crate::install::relative(value).ok())
                .is_some_and(|other| super::same_folder(&other, &rel))
        })
    {
        return None;
    }
    Some((rel, only))
}

// The caller supplies the installation and AUMID paired by xbox_entries.
// Resolve only an image for activity tracking. Launch remains WinRT-only.
pub(super) fn executable(root: &Path, aumid: &str) -> Option<PathBuf> {
    let (family, _) = aumid.split_once('!')?;
    let app = application(family, aumid)?;
    let (name, suffix) = family.rsplit_once('_')?;
    if name.is_empty() || suffix.is_empty() || !suffix.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let mut appx = None;
    let mut single_app = false;
    let mut owner = None;
    if let Some(text) = manifest_if_present(&root.join("AppxManifest.xml"))? {
        let doc = document(&text)?;
        let package = doc.root_element();
        if package.tag_name().name() != "Package" {
            return None;
        }
        owner = Some(publisher(package, name)?);
        let apps = unique(
            package
                .children()
                .filter(|n| n.tag_name().name() == "Applications"),
        )?;
        let entries = apps
            .children()
            .filter(|n| n.tag_name().name() == "Application");
        let (path, only) = entry_path(entries, app, "Executable", false)?;
        single_app = only;
        if !launch_helper(&path) {
            appx = Some(path);
        }
    }
    let rel = if let Some(text) = manifest_if_present(&root.join("MicrosoftGame.config"))? {
        let doc = document(&text)?;
        let game = doc.root_element();
        if game.tag_name().name() != "Game" {
            return None;
        }
        if owner.is_none() || game.children().any(|n| n.tag_name().name() == "Identity") {
            let gdk_owner = publisher(game, name)?;
            if owner.is_some_and(|p| !p.eq_ignore_ascii_case(&gdk_owner)) {
                return None;
            }
        }
        let list = unique(
            game.children()
                .filter(|n| n.tag_name().name() == "ExecutableList"),
        )?;
        let (path, _) = entry_path(list.children().filter(pc_entry), app, "Name", single_app)?;
        if launch_helper(&path) || appx.is_some_and(|p| !super::same_folder(&p, &path)) {
            return None;
        }
        path
    } else {
        appx?
    };
    let path = root.join(rel);
    if !super::local_dir(path.parent()?) {
        return None;
    }
    let file = ordinary(&path)?;
    (file.is_file() && file.len() > 0).then_some(path)
}

// The caller has verified the GDK marker or a valid legacy Xbox Live title.
// In a multi-entry package the first Windows shortcut can be a utility.
pub(super) fn select(
    root: &Path,
    family: &str,
    ids: &[String],
    artwork: bool,
) -> Option<(usize, Option<PathBuf>)> {
    let config = root.join("MicrosoftGame.config");
    if !config.try_exists().ok()? {
        let slot = implicit_slot(family, ids)?;
        let id = application(family, &ids[slot])?;
        return Some((
            slot,
            if artwork {
                uwp_art(root, id, false)
            } else {
                None
            },
        ));
    }
    let body = metadata(&config)?;
    let doc = document(&body)?;
    let game = doc.root_element();
    if game.tag_name().name() != "Game" {
        return None;
    }
    let list = game
        .children()
        .find(|n| n.tag_name().name() == "ExecutableList")?;
    let mut desktop = list.children().filter(|n| {
        pc_entry(n)
            && n.attribute("Name").is_some_and(|s| {
                let path = Path::new(s);
                !s.contains(':')
                    && path
                        .components()
                        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            })
    });
    let first = desktop.next()?;
    let (slot, selected) = if first.attribute("Id").is_none() && desktop.clone().next().is_none() {
        (implicit_slot(family, ids)?, first)
    } else {
        std::iter::once(first).chain(desktop).find_map(|exe| {
            let id = exe.attribute("Id")?;
            ids.iter()
                .position(|v| application(family, v) == Some(id))
                .map(|i| (i, exe))
        })?
    };
    if !artwork {
        return Some((slot, None));
    }
    let visuals = game
        .children()
        .find(|n| n.tag_name().name() == "ShellVisuals");
    let cover = ["OverrideSquare480x480Logo", "OverrideLogo"]
        .into_iter()
        .filter_map(|k| selected.attribute(k))
        .chain(
            ["Square480x480Logo", "Square150x150Logo", "Square44x44Logo"]
                .into_iter()
                .filter_map(|k| visuals?.attribute(k)),
        )
        .find_map(|name| image(root, name))
        .or_else(|| uwp_art(root, application(family, &ids[slot])?, false));
    Some((slot, cover))
}

#[cfg(test)]
mod tests {
    use super::super::xbox_executable;
    use super::*;

    const BEDROCK: &str = "Microsoft.MinecraftUWP_8wekyb3d8bbwe";
    const LAUNCHER: &str = "Microsoft.4297127D64EC6_8wekyb3d8bbwe";

    fn write_appx(root: &Path, name: &str, apps: &str) {
        let xml = format!(
            r#"<Package><Identity Name="{name}" Publisher="CN=Studio"/>
            <Applications>{apps}</Applications></Package>"#
        );
        fs::write(root.join("AppxManifest.xml"), xml).unwrap();
    }

    #[test]
    fn xbox_executable_resolves_both_minecraft_apps_instead_of_the_helper() {
        let temp = tempfile::tempdir().unwrap();
        for (family, id, image, explicit) in [
            (BEDROCK, "Game", "Minecraft.Windows.exe", r#"Id="Game""#),
            (LAUNCHER, "Minecraft", "Minecraft.exe", r#"IsDevOnly="false""#),
        ] {
            let root = temp.path().join(id);
            fs::create_dir(&root).unwrap();
            let name = family.rsplit_once('_').unwrap().0;
            let aumid = format!("{family}!{id}");
            write_appx(
                &root,
                name,
                &format!(r#"<Application Id="{id}" Executable="GameLaunchHelper.exe"/>"#),
            );
            fs::write(root.join("GameLaunchHelper.exe"), b"helper").unwrap();
            fs::write(root.join(image), b"game").unwrap();
            assert!(xbox_executable(&root, &aumid).is_none());
            let gdk = format!(
                r#"<Game><Identity Name="{name}" Publisher="CN=Studio"/><ExecutableList>
                <Executable Name="Dev.exe" IsDevOnly="true"/>
                <Executable Name="Console.exe" TargetDeviceFamily="Scarlett"/>
                <Executable Name="{image}" {explicit} TargetDeviceFamily="PC"/>
                </ExecutableList></Game>"#
            );
            fs::write(root.join("MicrosoftGame.config"), gdk).unwrap();
            assert_eq!(xbox_executable(&root, &aumid), Some(root.join(image)));
            assert!(xbox_executable(&root, &format!("{family}!Tools")).is_none());
            assert!(xbox_executable(&root, &format!("Other_pkg!{id}")).is_none());
        }
    }

    #[test]
    fn xbox_executable_requires_one_verified_app_and_a_local_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Content");
        fs::create_dir_all(root.join("bin")).unwrap();
        let image = root.join("bin/Game.exe");
        let resolve = || xbox_executable(&root, "Title_pkg!Game");
        let app = r#"<Application Id="Game" Executable="bin\Game.exe"/>"#;
        write_appx(&root, "Title", app);
        assert!(resolve().is_none());
        fs::write(&image, b"game").unwrap();
        assert_eq!(resolve(), Some(image.clone()));
        fs::write(temp.path().join("Outside.exe"), b"outside").unwrap();
        for apps in [
            format!("{app}{app}"),
            format!(r#"{app}<Application Id="Tool" Executable="BIN/Game.exe"/>"#),
            app.replace(r"bin\Game.exe", r"..\Outside.exe"),
            app.replace(r"bin\Game.exe", image.to_str().unwrap()),
            app.replace("Game.exe", "Game.exe --play"),
        ] {
            write_appx(&root, "Title", &apps);
            assert!(resolve().is_none(), "{apps}");
        }
    }

    #[test]
    fn xbox_executable_rejects_ambiguous_gdk_and_conflicting_manifests() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let resolve = || xbox_executable(root, "Title_pkg!Game");
        fs::write(root.join("Game.exe"), b"game").unwrap();
        fs::write(root.join("Tools.exe"), b"tools").unwrap();
        let target = r#"<Executable Id="Game" Name="Game.exe"/>"#;
        let config = root.join("MicrosoftGame.config");
        let gdk = format!(
            r#"<Game><Identity Name="Title" Publisher="CN=Studio"/>
            <ExecutableList>{target}</ExecutableList></Game>"#
        );
        fs::write(&config, &gdk).unwrap();
        assert_eq!(resolve(), Some(root.join("Game.exe")));
        let app = r#"<Application Id="Game" Executable="GameLaunchHelper.exe"/>"#;
        write_appx(root, "Title", app);
        for bad in [
            gdk.replace(target, &format!("{target}{target}")),
            gdk.replace("CN=Studio", "CN=Other"),
            gdk.replace("Title", "Wrong"),
            gdk.replace("Game.exe", "GameLaunchHelper.exe"),
            gdk.replace("Executable Id", r#"Executable IsDevOnly="true" Id"#),
            "<broken".to_owned(),
        ] {
            fs::write(&config, &bad).unwrap();
            assert!(resolve().is_none(), "{bad}");
        }
        fs::write(&config, &gdk).unwrap();
        write_appx(root, "Title", &app.replace("GameLaunchHelper.exe", "Tools.exe"));
        assert!(resolve().is_none());
        fs::write(&config, gdk.replace(r#"Id="Game""#, "")).unwrap();
        write_appx(
            root,
            "Title",
            &format!(r#"{app}<Application Id="Tool" Executable="Tools.exe"/>"#),
        );
        assert!(resolve().is_none());
    }

    #[test]
    fn xbox_protected_packages_require_an_exact_registered_game() {
        let temp = tempfile::tempdir().unwrap();
        let unavailable = temp.path().join("Missing");
        let game = format!("{BEDROCK}!Game");
        let old = format!("{BEDROCK}!App");
        let launcher = format!("{LAUNCHER}!Minecraft");
        let ids = [format!("{BEDROCK}!Tool"), game.clone(), launcher.clone()];
        assert_eq!(
            registered(&unavailable, BEDROCK, &ids, true),
            Some((1, None))
        );
        assert_eq!(
            registered(&unavailable, LAUNCHER, &ids, true),
            Some((2, None))
        );
        assert_eq!(known_title(&game), Some("Minecraft for Windows"));
        assert_eq!(known_title(&old), Some("Minecraft for Windows"));
        assert_eq!(known_title(&launcher), Some("Minecraft Launcher"));
        assert_eq!(registered_slot(BEDROCK, &[game, old]), None);
        assert_eq!(registered_slot(BEDROCK, &ids[..1]), None);
        assert_eq!(registered_slot(LAUNCHER, &ids[..2]), None);
        assert!(!known_family("Microsoft.MinecraftUWP_otherpublisher"));
        assert!(!known_family("Microsoft.GamingApp_8wekyb3d8bbwe"));
        assert_eq!(known_title(&format!("{LAUNCHER}!MinecraftTools")), None);
    }

    #[test]
    fn xbox_minecraft_game_and_launcher_match_their_gdk_entries_and_art() {
        let temp = tempfile::tempdir().unwrap();
        for (family, id, exe, logo) in [
            (
                BEDROCK,
                "Game",
                r#"Name="Minecraft.Windows.exe" Id="Game""#,
                "LargeLogo.png",
            ),
            (
                LAUNCHER,
                "Minecraft",
                r#"Name="Minecraft.exe" IsDevOnly="false""#,
                "GraphicsLogo.png",
            ),
        ] {
            let root = temp.path().join(id);
            fs::create_dir(&root).unwrap();
            let config = format!(
                r#"<Game><ExecutableList><Executable {exe} TargetDeviceFamily="PC"/>
                </ExecutableList><ShellVisuals Square150x150Logo="{logo}"/></Game>"#
            );
            fs::write(root.join("MicrosoftGame.config"), config).unwrap();
            fs::write(root.join(logo), b"fixture").unwrap();
            let ids = [format!("{family}!Tools"), format!("{family}!{id}")];
            assert_eq!(
                select(&root, family, &ids, true),
                Some((1, Some(root.join(logo))))
            );
            assert_eq!(select(&root, family, &ids, false), Some((1, None)));
            assert!(select(&root, family, &ids[..1], false).is_none());
            assert_eq!(
                super::super::xbox_icon_path(&root, &ids[1]),
                Some(root.join(logo))
            );
        }
    }

    #[test]
    fn xbox_icon_prefers_the_registered_apps_unplated_variant_over_its_tile() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Content");
        fs::create_dir(&root).unwrap();
        let id = format!("{BEDROCK}!Game");
        let manifest = r#"<Package xmlns:uap="urn:fixture"><Applications>
            <Application Id="Tools"><uap:VisualElements Square44x44Logo="Tool.png"/></Application>
            <Application Id="Game"><uap:VisualElements Square150x150Logo="Tile.png"
                Square44x44Logo="Small.png"/></Application>
            </Applications></Package>"#;
        fs::write(root.join("AppxManifest.xml"), manifest).unwrap();
        let unplated = "Small.targetsize-256_altform-unplated.png";
        for file in ["Tile.png", "Tool.png", "Small.png", unplated] {
            fs::write(root.join(file), b"fixture").unwrap();
        }
        assert_eq!(
            super::super::xbox_icon_path(&root, &id),
            Some(root.join(unplated))
        );
        assert_eq!(uwp_art(&root, "Game", false), Some(root.join("Tile.png")));
        assert!(super::super::xbox_icon_path(&root, "bad!Game!Other").is_none());
        assert!(super::super::xbox_icon_path(&root.join("..").join("Content"), &id).is_none());
        fs::write(temp.path().join("Outside.png"), b"outside").unwrap();
        let unsafe_icon = manifest.replace("Small.png", r"..\Outside.png");
        fs::write(root.join("AppxManifest.xml"), unsafe_icon).unwrap();
        assert_eq!(
            super::super::xbox_icon_path(&root, &id),
            Some(root.join("Tile.png"))
        );
    }

    #[test]
    fn xbox_matches_registered_game_after_a_utility_and_ignores_dev_entries() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let config = r#"<Game>
            <ExecutableList>
                <Executable Name="Tools.exe" Id="Tools" IsDevOnly="true"/>
                <Executable Name="Console.exe" Id="Tools" TargetDeviceFamily="Scarlett"/>
                <Executable Name="Game.exe" Id="Game" TargetDeviceFamily="PC"/>
            </ExecutableList>
            <ShellVisuals Square480x480Logo="Art\Cover.png"/>
        </Game>"#;
        fs::write(root.join("MicrosoftGame.config"), config).unwrap();
        fs::create_dir(root.join("Art")).unwrap();
        let cover = root.join("Art/Cover.png");
        fs::write(&cover, b"fixture").unwrap();
        let ids = ["Title_pkg!Tools".into(), "Title_pkg!Game".into()];
        assert_eq!(
            select(root, "Title_pkg", &ids, true),
            Some((1, Some(cover)))
        );
        assert_eq!(select(root, "Title_pkg", &ids, false), Some((1, None)));
        assert!(select(root, "Title_pkg", &ids[..1], false).is_none());
        assert!(select(root, "Other_pkg", &ids, true).is_none());
        assert!(select(root, "Title_pkg", &["Title_pkg!Game!bad".into()], false).is_none());
    }

    #[test]
    fn xbox_implicit_id_requires_one_entry_and_never_uses_external_art() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Game");
        fs::create_dir(&root).unwrap();
        let outside = temp.path().join("Outside.png");
        fs::write(&outside, b"fixture").unwrap();
        assert!(image(&root, outside.to_str().unwrap()).is_none());
        let config = r#"<Game>
            <ExecutableList><Executable Name="Game.exe"/></ExecutableList>
            <ShellVisuals Square150x150Logo="..\Outside.png"/>
        </Game>"#;
        let file = root.join("MicrosoftGame.config");
        fs::write(&file, config).unwrap();
        let ids = ["Title_pkg!Main".into(), "Title_pkg!Other".into()];
        assert_eq!(select(&root, "Title_pkg", &ids[..1], true), Some((0, None)));
        assert!(select(&root, "Title_pkg", &ids, true).is_none());
        for bad in ["<Game/>", "<broken", "<Application/>"] {
            fs::write(&file, bad).unwrap();
            assert!(select(&root, "Title_pkg", &ids[..1], true).is_none());
        }
    }

    #[test]
    fn xbox_legacy_cover_belongs_to_the_selected_app_and_supports_scale_variants() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let manifest = r#"<Package xmlns:uap="urn:fixture"><Applications>
            <Application Id="Other"><uap:VisualElements Square150x150Logo="Other.png"/></Application>
            <Application Id="Main"><uap:VisualElements Square150x150Logo="Logo.png"/></Application>
            </Applications></Package>"#;
        fs::write(root.join("AppxManifest.xml"), manifest).unwrap();
        let cover = root.join("Logo.scale-200.png");
        fs::write(&cover, b"fixture").unwrap();
        assert!(!super::super::xbox_game_package(root));
        fs::write(
            root.join("xboxservices.config"),
            r#"{"TitleId":3,"PrimaryServiceConfigId":"12345678-abcd-4321-9876-1234567890ab"}"#,
        )
        .unwrap();
        assert!(super::super::xbox_game_package(root));
        let ids = ["Title_pkg!Main".into(), "Title_pkg!Unknown".into()];
        assert_eq!(
            select(root, "Title_pkg", &ids[..1], true),
            Some((0, Some(cover)))
        );
        assert!(select(root, "Title_pkg", &ids, true).is_none());
    }
}
