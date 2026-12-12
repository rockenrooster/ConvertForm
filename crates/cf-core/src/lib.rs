//! ConvertForm's engine. The app crate draws the window; everything that converts, plans, remembers or updates is here,
//! so it can be tested and driven headless (`ConvertForm.exe convert ...`).

pub mod audio;
pub mod batch;
pub mod engine;
pub mod error;
pub mod image;
pub mod input;
pub mod log;
pub mod media;
pub mod plan;
pub mod settings;
pub mod update;
pub mod util;
pub mod video;
pub mod win;

pub use error::{Error, Result};

/// The app's name where people see it: window title, installer, Start menu.
pub const PRODUCT_NAME: &str = "ConvertForm";
/// The same without spaces: the executable, folders, the single-instance mutex, the update channel.
pub const PRODUCT_ID: &str = "ConvertForm";
/// x.y.z.w, from the repository's VERSION file.
pub const VERSION: &str = env!("CONVERTFORM_VERSION");

/// A development instance (`CONVERTFORM_DEV=name`): its own data folder, single-instance name and title, and no
/// automatic update checks, so builds under test run beside the installed copy without touching it.
pub fn dev_instance() -> Option<String> {
    std::env::var("CONVERTFORM_DEV").ok().map(|name| name.trim().to_string()).filter(|name| {
        !name.is_empty() && name.len() <= 32 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// `%LOCALAPPDATA%\ConvertForm` (or `ConvertForm-dev-<name>` for a development instance). Created on first use.
pub fn data_dir() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let name = match dev_instance() {
        Some(dev) => format!("{PRODUCT_ID}-dev-{dev}"),
        // Unit tests (and the live update test) keep away from a real installation's folder.
        None if cfg!(test) => format!("{PRODUCT_ID}-dev-tests"),
        None => PRODUCT_ID.to_string(),
    };
    let dir = base.join(name);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// How many logical processors this machine has (at least 1).
pub fn logical_cpus() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).max(1)
}
