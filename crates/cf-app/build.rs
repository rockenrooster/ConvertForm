//! Embeds the icon, version information and application manifest (per-monitor DPI, long paths, common controls 6).
//! The four-part version lives in the repository's VERSION file.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("out dir"));

    let version_file = dir.join("..").join("..").join("VERSION");
    println!("cargo:rerun-if-changed={}", version_file.display());
    // A test build can claim another version (an older one, to be offered the latest release).
    println!("cargo:rerun-if-env-changed=CONVERTFORM_VERSION_OVERRIDE");
    let version = match env::var("CONVERTFORM_VERSION_OVERRIDE") {
        Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => fs::read_to_string(&version_file).expect("VERSION").trim().to_string(),
    };
    let parts: Vec<u16> = version.split('.').map(|part| part.parse().expect("numeric version part")).collect();
    assert_eq!(parts.len(), 4, "VERSION must be x.y.z.w");

    let icon = dir.join("assets").join("ConvertForm.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let comma = format!("{},{},{},{}", parts[0], parts[1], parts[2], parts[3]);
    let script = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {comma}
PRODUCTVERSION {comma}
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
            VALUE "CompanyName", "rockenrooster"
            VALUE "FileDescription", "ConvertForm"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "ConvertForm"
            VALUE "LegalCopyright", "GPL-3.0-or-later"
            VALUE "OriginalFilename", "ConvertForm.exe"
            VALUE "ProductName", "ConvertForm"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#,
        icon = icon.display().to_string().replace('\\', "/"),
    );
    let rc = out.join("app.rc");
    fs::write(&rc, script).expect("write app.rc");
    embed_resource::compile(&rc, embed_resource::NONE).manifest_required().expect("compile resources");

    let manifest = dir.join("app.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    // Windows' DLLs from System32 only, not from beside the exe: the portable one is run from download folders.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
}
