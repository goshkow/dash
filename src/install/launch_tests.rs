use super::steam;
use std::{env, fs, path::Path};
use steam_cm_protocol::friends::LaunchEntry;

const EXE: &str = r"Bin 64\Проба DASH.exe";
const WORK: &str = "Данные игры";
const PAYLOAD: &str = "Игрок 1 & 2";

// Run only this helper in a copy of the test binary. The parent checks the
// result too, since libtest also exits successfully if its filter matched zero tests.
#[test]
#[ignore = "child process for steam_launch_passes_arguments_and_working_directory"]
fn launch_probe() {
    let exe = env::current_exe().unwrap();
    if !exe.ends_with(EXE) {
        return;
    }
    assert_eq!(env::current_dir().unwrap().file_name().unwrap(), WORK);
    assert_eq!(env::var("SteamAppId").unwrap(), "480");
    assert_eq!(env::var("SteamGameId").unwrap(), "480");
    for key in ["SteamEnv", "SteamClientLaunch"] {
        assert_eq!(env::var(key).unwrap(), "1");
    }
    for &(key, value) in crate::native::steam_client::NO_OVERLAY_ENV {
        assert_eq!(env::var(key).unwrap(), value);
    }
    let data = fs::read_to_string("input.txt").unwrap();
    let args: Vec<_> = env::args().collect();
    let cut = args.iter().position(|v| v == "--").unwrap();
    assert_eq!(
        &args[cut + 1..],
        ["-windowed", "-screen-quality", "Очень высокое"]
    );
    let argument = &args[cut - 1];
    fs::write("result.txt", format!("{data}|{argument}")).unwrap();
}

#[test]
#[ignore = "child process for local launch tests"]
fn local_launch_probe() {
    let exe = env::current_exe().unwrap();
    if !exe.ends_with(EXE) {
        return;
    }
    let expected = env::var_os("DASH_TEST_LOCAL_CWD").unwrap();
    assert_eq!(env::current_dir().unwrap(), Path::new(&expected));
    assert_eq!(env::var("SteamNoOverlayUI").unwrap(), "1");
    fs::write("result.txt", fs::read("input.txt").unwrap()).unwrap();
}

#[test]
fn local_launch_uses_its_own_folder() {
    let harness = env::current_exe().unwrap();
    assert!(!harness.ends_with(EXE));
    let root = tempfile::tempdir().unwrap();
    let exe = root.path().join(EXE);
    let work = exe.parent().unwrap();
    fs::create_dir(work).unwrap();
    fs::copy(harness, &exe).unwrap();
    check_local_launch(&exe, work);
}

#[test]
fn local_launch_uses_gog_primary_working_dir() {
    let harness = env::current_exe().unwrap();
    assert!(!harness.ends_with(EXE), "child lost its test filter");
    let root = tempfile::tempdir().unwrap();
    let exe = root.path().join(EXE);
    let dir = exe.parent().unwrap();
    let work = root.path().join(WORK);
    fs::create_dir(dir).unwrap();
    fs::create_dir(&work).unwrap();
    fs::copy(harness, &exe).unwrap();
    let manifest = root.path().join("goggame-42.info");
    let mut game = serde_json::json!({
        "name": "DASH Fixture", "gameId": "42", "rootGameId": "42",
        "playTasks": [
            {"type": "FileTask", "isPrimary": false, "path": EXE, "workingDir": "."},
            {"type": "FileTask", "isPrimary": true, "path": EXE, "workingDir": WORK}
        ]
    });
    fs::write(&manifest, game.to_string()).unwrap();
    check_local_launch(&exe, &work);
    assert!(!dir.join("result.txt").exists());

    game["playTasks"][1]["arguments"] = serde_json::json!("--ignored");
    fs::write(&manifest, game.to_string()).unwrap();
    let cmd = super::play::local_command(&exe, dir, &Default::default()).unwrap();
    assert_eq!(cmd.get_current_dir(), Some(dir));
    assert_eq!(cmd.get_args().len(), 0);
}

fn check_local_launch(exe: &Path, work: &Path) {
    fs::write(work.join("input.txt"), PAYLOAD).unwrap();
    let mut command =
        super::play::local_command(exe, exe.parent().unwrap(), &Default::default()).unwrap();
    assert_eq!(command.get_program(), exe.as_os_str());
    assert_eq!(command.get_current_dir(), Some(work));
    assert_eq!(command.get_args().len(), 0);
    let result = command
        .env("DASH_TEST_LOCAL_CWD", work)
        .args([
            "--ignored",
            "--exact",
            "install::launch_tests::local_launch_probe",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert_eq!(
        fs::read_to_string(work.join("result.txt")).unwrap(),
        PAYLOAD
    );
}

#[test]
fn steam_launch_passes_arguments_and_working_directory() {
    let harness = env::current_exe().unwrap();
    assert!(!harness.ends_with(EXE), "child lost its test filter");
    let root = tempfile::tempdir().unwrap();
    let exe = root.path().join(EXE);
    let work = root.path().join(WORK);
    fs::create_dir(exe.parent().unwrap()).unwrap();
    fs::create_dir(&work).unwrap();
    fs::copy(harness, &exe).unwrap();
    fs::write(work.join("input.txt"), "локальные данные").unwrap();

    // --skip accepts a literal string, so the real Windows argument parser
    // has to preserve spaces and metacharacters through the raw launch line.
    let row = LaunchEntry {
        executable: format!("\"{EXE}\""),
        oslist: Some("windows".into()),
        workingdir: Some(WORK.into()),
        arguments: Some(format!(
            r#"--ignored --exact install::launch_tests::launch_probe --quiet --skip "{PAYLOAD}" --"#
        )),
        ..Default::default()
    };
    let entry = steam::launches(&[row], None).pop().unwrap();
    assert!(entry
        .launch_steam(root.path(), "+connect_lobby 1", None, 480, true)
        .is_none());
    assert!(entry.launch_steam(root.path(), "", None, 0, true).is_none());
    let mut child = entry
        .launch_steam(
            root.path(),
            r#"-windowed -screen-quality "Очень высокое""#,
            None,
            480,
            true,
        )
        .expect("start local probe");
    assert!(child.wait().unwrap().success());
    assert_eq!(
        fs::read_to_string(work.join("result.txt")).unwrap(),
        format!("локальные данные|{PAYLOAD}")
    );

    // A folder removed after entry selection must not fall back to DASH's cwd.
    fs::rename(&work, root.path().join("moved")).unwrap();
    assert!(entry
        .launch_steam(root.path(), "", None, 480, true)
        .is_none());
}
