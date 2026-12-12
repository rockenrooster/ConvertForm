//! The four-part version lives in the repository's VERSION file (build.ps1 and release.ps1 write it); Cargo's own
//! version field cannot hold it.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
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
    println!("cargo:rustc-env=CONVERTFORM_VERSION={version}");
}
