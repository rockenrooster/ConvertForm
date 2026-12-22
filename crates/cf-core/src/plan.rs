//! Where each output goes, decided for the whole batch before any work starts (Resizer3's OutputPlanner, with
//! AudioConverter's choices added):
//!
//! - an input is never overwritten: an output whose path is its own input gets " (converted)";
//! - outputs that would share a name, or land on another input, get " (2)", " (3)", ... in list order;
//! - an output that exists already is replaced, skipped, or kept beside a new name, as the batch says.
//!
//! The planner compares path strings; the converters check file identity again before replacing an existing file,
//! which catches an input reached through another path (mapped drive or UNC, `subst`, junction, link).

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf, Prefix};

use serde::{Deserialize, Serialize};

use crate::input::InputFile;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Layout {
    /// Under the output folder, keeping each dropped folder's name and layout.
    #[default]
    KeepFolders,
    /// Under the output folder, the whole original path without its drive (`D:\Photos\Trip\a.jpg` -> `Photos\Trip`).
    FullPath,
    /// Every file directly in the output folder.
    Flat,
    /// Beside each original; the output folder is not used.
    BesideOriginal,
}

impl Layout {
    pub const ALL: [Layout; 4] = [Layout::KeepFolders, Layout::FullPath, Layout::Flat, Layout::BesideOriginal];

    pub fn label(self) -> &'static str {
        match self {
            Layout::KeepFolders => "Keep dropped folders",
            Layout::FullPath => "Full original path",
            Layout::Flat => "All in one folder",
            Layout::BesideOriginal => "Next to the originals",
        }
    }
}

/// What to do when an output file exists already (never an input: inputs are always safe).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Existing {
    /// Replace it with the new output.
    #[default]
    Replace,
    /// Leave it, and count the file as done (re-running a big batch resumes where it stopped).
    Skip,
    /// Keep it, and give the new output a numbered name.
    Rename,
}

impl Existing {
    pub const ALL: [Existing; 3] = [Existing::Replace, Existing::Skip, Existing::Rename];

    pub fn label(self) -> &'static str {
        match self {
            Existing::Replace => "Replace",
            Existing::Skip => "Skip",
            Existing::Rename => "Keep both",
        }
    }
}

pub struct PlanOptions<'a> {
    pub root: &'a Path,
    pub layout: Layout,
    pub existing: Existing,
    /// The output extension, without the dot ("webp").
    pub extension: &'a str,
    /// Added to each output's file name before the extension ("_web"); usually empty.
    pub name_suffix: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Convert,
    /// The output exists and the batch skips existing outputs.
    SkipExisting,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    /// Index into the inputs given to [plan].
    pub input: usize,
    pub output: PathBuf,
    pub action: Action,
    /// The output was given another name than the plain one (so the user can be told).
    pub renamed: bool,
}

/// The first character of `text` that Windows does not take in a file name (a colon would even write the output into
/// a hidden stream of another file).
pub fn bad_name_char(text: &str) -> Option<char> {
    text.chars().find(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control())
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The path below the root for [Layout::FullPath]: the drive or `\\server\share` removed, colons dropped.
fn without_root(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part.to_string_lossy().replace(':', "")),
        }
    }
    out
}

/// The output path a file would get before collisions are handled.
pub fn output_path(input: &InputFile, options: &PlanOptions) -> PathBuf {
    let stem = input.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = format!("{stem}{}.{}", options.name_suffix, options.extension);
    match options.layout {
        Layout::KeepFolders => {
            let dir = input.relative.parent().map(without_root).unwrap_or_default();
            options.root.join(dir).join(name)
        }
        Layout::FullPath => {
            let dir = absolute(&input.path).parent().map(without_root).unwrap_or_default();
            options.root.join(dir).join(name)
        }
        Layout::Flat => options.root.join(name),
        Layout::BesideOriginal => absolute(&input.path).parent().map(|p| p.join(&name)).unwrap_or_else(|| PathBuf::from(&name)),
    }
}

/// `dir\name (n).ext`, with `label` in the brackets' place for n = 0 (" (converted)").
fn numbered(path: &Path, label: &str) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = match path.extension() {
        Some(ext) => format!("{stem} ({label}).{}", ext.to_string_lossy()),
        None => format!("{stem} ({label})"),
    };
    path.with_file_name(name)
}

/// Plans every input's output. `exists` says whether a file is already there (the file system in real use).
pub fn plan(inputs: &[InputFile], options: &PlanOptions, exists: &dyn Fn(&Path) -> bool) -> Vec<Planned> {
    let input_keys: HashSet<String> = inputs.iter().map(|i| key(&absolute(&i.path))).collect();
    let mut taken: HashSet<String> = HashSet::with_capacity(inputs.len());
    let mut next_number: HashMap<String, u32> = HashMap::new();
    let mut out = Vec::with_capacity(inputs.len());

    for (index, input) in inputs.iter().enumerate() {
        let own = key(&absolute(&input.path));
        let mut path = absolute(&output_path(input, options));
        let mut renamed = false;

        if key(&path) == own {
            path = numbered(&path, "converted");
            renamed = true;
        }

        let free = |candidate: &Path, taken: &HashSet<String>, check_disk: bool| {
            let k = key(candidate);
            k != own && !input_keys.contains(&k) && !taken.contains(&k) && !(check_disk && exists(candidate))
        };

        if !free(&path, &taken, false) {
            path = next_free(&path, &mut next_number, |candidate| free(candidate, &taken, options.existing == Existing::Rename));
            renamed = true;
        }

        let mut action = Action::Convert;
        if exists(&path) {
            match options.existing {
                Existing::Replace => {}
                Existing::Skip => action = Action::SkipExisting,
                Existing::Rename => {
                    path = next_free(&path, &mut next_number, |candidate| free(candidate, &taken, true));
                    renamed = true;
                }
            }
        }
        taken.insert(key(&path));
        out.push(Planned { input: index, output: path, action, renamed });
    }
    out
}

fn next_free(path: &Path, next_number: &mut HashMap<String, u32>, is_free: impl Fn(&Path) -> bool) -> PathBuf {
    let base = key(path);
    let mut n = next_number.get(&base).copied().unwrap_or(2);
    loop {
        let candidate = numbered(path, &n.to_string());
        n += 1;
        if is_free(&candidate) {
            next_number.insert(base, n);
            return candidate;
        }
    }
}

/// True when `path` is a drive or UNC path ("C:\img", "\\server\share\img"): the only kind of output folder accepted.
pub fn is_full_folder_path(path: &Path) -> bool {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => {
            matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) | Prefix::VerbatimUNC(..)) && path.has_root()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Kind;

    fn file(path: &str, relative: &str) -> InputFile {
        InputFile { path: PathBuf::from(path), relative: PathBuf::from(relative), size: 1, kind: Kind::Image }
    }

    fn options(layout: Layout, existing: Existing) -> PlanOptions<'static> {
        PlanOptions { root: Path::new("C:\\img"), layout, existing, extension: "webp", name_suffix: "" }
    }

    fn outputs(plan: &[Planned]) -> Vec<String> {
        plan.iter().map(|p| p.output.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn characters_a_name_cannot_have_are_found() {
        assert_eq!(bad_name_char("-web (small) é"), None);
        assert_eq!((bad_name_char("a:b"), bad_name_char("..\\x"), bad_name_char("a/b")), (Some(':'), Some('\\'), Some('/')));
    }

    #[test]
    fn dropped_folders_keep_their_layout() {
        let inputs = [file("D:\\Photos\\Trip\\Day1\\image.heic", "Trip\\Day1\\image.heic"), file("D:\\Photos\\image.heic", "image.heic")];
        let plan = plan(&inputs, &options(Layout::KeepFolders, Existing::Replace), &|_| false);
        assert_eq!(outputs(&plan), vec!["C:\\img\\Trip\\Day1\\image.webp", "C:\\img\\image.webp"]);
        assert!(plan.iter().all(|p| p.action == Action::Convert && !p.renamed));
    }

    #[test]
    fn full_path_drops_the_drive_and_share() {
        let inputs = [file("D:\\Photos\\Trip\\image.heic", "image.heic"), file("\\\\server\\share\\a\\b.jpg", "b.jpg")];
        let plan = plan(&inputs, &options(Layout::FullPath, Existing::Replace), &|_| false);
        assert_eq!(outputs(&plan), vec!["C:\\img\\Photos\\Trip\\image.webp", "C:\\img\\a\\b.webp"]);
    }

    #[test]
    fn same_names_are_numbered_in_list_order() {
        let inputs = [file("D:\\a\\x.jpg", "x.jpg"), file("D:\\a\\x.png", "x.png"), file("E:\\b\\x.jpg", "x.jpg")];
        let plan = plan(&inputs, &options(Layout::Flat, Existing::Replace), &|_| false);
        assert_eq!(outputs(&plan), vec!["C:\\img\\x.webp", "C:\\img\\x (2).webp", "C:\\img\\x (3).webp"]);
        assert_eq!(plan.iter().map(|p| p.renamed).collect::<Vec<_>>(), vec![false, true, true]);
    }

    #[test]
    fn an_input_is_never_an_output() {
        // Same folder and format: the output gets " (converted)".
        let inputs = [file("C:\\img\\a.webp", "a.webp")];
        let plan1 = plan(&inputs, &options(Layout::Flat, Existing::Replace), &|_| true);
        assert_eq!(outputs(&plan1), vec!["C:\\img\\a (converted).webp"]);
        // An output that is another input of the batch is numbered.
        let inputs = [file("C:\\img\\src\\b.jpg", "b.jpg"), file("C:\\img\\b.webp", "b.webp")];
        let plan2 = plan(&inputs, &options(Layout::Flat, Existing::Replace), &|_| false);
        assert_eq!(outputs(&plan2)[0], "C:\\img\\b (2).webp");
    }

    #[test]
    fn existing_outputs_follow_the_choice() {
        let inputs = [file("D:\\a\\x.jpg", "x.jpg")];
        let exists = |p: &Path| p == Path::new("C:\\img\\x.webp") || p == Path::new("C:\\img\\x (2).webp");
        let replace = plan(&inputs, &options(Layout::Flat, Existing::Replace), &exists);
        assert_eq!((outputs(&replace)[0].as_str(), &replace[0].action), ("C:\\img\\x.webp", &Action::Convert));
        let skip = plan(&inputs, &options(Layout::Flat, Existing::Skip), &exists);
        assert_eq!(skip[0].action, Action::SkipExisting);
        let rename = plan(&inputs, &options(Layout::Flat, Existing::Rename), &exists);
        assert_eq!(outputs(&rename), vec!["C:\\img\\x (3).webp"]);
    }

    #[test]
    fn beside_the_original_and_suffixes() {
        let inputs = [file("D:\\Music\\song.flac", "song.flac")];
        let mut o = options(Layout::BesideOriginal, Existing::Replace);
        o.extension = "mp3";
        assert_eq!(outputs(&plan(&inputs, &o, &|_| false)), vec!["D:\\Music\\song.mp3"]);
        o.extension = "flac";
        assert_eq!(outputs(&plan(&inputs, &o, &|_| false)), vec!["D:\\Music\\song (converted).flac"]);
        o.name_suffix = "_small";
        assert_eq!(outputs(&plan(&inputs, &o, &|_| false)), vec!["D:\\Music\\song_small.flac"]);
    }

    #[test]
    fn output_folders_must_be_full_paths() {
        assert!(is_full_folder_path(Path::new("C:\\img")));
        assert!(is_full_folder_path(Path::new("\\\\server\\share\\img")));
        assert!(!is_full_folder_path(Path::new("img")));
        assert!(!is_full_folder_path(Path::new("C:img")));
        assert!(!is_full_folder_path(Path::new("\\img")));
    }
}
