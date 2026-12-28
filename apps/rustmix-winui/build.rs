use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits_dir = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = fs::read_dir(kits_dir).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    candidates.sort();
    candidates.pop()
}

fn parse_numeric_version(raw: &str) -> (u16, u16, u16, u16) {
    let base = raw.split('-').next().unwrap_or(raw);
    let mut parts = base.split('.').filter_map(|p| p.parse::<u16>().ok());
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn embed_windows_version_info() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo::warning=rc.exe not found; skipping Windows VERSIONINFO resource");
        return;
    };
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned());
    let (maj, min, pat, rev) = parse_numeric_version(&version);
    let rc_content = format!(
        r#"1 VERSIONINFO
FILEVERSION {maj},{min},{pat},{rev}
PRODUCTVERSION {maj},{min},{pat},{rev}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "Nynele\0"
            VALUE "FileDescription", "RustMix\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "InternalName", "RustMix\0"
            VALUE "LegalCopyright", "Copyright (c) Nynele. GPL-3.0-only\0"
            VALUE "OriginalFilename", "rustmix-winui.exe\0"
            VALUE "ProductName", "RustMix\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    let rc_path = out_dir.join("rustmix_version.rc");
    let res_path = out_dir.join("rustmix_version.res");
    if let Err(err) = fs::write(&rc_path, rc_content) {
        println!("cargo::warning=failed to write rustmix_version.rc: {err}");
        return;
    }
    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status();
    match status {
        Ok(s) if s.success() => {
            println!("cargo::rustc-link-arg-bins={}", res_path.display());
        }
        Ok(s) => {
            println!("cargo::warning=rc.exe exited with {s}; skipping VERSIONINFO resource");
        }
        Err(err) => {
            println!("cargo::warning=failed to run rc.exe: {err}");
        }
    }
}

fn main() {
    #[cfg(feature = "self-contained")]
    windows_reactor_setup::as_self_contained();

    embed_windows_version_info();
}
