use embed_manifest::{embed_manifest, manifest::HeapType, new_manifest};

// Regular PowerShell sessions don't normally have the Windows SDK on PATH.
fn resource_compiler() -> std::path::PathBuf {
    use std::{env, path::PathBuf};
    for key in ["PATH", "WindowsSdkDir", "ProgramFiles(x86)"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    if let Some(path) = env::var_os("PATH").and_then(|path| {
        env::split_paths(&path)
            .map(|p| p.join("rc.exe"))
            .find(|p| p.is_file())
    }) {
        return path;
    }
    let arch = match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        _ => "x86",
    };
    let sdk = env::var_os("WindowsSdkDir").map(PathBuf::from).or_else(|| {
        env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join("Windows Kits/10"))
    });
    let missing = "Install the Windows SDK or put rc.exe on PATH to embed DASH version and icon";
    sdk.and_then(|p| std::fs::read_dir(p.join("bin")).ok())
        .expect(missing)
        .flatten()
        .filter_map(|dir| {
            let version = dir
                .file_name()
                .to_str()?
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            let rc = dir.path().join(arch).join("rc.exe");
            rc.is_file().then_some((version, rc))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, rc)| rc)
        .expect(missing)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=DASH.ico");
    let manifest = new_manifest("DASH.Launcher").heap_type(HeapType::SegmentHeap);
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::copy("DASH.ico", out.join("DASH.ico")).unwrap();
    let gnu = std::env::var("CARGO_CFG_TARGET_ENV").unwrap() == "gnu";
    let version = env!("CARGO_PKG_VERSION");
    let numbers = version.replace('.', ",");
    let mut rc = format!(
        r#"1 ICON "DASH.ico"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "FileDescription", "DASH Launcher"
   VALUE "FileVersion", "{version}"
   VALUE "ProductName", "DASH"
   VALUE "ProductVersion", "{version}"
   VALUE "OriginalFilename", "DASH.exe"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x0409, 1200
 END
END
"#
    );
    if gnu {
        std::fs::write(out.join("app.manifest"), manifest.to_string()).unwrap();
        rc.push_str("1 24 \"app.manifest\"\n");
        std::fs::write(out.join("app.rc"), rc).unwrap();
        let compiled = std::process::Command::new("windres.exe")
            .current_dir(&out)
            .args([
                "--preprocessor=more.com",
                "-i",
                "app.rc",
                "-O",
                "coff",
                "-o",
                "dash.o",
            ])
            .status();
        if compiled.is_ok_and(|s| s.success()) {
            println!("cargo:rustc-link-arg-bins={}", out.join("dash.o").display());
            return;
        }
    } else {
        std::fs::write(out.join("app.rc"), rc).unwrap();
        let compiled = std::process::Command::new(resource_compiler())
            .current_dir(&out)
            .args(["/nologo", "app.rc"])
            .status()
            .expect("Could not run Windows resource compiler");
        assert!(compiled.success(), "Failed to compile DASH resources");
        println!(
            "cargo:rustc-link-arg-bins={}",
            out.join("app.res").display()
        );
    }
    embed_manifest(manifest).expect("Windows application manifest");
}
