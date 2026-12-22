//! What ConvertForm remembers between starts (`%LOCALAPPDATA%\ConvertForm\settings.json`), and the first start's
//! import of Resizer3's and AudioConverter's own settings, so people who used them keep their choices.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audio::{AudioFormat, AudioOptions, Channels};
use crate::image::{ImageOptions, OutputFormat, Resize};
use crate::input::Kind;
use crate::plan::{Existing, Layout};
use crate::video::{Preset, VideoOptions};
use crate::win::Priority;

/// Where outputs go and what happens to existing files: each tab has its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Destination {
    pub folder: PathBuf,
    pub layout: Layout,
    pub existing: Existing,
    pub name_suffix: String,
    /// Where the result is not smaller than the original, the original is copied instead.
    pub only_smaller: bool,
}

impl Destination {
    fn under(name: &str, layout: Layout, existing: Existing) -> Self {
        let base = known_folder(match name {
            "Pictures" => "Pictures",
            "Music" => "Music",
            _ => "Videos",
        });
        Self { folder: base.join("ConvertForm"), layout, existing, name_suffix: String::new(), only_smaller: false }
    }
}

impl Default for Destination {
    fn default() -> Self {
        Self::under("Pictures", Layout::KeepFolders, Existing::Replace)
    }
}

/// `%USERPROFILE%\<name>` (Pictures, Music, Videos).
fn known_folder(name: &str) -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\")).join(name)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageTab {
    pub options: ImageOptions,
    pub destination: Destination,
}

impl Default for ImageTab {
    fn default() -> Self {
        Self { options: ImageOptions::default(), destination: Destination::under("Pictures", Layout::KeepFolders, Existing::Replace) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioTab {
    pub options: AudioOptions,
    pub destination: Destination,
}

impl Default for AudioTab {
    fn default() -> Self {
        Self { options: AudioOptions::default(), destination: Destination::under("Music", Layout::KeepFolders, Existing::Rename) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoTab {
    pub preset: Preset,
    pub options: VideoOptions,
    pub destination: Destination,
}

impl Default for VideoTab {
    fn default() -> Self {
        Self { preset: Preset::Balanced, options: Preset::Balanced.options(), destination: Destination::under("Videos", Layout::KeepFolders, Existing::Rename) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub images: ImageTab,
    pub audio: AudioTab,
    pub video: VideoTab,
    /// Worker threads for images and audio; 0 = one per logical processor.
    pub threads: u32,
    pub priority: Priority,
    pub keep_dates: bool,
    pub check_updates: bool,
    /// The PC does not go to sleep while a batch runs.
    pub stay_awake: bool,
    pub tab: Kind,
    /// Window size in points.
    pub window: Option<(f32, f32)>,
    /// The originals' settings were looked for (done once).
    pub imported: bool,
    /// Versions whose "what's new" has been shown.
    pub seen_version: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            images: ImageTab::default(),
            audio: AudioTab::default(),
            video: VideoTab::default(),
            threads: 0,
            priority: Priority::BelowNormal,
            keep_dates: true,
            check_updates: true,
            stay_awake: true,
            tab: Kind::Image,
            window: None,
            imported: false,
            seen_version: String::new(),
        }
    }
}

pub fn path() -> PathBuf {
    crate::data_dir().join("settings.json")
}

/// The settings in `text`, and whether all of it was read. A value of the wrong type (a hand edit, or a setting
/// whose meaning changed) costs only itself: every other value is kept.
fn parse(text: &str) -> (Settings, bool) {
    // A UTF-8 byte order mark from a hand edit must not lose the settings.
    let Ok(file) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else {
        return (Settings::default(), false);
    };
    if let Ok(settings) = serde_json::from_value(file.clone()) {
        return (settings, true);
    }
    let mut kept = serde_json::to_value(Settings::default()).unwrap_or_default();
    keep_readable(&mut kept, "", &file);
    (serde_json::from_value(kept).unwrap_or_default(), false)
}

/// Puts each value of `file` (found at the JSON pointer `at`) into `kept` where it leaves `kept` readable as
/// Settings, field by field inside objects that do not read as a whole.
fn keep_readable(kept: &mut serde_json::Value, at: &str, file: &serde_json::Value) {
    let Some(fields) = file.as_object() else { return };
    for (key, value) in fields {
        let path = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
        let mut trial = kept.clone();
        let Some(slot) = trial.pointer_mut(&path) else { continue }; // not a setting
        *slot = value.clone();
        if serde_json::from_value::<Settings>(trial.clone()).is_ok() {
            *kept = trial;
        } else {
            keep_readable(kept, &path, value);
        }
    }
}

impl Settings {
    /// The saved settings, or the defaults (with the originals' settings imported on the first start).
    pub fn load() -> Settings {
        let file = path();
        let mut settings = match std::fs::read(&file) {
            Ok(bytes) => {
                let (settings, whole) = parse(&String::from_utf8_lossy(&bytes));
                if !whole {
                    // The next save replaces settings.json: what did not read is kept to look at.
                    let _ = std::fs::write(file.with_file_name("settings.bad.json"), &bytes);
                    crate::log::write("settings.json was partly unreadable: kept what read, the file is in settings.bad.json");
                }
                settings
            }
            Err(_) => Settings::default(),
        };
        if !settings.imported {
            settings.imported = true;
            settings.import_originals();
        }
        settings
    }

    pub fn save(&self) -> crate::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(|e| crate::Error::msg(e.to_string()))?;
        crate::util::write_atomic(&path(), text.as_bytes())
    }

    pub fn workers(&self) -> usize {
        if self.threads == 0 { crate::logical_cpus() } else { self.threads as usize }
    }

    pub fn destination(&self, kind: Kind) -> &Destination {
        match kind {
            Kind::Image => &self.images.destination,
            Kind::Audio => &self.audio.destination,
            Kind::Video => &self.video.destination,
        }
    }

    pub fn destination_mut(&mut self, kind: Kind) -> &mut Destination {
        match kind {
            Kind::Image => &mut self.images.destination,
            Kind::Audio => &mut self.audio.destination,
            Kind::Video => &mut self.video.destination,
        }
    }

    fn import_originals(&mut self) {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
        if let Some(resizer) = read_json(&local.join("Resizer3").join("settings.json")) {
            import_resizer3(&mut self.images, &resizer);
            if let Some(threads) = resizer.get("ThreadsNumber").and_then(|v| v.as_f64()).filter(|t| *t >= 1.0) {
                // Resizer3's thread count is usually the processor count; a different count was a choice.
                if threads as usize != crate::logical_cpus() {
                    self.threads = threads.min(1024.0) as u32;
                }
            }
        }
        if let Some(audio) = read_json(&local.join("AudioConverter").join("settings.json")) {
            import_audio_converter(&mut self.audio, &audio);
        }
    }
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Resizer3's settings.json (PascalCase): SaveLocation, Resolution, Quality, Format, MaxRes, WebpEffort, PngCompression.
fn import_resizer3(tab: &mut ImageTab, v: &serde_json::Value) {
    if let Some(folder) = v.get("SaveLocation").and_then(|s| s.as_str()).filter(|s| crate::plan::is_full_folder_path(Path::new(s))) {
        tab.destination.folder = PathBuf::from(folder);
    }
    let o = &mut tab.options;
    if let Some(format) = v.get("Format").and_then(|s| s.as_str()) {
        o.format = match format.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => OutputFormat::Jpeg,
            "png" => OutputFormat::Png,
            "webp" => OutputFormat::Webp,
            "bmp" => OutputFormat::Bmp,
            "gif" => OutputFormat::Gif,
            "tiff" | "tif" => OutputFormat::Tiff,
            "ico" => OutputFormat::Ico,
            _ => o.format,
        };
    }
    if let Some(q) = v.get("Quality").and_then(|q| q.as_f64()).filter(|q| (1.0..=100.0).contains(q)) {
        o.quality = q as u8;
    }
    if let Some(effort) = v.get("WebpEffort").and_then(|e| e.as_u64()).filter(|e| *e <= 6) {
        o.webp_effort = effort as u8;
    }
    if let Some(level) = v.get("PngCompression").and_then(|e| e.as_u64()).filter(|e| *e <= 9) {
        o.png_compression = level as u8;
    }
    let max = v.get("MaxRes").and_then(|m| m.as_str()).unwrap_or("Off");
    let box_size = match max {
        "4K (2160p)" => Some((3840, 2160)),
        "1440p" => Some((2560, 1440)),
        "1080p" => Some((1920, 1080)),
        _ => None,
    };
    let percent = v.get("Resolution").and_then(|r| r.as_f64()).unwrap_or(100.0);
    if let Some((w, h)) = box_size {
        o.resize = Resize::Fit;
        o.max_width = w;
        o.max_height = h;
    } else if (1.0..100.0).contains(&percent) {
        o.resize = Resize::Percent;
        o.percent = percent as f32;
    } else {
        o.resize = Resize::Keep;
    }
}

/// AudioConverter's settings.json: OutputPath, Bitrate, Format, SampleRate, BitDepth, ChannelMode, UseSourceSampleRate.
fn import_audio_converter(tab: &mut AudioTab, v: &serde_json::Value) {
    if let Some(folder) = v.get("OutputPath").and_then(|s| s.as_str()).filter(|s| crate::plan::is_full_folder_path(Path::new(s))) {
        tab.destination.folder = PathBuf::from(folder);
    }
    if v.get("OutputFolderStructure").and_then(|b| b.as_bool()) == Some(true) {
        tab.destination.layout = Layout::FullPath;
    }
    let o = &mut tab.options;
    if let Some(format) = v.get("Format").and_then(|s| s.as_str()) {
        o.format = match format.to_ascii_lowercase().as_str() {
            "mp3" => AudioFormat::Mp3,
            "aac" | "m4a" => AudioFormat::Aac,
            "flac" => AudioFormat::Flac,
            "wav" => AudioFormat::Wav,
            "ogg" => AudioFormat::Vorbis,
            "opus" => AudioFormat::Opus,
            _ => o.format,
        };
    }
    if let Some(kbps) = v.get("Bitrate").and_then(|b| b.as_u64()).filter(|b| (32..=512).contains(b)) {
        o.bitrate = kbps as u32;
        // AudioConverter's MP3 was constant bitrate.
        o.mp3_vbr = false;
    }
    if v.get("UseSourceSampleRate").and_then(|b| b.as_bool()) == Some(false)
        && let Some(rate) = v.get("SampleRate").and_then(|r| r.as_str()).and_then(|r| r.parse::<u32>().ok())
    {
        o.sample_rate = rate;
    }
    if let Some(bits) = v.get("BitDepth").and_then(|b| b.as_str()).and_then(|b| b.parse::<u32>().ok()).filter(|b| matches!(b, 16 | 24 | 32)) {
        o.bit_depth = bits;
    }
    o.channels = match v.get("ChannelMode").and_then(|c| c.as_str()).unwrap_or("") {
        "Mono" => Channels::Mono,
        "Stereo" => Channels::Stereo,
        _ => Channels::Keep,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_tolerate_unknown_fields() {
        let settings = Settings::default();
        let text = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back, settings);
        let partial: Settings = serde_json::from_str(r#"{"threads": 8, "someday": true, "images": {"options": {"quality": 70}}}"#).unwrap();
        assert_eq!(partial.threads, 8);
        assert_eq!(partial.images.options.quality, 70);
        assert_eq!(partial.images.options.format, OutputFormat::Webp);
    }

    #[test]
    fn a_value_of_the_wrong_type_loses_only_itself() {
        let (settings, whole) = parse(r#"{"threads": 8, "imported": true, "keep_dates": "yes", "images": {"options": {"quality": "high", "percent": 50.0}}}"#);
        assert!(!whole);
        assert_eq!((settings.threads, settings.imported, settings.keep_dates), (8, true, true));
        assert_eq!(settings.images.options.percent, 50.0);
        assert_eq!(settings.images.options.quality, ImageOptions::default().quality);
        assert_eq!(parse("not json"), (Settings::default(), false));
        assert_eq!(parse(&serde_json::to_string(&settings).unwrap()), (settings, true));
    }

    #[test]
    fn resizer3_settings_carry_over() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"SaveLocation":"C:\\imgCsharp","ThreadsNumber":32,"Resolution":100,"Quality":50,"Format":"jpg","MaxRes":"1440p","WebpEffort":3,"PngCompression":9}"#,
        )
        .unwrap();
        let mut tab = ImageTab::default();
        import_resizer3(&mut tab, &v);
        assert_eq!(tab.destination.folder, PathBuf::from("C:\\imgCsharp"));
        assert_eq!((tab.options.format, tab.options.quality, tab.options.webp_effort, tab.options.png_compression), (OutputFormat::Jpeg, 50, 3, 9));
        assert_eq!((tab.options.resize, tab.options.max_width, tab.options.max_height), (Resize::Fit, 2560, 1440));
        let pct: serde_json::Value = serde_json::from_str(r#"{"Resolution":50,"MaxRes":"Off"}"#).unwrap();
        import_resizer3(&mut tab, &pct);
        assert_eq!((tab.options.resize, tab.options.percent), (Resize::Percent, 50.0));
    }

    #[test]
    fn audio_converter_settings_carry_over() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"OutputPath":"C:\\music","Bitrate":128,"Threads":32,"Format":"flac","SampleRate":"8000","BitDepth":"16","ChannelMode":"Preserve","UseSourceSampleRate":true,"OutputFolderStructure":false}"#,
        )
        .unwrap();
        let mut tab = AudioTab::default();
        import_audio_converter(&mut tab, &v);
        assert_eq!(tab.destination.folder, PathBuf::from("C:\\music"));
        assert_eq!(tab.options.format, AudioFormat::Flac);
        assert_eq!(tab.options.sample_rate, 0, "the source rate was kept");
        assert_eq!(tab.options.bit_depth, 16);
        assert_eq!(tab.options.channels, Channels::Keep);
    }
}
