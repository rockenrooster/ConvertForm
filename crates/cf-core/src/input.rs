//! What can be converted, and gathering it from dropped files and folders. Folders are walked in parallel (a folder of
//! tens of thousands of photos is listed in a moment); each file keeps its path relative to the dropped folder, with
//! the folder's own name in front, which the output keeps (as Resizer3 does).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize, PartialOrd, Ord)]
pub enum Kind {
    Image,
    Audio,
    Video,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Image, Kind::Audio, Kind::Video];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Image => "Images",
            Kind::Audio => "Audio",
            Kind::Video => "Video",
        }
    }

    pub fn noun(self, count: usize) -> &'static str {
        match (self, count) {
            (Kind::Image, 1) => "image",
            (Kind::Image, _) => "images",
            (Kind::Audio, 1) => "audio file",
            (Kind::Audio, _) => "audio files",
            (Kind::Video, 1) => "video",
            (Kind::Video, _) => "videos",
        }
    }
}

/// Still images ConvertForm reads.
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jfif", "jpe", "png", "apng", "webp", "heic", "heif", "hif", "avif", "jxl", "bmp", "dib", "gif", "tif", "tiff", "ico", "tga", "qoi",
    "ppm", "pgm", "pbm", "pam", "pnm",
];

/// Audio files (FFmpeg decides in the end: a file that opens with an audio stream is converted).
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "wave", "w64", "aac", "m4a", "m4b", "m4r", "alac", "ogg", "oga", "opus", "spx", "wma", "aiff", "aif", "aifc", "ape", "wv", "tta",
    "ac3", "eac3", "ec3", "dts", "dtshd", "thd", "mlp", "mka", "mp2", "mpa", "amr", "awb", "au", "snd", "caf", "dsf", "dff", "mpc", "ra", "voc", "8svx",
    "gsm", "xm", "mod", "s3m", "it",
];

/// Video files.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "mov", "qt", "avi", "wmv", "asf", "flv", "f4v", "ts", "mts", "m2ts", "m2t", "tp", "trp", "mpg", "mpeg", "mpe", "m1v",
    "m2v", "mpv", "vob", "evo", "3gp", "3g2", "ogv", "ogm", "divx", "xvid", "rm", "rmvb", "nut", "mxf", "y4m", "wtv", "dvr-ms", "dv", "hevc", "h264",
    "264", "265", "av1", "ivf", "obu", "vp9", "gxf", "bik",
];

fn is_in(table: &[&str], ext: &str) -> bool {
    table.iter().any(|known| known.eq_ignore_ascii_case(ext))
}

/// The kind a file's extension says it is.
pub fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?;
    if is_in(IMAGE_EXTENSIONS, ext) {
        Some(Kind::Image)
    } else if is_in(AUDIO_EXTENSIONS, ext) {
        Some(Kind::Audio)
    } else if is_in(VIDEO_EXTENSIONS, ext) {
        Some(Kind::Video)
    } else {
        None
    }
}

/// One file to convert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputFile {
    pub path: PathBuf,
    /// Where it goes under the output folder: `Trip\Day1\image.jpg` for a file found in a dropped `Trip` folder, the
    /// file name alone for a dropped file.
    pub relative: PathBuf,
    pub size: u64,
    pub kind: Kind,
}

/// Never an input: one of our own unfinished outputs (`name.cftmp.ext`), or the `._name` file a Mac leaves beside
/// every file on USB drives and network shares (its attributes, under the same extension).
fn is_ignored(name: &str) -> bool {
    name.starts_with("._") || name.to_ascii_lowercase().contains(".cftmp.")
}

/// Expands dropped files and folders (recursively) into the files `accept` wants, folders in name order. Folders that
/// cannot be read are skipped; linked folders (junctions, symbolic links) are not followed, so a loop cannot trap it.
pub fn collect(items: &[PathBuf], accept: &(dyn Fn(Kind) -> bool + Sync), cancel: &AtomicBool) -> Vec<InputFile> {
    let mut out = Vec::new();
    for item in items {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(meta) = std::fs::metadata(item) else { continue };
        if meta.is_dir() {
            let top = item.file_name().map(PathBuf::from).unwrap_or_default();
            let found = Mutex::new(Vec::new());
            rayon::scope(|scope| walk(scope, item.clone(), top, accept, cancel, &found));
            let mut found = found.into_inner().unwrap_or_default();
            found.sort_by_cached_key(|f: &InputFile| f.relative.to_string_lossy().to_lowercase());
            out.extend(found);
        } else if let Some(kind) = kind_of(item).filter(|k| accept(*k)) {
            let name = item.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !is_ignored(&name) {
                out.push(InputFile { path: item.clone(), relative: PathBuf::from(name), size: meta.len(), kind });
            }
        }
    }
    out
}

fn walk<'s>(
    scope: &rayon::Scope<'s>,
    dir: PathBuf,
    relative: PathBuf,
    accept: &'s (dyn Fn(Kind) -> bool + Sync),
    cancel: &'s AtomicBool,
    found: &'s Mutex<Vec<InputFile>>,
) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    let mut local = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else { continue };
        let name = entry.file_name();
        if file_type.is_dir() {
            let (sub, rel) = (entry.path(), relative.join(&name));
            scope.spawn(move |scope| walk(scope, sub, rel, accept, cancel, found));
        } else if file_type.is_file() {
            let path = entry.path();
            let Some(kind) = kind_of(&path).filter(|k| accept(*k)) else { continue };
            if is_ignored(&name.to_string_lossy()) {
                continue;
            }
            // On Windows the directory listing already carries the size: no extra call per file.
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            local.push(InputFile { path, relative: relative.join(&name), size, kind });
        }
    }
    if !local.is_empty()
        && let Ok(mut all) = found.lock()
    {
        all.extend(local);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_leftovers_and_our_own_unfinished_files_are_never_inputs() {
        for name in ["._IMG_0001.jpg", "photo.cftmp.webp", "photo.CFTMP.jpg"] {
            assert!(is_ignored(name), "{name}");
        }
        for name in ["IMG_0001.jpg", ".hidden.jpg", "a._b.jpg", "_.jpg"] {
            assert!(!is_ignored(name), "{name}");
        }
    }

    #[test]
    fn kinds_come_from_extensions() {
        assert_eq!(kind_of(Path::new("a.JPG")), Some(Kind::Image));
        assert_eq!(kind_of(Path::new("a.heic")), Some(Kind::Image));
        assert_eq!(kind_of(Path::new("a.flac")), Some(Kind::Audio));
        assert_eq!(kind_of(Path::new("a.MKV")), Some(Kind::Video));
        assert_eq!(kind_of(Path::new("a.txt")), None);
        assert_eq!(kind_of(Path::new("noext")), None);
    }

    #[test]
    fn folders_keep_their_name_and_layout() {
        let root = std::env::temp_dir().join(format!("cf-input-test-{}", std::process::id()));
        let trip = root.join("Trip");
        std::fs::create_dir_all(trip.join("Day1")).unwrap();
        std::fs::write(trip.join("Day1").join("b.jpg"), b"12345").unwrap();
        std::fs::write(trip.join("a.png"), b"1").unwrap();
        std::fs::write(trip.join("song.mp3"), b"1").unwrap();
        std::fs::write(trip.join("notes.txt"), b"1").unwrap();
        std::fs::write(trip.join("x.cftmp.jpg"), b"1").unwrap();
        let loose = root.join("loose.webp");
        std::fs::write(&loose, b"12").unwrap();

        let cancel = AtomicBool::new(false);
        let images = collect(&[trip.clone(), loose.clone(), root.join("missing.jpg")], &|k| k == Kind::Image, &cancel);
        let rel: Vec<String> = images.iter().map(|f| f.relative.to_string_lossy().into_owned()).collect();
        assert_eq!(rel, vec!["Trip\\a.png", "Trip\\Day1\\b.jpg", "loose.webp"]);
        assert_eq!(images[1].size, 5);
        let all = collect(std::slice::from_ref(&trip), &|_| true, &cancel);
        assert_eq!(all.len(), 3);
        assert!(all.iter().any(|f| f.kind == Kind::Audio));
        let _ = std::fs::remove_dir_all(&root);
    }
}
