use embed_manifest::{embed_manifest, manifest::HeapType, new_manifest};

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
        if std::process::Command::new("rc.exe")
            .current_dir(&out)
            .args(["/nologo", "app.rc"])
            .status()
            .is_ok_and(|s| s.success())
        {
            println!(
                "cargo:rustc-link-arg-bins={}",
                out.join("app.res").display()
            );
        }
    }
    embed_manifest(manifest).expect("Windows application manifest");
}
