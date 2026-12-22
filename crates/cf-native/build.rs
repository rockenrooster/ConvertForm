//! Builds ConvertForm's native layer into the executable:
//! - the C wrappers in `csrc/` (libwebp, libheif, libavif, libjxl, FFmpeg in process);
//! - the `ffmpeg` program's own sources (fftools), exported by the FFmpeg overlay port, with `main` renamed;
//! - links every static library vcpkg built (vcpkg.json), resolved through their pkg-config files the way
//!   `pkg-config --static --libs` would.
//!
//! `CONVERTFORM_VCPKG_INSTALLED` (set in .cargo/config.toml) names the vcpkg install folder for the triplet
//! x64-windows-static-release.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// The libraries the code calls directly; everything they need comes from their pkg-config files.
const ROOT_PACKAGES: &[&str] = &[
    "libavfilter",
    "libavformat",
    "libavcodec",
    "libswresample",
    "libswscale",
    "libavutil",
    "libturbojpeg",
    "libwebp",
    "libwebpdemux",
    "libwebpmux",
    "libheif",
    "libavif",
    "libjxl",
    "libjxl_threads",
];

/// System import libraries the static libraries use without saying so in their pkg-config files.
const SYSTEM_LIBS: &[&str] = &[
    "bcrypt", "ole32", "oleaut32", "user32", "gdi32", "advapi32", "shell32", "ws2_32", "secur32", "crypt32", "ncrypt", "strmiids", "mfplat", "mfuuid",
    "mf", "shlwapi", "psapi", "uuid", "dxgi", "d3d11", "d3d12", "dxguid", "vfw32", "propsys",
];

/// MSVC writes __FILE__ (FFmpeg's assert messages) relative to the repository instead of as this PC's full path.
fn trim_paths(build: &mut cc::Build) {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    if let Some(root) = manifest.parent().and_then(|p| p.parent()) {
        let root = root.to_string_lossy().replace('\\', "/");
        build.flag(format!("/d1trimfile:{}/", root.trim_end_matches('/')));
    }
}

fn main() {
    let installed = installed_dir();
    let include = installed.join("include");
    let lib = installed.join("lib");
    println!("cargo:rerun-if-env-changed=CONVERTFORM_VCPKG_INSTALLED");
    println!("cargo:rerun-if-changed=csrc");
    if !lib.is_dir() {
        panic!(
            "The native libraries are missing: {} does not exist. Run `vcpkg install` from the repository root first (build.ps1 does).",
            lib.display()
        );
    }

    // The C wrappers.
    let mut wrappers = cc::Build::new();
    trim_paths(&mut wrappers);
    wrappers
        .files(["csrc/cf_image.c", "csrc/cf_hevc.c", "csrc/cf_av.c"])
        .include("csrc")
        .include(&include)
        .define("WIN32_LEAN_AND_MEAN", None)
        .define("_CRT_SECURE_NO_WARNINGS", None)
        .flag_if_supported("/std:c17")
        .flag_if_supported("/utf-8")
        .warnings(false)
        .opt_level(2);
    // Static libraries of libjxl, libavif and libheif keep their exports undecorated when told they are static.
    for define in ["JXL_STATIC_DEFINE", "JXL_THREADS_STATIC_DEFINE", "JXL_CMS_STATIC_DEFINE", "LIBHEIF_STATIC_BUILD"] {
        let (name, value) = define.split_once('=').map_or((define, None), |(n, v)| (n, Some(v)));
        wrappers.define(name, value);
    }
    wrappers.compile("cf_wrappers");

    build_fftools(&installed);
    link_libraries(&lib);
}

fn installed_dir() -> PathBuf {
    let value = env::var("CONVERTFORM_VCPKG_INSTALLED").unwrap_or_else(|_| "vcpkg_installed/x64-windows-static-release".into());
    let path = PathBuf::from(&value);
    if path.is_absolute() {
        return path;
    }
    // Relative to the workspace root (two levels above this crate).
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    manifest.join("..").join("..").join(path)
}

/// The `ffmpeg` program (fftools) with `main` renamed to `cf_ffmpeg_main`. The FFmpeg overlay port installs its
/// sources, the private headers they include and the configured config.h into share/ffmpeg/fftools-src.
fn build_fftools(installed: &Path) {
    let root = installed.join("share").join("ffmpeg").join("fftools-src");
    let list = root.join("sources.txt");
    if !list.is_file() {
        panic!("{} is missing: the FFmpeg overlay port (vcpkg/ports/ffmpeg) exports the ffmpeg program's sources there.", list.display());
    }
    println!("cargo:rerun-if-changed={}", list.display());
    let out = PathBuf::from(env::var("OUT_DIR").expect("out dir"));
    let sources: Vec<PathBuf> = fs::read_to_string(&list)
        .expect("sources.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let path = root.join(line);
            if line.ends_with("fftools/ffmpeg.c") {
                // fftools/cmdutils.h does `#undef main` on Windows, so a -Dmain define cannot rename it: the
                // program's entry point is renamed in a copy instead.
                let text = fs::read_to_string(&path).expect("fftools/ffmpeg.c");
                let renamed = text.replacen("int main(int argc, char **argv)", "int cf_ffmpeg_main(int argc, char **argv)", 1);
                assert_ne!(renamed, text, "the ffmpeg program's main() was not found in fftools/ffmpeg.c");
                let copy = out.join("cf_ffmpeg_program.c");
                fs::write(&copy, renamed).expect("write the renamed ffmpeg.c");
                copy
            } else {
                path
            }
        })
        .collect();
    // Objects FFmpeg's build generated and compiled from data (the CSS and HTML of its graph printer).
    let objects: Vec<PathBuf> = fs::read_to_string(root.join("objects.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| root.join(line))
        .collect();
    let mut build = cc::Build::new();
    trim_paths(&mut build);
    for object in &objects {
        build.object(object);
    }
    // FFmpeg compiled with clang (vcpkg/ports/ffmpeg/portfile.cmake) has GNU inline assembly on in its config.h,
    // which MSVC cannot compile: the ffmpeg program's own sources (no hot code) get a copy of config.h with it off,
    // found before the original. It only selects how inline helpers are written, never a structure's layout.
    let config = fs::read_to_string(root.join("config.h")).expect("fftools-src/config.h");
    if config.contains("#define HAVE_INLINE_ASM 1") {
        let dir = out.join("msvc-config");
        fs::create_dir_all(&dir).expect("create the MSVC config.h folder");
        let patched: Vec<String> = config
            .lines()
            .map(|line| match line.strip_prefix("#define ").and_then(|rest| rest.strip_suffix(" 1")) {
                Some(name)
                    if name.starts_with("HAVE_")
                        && (name.ends_with("_INLINE")
                            || name.starts_with("HAVE_INLINE_ASM")
                            || matches!(name, "HAVE_XMM_CLOBBERS" | "HAVE_EBP_AVAILABLE" | "HAVE_EBX_AVAILABLE" | "HAVE_MM_EMPTY")) =>
                {
                    format!("#define {name} 0")
                }
                _ => line.to_string(),
            })
            .collect();
        fs::write(dir.join("config.h"), patched.join("\n") + "\n").expect("write the MSVC config.h");
        build.include(&dir);
    }
    build
        .files(&sources)
        .include(&root)
        .include(root.join("fftools"))
        .include(root.join("compat").join("atomics").join("win32"))
        .include(installed.join("include"))
        .define("_ISOC99_SOURCE", None)
        .define("_FILE_OFFSET_BITS", Some("64"))
        .define("_LARGEFILE_SOURCE", None)
        .define("_USE_MATH_DEFINES", None)
        .define("_CRT_SECURE_NO_WARNINGS", None)
        .define("_CRT_NONSTDC_NO_WARNINGS", None)
        .define("WIN32_LEAN_AND_MEAN", None)
        .define("HAVE_UNISTD_H", Some("0"))
        .flag_if_supported("/std:c17")
        .flag_if_supported("/experimental:c11atomics")
        .flag_if_supported("/utf-8")
        .warnings(false)
        .opt_level(2);
    // The defines the FFmpeg build itself used (ffbuild/config.mak, CPPFLAGS and CFLAGS).
    if let Ok(config) = fs::read_to_string(root.join("config.mak")) {
        for line in config.lines() {
            let Some(flags) = line.strip_prefix("CPPFLAGS=").or_else(|| line.strip_prefix("CFLAGS=")) else { continue };
            for flag in flags.split_whitespace() {
                if flag.starts_with("-D") || flag.starts_with("/D") {
                    build.flag(flag);
                } else if let Some(dir) = flag.strip_prefix("-I$(SRC_PATH)/") {
                    // FFmpeg's own compatibility headers (compat/atomics/win32, compat/stdbit).
                    build.include(root.join(dir));
                }
            }
        }
    }
    build.compile("cf_fftools");
}

/// A pkg-config file's variables, Libs, Libs.private, Requires and Requires.private.
struct PcFile {
    libs: Vec<String>,
    requires: Vec<String>,
}

fn parse_pc(path: &Path) -> Option<PcFile> {
    let text = fs::read_to_string(path).ok()?;
    let mut vars: HashMap<String, String> = HashMap::new();
    let mut libs = Vec::new();
    let mut requires = Vec::new();
    let expand = |value: &str, vars: &HashMap<String, String>| {
        let mut out = value.to_string();
        for _ in 0..8 {
            let Some(start) = out.find("${") else { break };
            let Some(end) = out[start..].find('}') else { break };
            let name = out[start + 2..start + end].to_string();
            let replacement = vars.get(&name).cloned().unwrap_or_default();
            out.replace_range(start..start + end + 1, &replacement);
        }
        out
    };
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some((key, value)) = line.split_once(':')
            && !key.contains('=')
        {
            let value = expand(value.trim(), &vars);
            match key.trim() {
                "Libs" | "Libs.private" => libs.extend(value.split_whitespace().map(str::to_string)),
                "Requires" | "Requires.private" => {
                    // "libavutil >= 60.8.100, x264" or "libhwy libbrotlienc": names only, constraints skipped.
                    let mut skip_next = false;
                    for token in value.split([',', ' ', '\t']).filter(|t| !t.is_empty()) {
                        if skip_next {
                            skip_next = false;
                        } else if token.starts_with(['<', '>', '=', '!']) {
                            skip_next = true;
                        } else {
                            requires.push(token.to_string());
                        }
                    }
                }
                _ => {}
            }
        } else if let Some((key, value)) = line.split_once('=') {
            let value = expand(value.trim(), &vars);
            vars.insert(key.trim().to_string(), value);
        }
    }
    Some(PcFile { libs, requires })
}

fn link_libraries(lib: &Path) {
    let pc_dir = lib.join("pkgconfig");
    let mut order: Vec<String> = Vec::new();
    let mut seen_packages: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = ROOT_PACKAGES.iter().rev().map(|s| s.to_string()).collect();
    while let Some(package) = stack.pop() {
        if !seen_packages.insert(package.clone()) {
            continue;
        }
        let path = pc_dir.join(format!("{package}.pc"));
        println!("cargo:rerun-if-changed={}", path.display());
        let Some(pc) = parse_pc(&path) else {
            panic!("{} is missing: is {package} in vcpkg.json and installed?", path.display());
        };
        for flag in &pc.libs {
            if let Some(name) = flag.strip_prefix("-l") {
                order.push(name.to_string());
            } else if flag.ends_with(".lib") && !flag.starts_with('-') && !flag.starts_with('/') {
                order.push(flag.trim_end_matches(".lib").to_string());
            }
        }
        for required in pc.requires.iter().rev() {
            stack.push(required.clone());
        }
    }

    println!("cargo:rustc-link-search=native={}", lib.display());
    let mut linked: HashSet<String> = HashSet::new();
    for name in &order {
        let key = name.to_ascii_lowercase();
        if key == "m" || key == "pthread" || key == "dl" || key == "stdc++" || !linked.insert(key) {
            continue;
        }
        match [format!("{name}.lib"), format!("lib{name}.lib")].into_iter().find(|file| lib.join(file).is_file()) {
            // -bundle: the libraries stay where vcpkg put them (no copy of 900 MB of static libraries into the rlib).
            Some(file) => println!("cargo:rustc-link-lib=static:-bundle={}", file.trim_end_matches(".lib")),
            None => println!("cargo:rustc-link-lib=dylib={name}"),
        }
    }
    for name in SYSTEM_LIBS {
        if linked.insert(name.to_string()) {
            println!("cargo:rustc-link-lib=dylib={name}");
        }
    }
}
