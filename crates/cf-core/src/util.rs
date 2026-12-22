//! Small helpers: sizes and times for people, and file writing that never leaves a half-written file behind.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::Result;

/// "1.4 GB", "980 KB", "12 bytes".
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return if bytes == 1 { "1 byte".into() } else { format!("{bytes} bytes") };
    }
    let mut value = bytes as f64;
    let mut unit = "";
    for name in UNITS {
        value /= 1024.0;
        unit = name;
        if value < 1000.0 {
            break;
        }
    }
    if value < 10.0 { format!("{value:.2} {unit}") } else if value < 100.0 { format!("{value:.1} {unit}") } else { format!("{value:.0} {unit}") }
}

/// "0:07", "12:34", "1:02:03".
pub fn human_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (h, m, s) = (seconds / 3600, (seconds / 60) % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// The same as [human_duration] with tenths below a minute ("4.2 s"), for short work.
pub fn human_elapsed(duration: Duration) -> String {
    if duration < Duration::from_secs(60) { format!("{:.1} s", duration.as_secs_f64()) } else { human_duration(duration) }
}

/// A position in a video for people: "0:07", "1:30.5", "1:02:03".
pub fn clock(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let whole = human_duration(Duration::from_secs(tenths / 10));
    if tenths % 10 == 0 { whole } else { format!("{whole}.{}", tenths % 10) }
}

/// "90", "1:30", "1:02:03.5" as seconds; None when the text is not a time.
pub fn parse_time(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut seconds = 0.0;
    for part in parts {
        let value: f64 = part.trim().parse().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        seconds = seconds * 60.0 + value;
    }
    Some(seconds).filter(|s| s.is_finite())
}

/// A file's extension, lower case, without the dot ("" when there is none).
pub fn extension_lower(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// `C:\out\photo.jpg` -> `C:\out\photo.cftmp.jpg`: the temporary name an output is written under. It keeps the final
/// extension (encoders and muxers that guess the format from the name still see the right one) and sits in the same
/// folder (the final rename never crosses volumes).
pub fn temp_path_for(output: &Path) -> PathBuf {
    let stem = output.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = match output.extension() {
        Some(ext) => format!("{stem}.cftmp.{}", ext.to_string_lossy()),
        None => format!("{stem}.cftmp"),
    };
    output.with_file_name(name)
}

/// Moves a finished temporary file over the final path. Retries briefly while a virus scanner or the indexer holds
/// one of them.
pub fn commit_temp(temp: &Path, output: &Path) -> Result<()> {
    let mut attempt = 0u64;
    loop {
        match std::fs::rename(temp, output) {
            Ok(()) => return Ok(()),
            Err(error) if attempt < 8 && matches!(error.raw_os_error(), Some(5) | Some(32) | Some(33)) => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(25 * attempt));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Writes `bytes` to `output` through a temporary file in the same folder, so a failure never leaves a truncated file
/// or destroys an older one.
pub fn write_atomic(output: &Path, bytes: &[u8]) -> Result<()> {
    let temp = temp_path_for(output);
    if let Err(error) = std::fs::write(&temp, bytes) {
        let _ = std::fs::remove_file(&temp);
        return Err(error.into());
    }
    commit_temp(&temp, output).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// One line of an error message: line breaks become "; " (FFmpeg and libraries write several).
pub fn one_line(message: &str) -> String {
    message.split(['\r', '\n']).map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_well() {
        assert_eq!(human_bytes(0), "0 bytes");
        assert_eq!(human_bytes(1), "1 byte");
        assert_eq!(human_bytes(999), "999 bytes");
        assert_eq!(human_bytes(1536), "1.50 KB");
        assert_eq!(human_bytes(15 * 1024 * 1024), "15.0 MB");
        assert_eq!(human_bytes(500 * 1024 * 1024), "500 MB");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn durations_read_well() {
        assert_eq!(human_duration(Duration::from_secs(7)), "0:07");
        assert_eq!(human_duration(Duration::from_secs(754)), "12:34");
        assert_eq!(human_duration(Duration::from_secs(3723)), "1:02:03");
        assert_eq!(human_elapsed(Duration::from_millis(4210)), "4.2 s");
    }

    #[test]
    fn times_read_and_write() {
        assert_eq!(parse_time("90"), Some(90.0));
        assert_eq!(parse_time(" 1:30 "), Some(90.0));
        assert_eq!(parse_time("1:02:03.5"), Some(3723.5));
        assert_eq!(parse_time(""), None);
        assert_eq!(parse_time("1:x"), None);
        assert_eq!(parse_time("-5"), None);
        assert_eq!(parse_time("1:2:3:4"), None);
        assert_eq!(clock(90.0), "1:30");
        assert_eq!(clock(7.46), "0:07.5");
        assert_eq!(clock(59.96), "1:00");
    }

    #[test]
    fn temporary_names_keep_the_extension() {
        assert_eq!(temp_path_for(Path::new("C:\\out\\a.b.jpg")), PathBuf::from("C:\\out\\a.b.cftmp.jpg"));
        assert_eq!(temp_path_for(Path::new("C:\\out\\noext")), PathBuf::from("C:\\out\\noext.cftmp"));
    }

    #[test]
    fn atomic_writes_replace_and_clean_up() {
        let dir = std::env::temp_dir().join(format!("cf-util-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("x.bin");
        write_atomic(&out, b"one").unwrap();
        write_atomic(&out, b"two").unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"two");
        assert!(!temp_path_for(&out).exists());
        assert!(write_atomic(&dir.join("missing").join("x.bin"), b"x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn messages_become_one_line() {
        assert_eq!(one_line("a\r\n\r\n b \nc"), "a; b; c");
    }
}
