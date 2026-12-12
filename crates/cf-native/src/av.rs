//! FFmpeg: media facts, audio conversion in process, loudness, thumbnails, and the ffmpeg program itself (fftools,
//! run by the video worker processes).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::null_mut;

use crate::{CfImage, ErrBuf, Image, Result};

#[repr(C)]
struct CfAudioJob {
    input: *const c_char,
    output: *const c_char,
    muxer: *const c_char,
    encoder: *const c_char,
    bit_rate: i64,
    vbr_quality: c_int,
    compression_level: c_int,
    sample_rate: c_int,
    channels: c_int,
    bits: c_int,
    gain_db: f64,
    copy_metadata: c_int,
    copy_cover: c_int,
    resampler_soxr: c_int,
    threads: c_int,
    encoder_options: *const c_char,
    muxer_options: *const c_char,
}

type ProgressFn = unsafe extern "C" fn(ctx: *mut c_void, fraction: f64) -> c_int;

unsafe extern "C" {
    fn cf_free(p: *mut c_void);
    fn cf_av_probe_json(path: *const c_char, json: *mut *mut c_char, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_av_thumbnail(path: *const c_char, at: f64, max_w: u32, max_h: u32, out: *mut CfImage, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_audio_transcode(job: *const CfAudioJob, progress: Option<ProgressFn>, ctx: *mut c_void, warnings: *mut c_int, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_audio_measure(
        input: *const c_char,
        threads: c_int,
        progress: Option<ProgressFn>,
        ctx: *mut c_void,
        lufs: *mut f64,
        true_peak: *mut f64,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn cf_av_quiet();
    fn cf_av_has_encoder(name: *const c_char) -> c_int;
    fn cf_av_has_muxer(name: *const c_char) -> c_int;
    fn cf_av_version() -> *const c_char;
    fn cf_ffmpeg_main(argc: c_int, argv: *mut *mut c_char) -> c_int;
    fn fflush(stream: *mut c_void) -> c_int;
}

fn c_string(text: &str) -> Result<CString> {
    CString::new(text).map_err(|_| "A path or option contains a NUL character.".to_string())
}

/// The streams and container of a media file, as JSON (see `cf_av_probe_json` for the fields).
pub fn probe_json(path: &str) -> Result<String> {
    let path = c_string(path)?;
    let mut json: *mut c_char = null_mut();
    let mut err = ErrBuf::new();
    if unsafe { cf_av_probe_json(path.as_ptr(), &mut json, err.ptr(), err.len()) } != 0 || json.is_null() {
        return Err(err.text("Not a readable media file."));
    }
    let text = unsafe { CStr::from_ptr(json) }.to_string_lossy().into_owned();
    unsafe { cf_free(json.cast()) };
    Ok(text)
}

/// A picture from a video (at `at` of its length) or its cover art, as RGBA, fitted into max_w x max_h.
pub fn thumbnail(path: &str, at: f64, max_w: u32, max_h: u32) -> Result<Image> {
    let path = c_string(path)?;
    let mut image = CfImage::empty();
    let mut err = ErrBuf::new();
    if unsafe { cf_av_thumbnail(path.as_ptr(), at, max_w, max_h, &mut image, err.ptr(), err.len()) } != 0 {
        return Err(err.text("No picture could be read."));
    }
    Ok(image.into_image())
}

/// Silences FFmpeg's own log in this process (in-process work reports its errors itself). Not for the worker.
pub fn quiet() {
    unsafe { cf_av_quiet() };
}

pub fn has_encoder(name: &str) -> bool {
    c_string(name).is_ok_and(|n| unsafe { cf_av_has_encoder(n.as_ptr()) } != 0)
}

pub fn has_muxer(name: &str) -> bool {
    c_string(name).is_ok_and(|n| unsafe { cf_av_has_muxer(n.as_ptr()) } != 0)
}

/// FFmpeg's version string ("n8.0.1").
pub fn version() -> String {
    let text = unsafe { cf_av_version() };
    if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() }
}

/// One audio conversion.
#[derive(Clone, Debug, Default)]
pub struct AudioJob {
    pub input: String,
    pub output: String,
    pub muxer: String,
    /// An FFmpeg encoder name, or "copy" to change only the container.
    pub encoder: String,
    pub bit_rate: i64,
    pub vbr_quality: Option<i32>,
    pub compression_level: Option<i32>,
    pub sample_rate: u32,
    pub channels: u32,
    pub bits: u32,
    pub gain_db: f64,
    pub copy_metadata: bool,
    pub copy_cover: bool,
    pub soxr: bool,
    pub threads: u32,
    pub encoder_options: String,
    pub muxer_options: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Converted; the number of damaged packets that were skipped.
    Done { damaged: u32 },
    Canceled,
}

struct Callback<'a> {
    progress: &'a mut dyn FnMut(f64) -> bool,
}

/// Calls the Rust progress closure; a panic in it cancels instead of unwinding into C.
unsafe extern "C" fn progress_trampoline(ctx: *mut c_void, fraction: f64) -> c_int {
    let callback = unsafe { &mut *(ctx as *mut Callback) };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (callback.progress)(fraction))) {
        Ok(keep_going) => (!keep_going) as c_int,
        Err(_) => 1,
    }
}

/// Converts one audio file. `progress(fraction)` is called often (a negative fraction means the length is unknown);
/// it returns false to cancel.
pub fn audio_transcode(job: &AudioJob, progress: &mut dyn FnMut(f64) -> bool) -> Result<Outcome> {
    let input = c_string(&job.input)?;
    let output = c_string(&job.output)?;
    let muxer = c_string(&job.muxer)?;
    let encoder = c_string(&job.encoder)?;
    let encoder_options = c_string(&job.encoder_options)?;
    let muxer_options = c_string(&job.muxer_options)?;
    let native = CfAudioJob {
        input: input.as_ptr(),
        output: output.as_ptr(),
        muxer: muxer.as_ptr(),
        encoder: encoder.as_ptr(),
        bit_rate: job.bit_rate,
        vbr_quality: job.vbr_quality.unwrap_or(-1),
        compression_level: job.compression_level.unwrap_or(-1),
        sample_rate: job.sample_rate as c_int,
        channels: job.channels as c_int,
        bits: job.bits as c_int,
        gain_db: job.gain_db,
        copy_metadata: job.copy_metadata as c_int,
        copy_cover: job.copy_cover as c_int,
        resampler_soxr: job.soxr as c_int,
        threads: job.threads.max(1) as c_int,
        encoder_options: encoder_options.as_ptr(),
        muxer_options: muxer_options.as_ptr(),
    };
    let mut callback = Callback { progress };
    let mut warnings: c_int = 0;
    let mut err = ErrBuf::new();
    let rc = unsafe {
        cf_audio_transcode(&native, Some(progress_trampoline), (&mut callback as *mut Callback).cast(), &mut warnings, err.ptr(), err.len())
    };
    match rc {
        0 => Ok(Outcome::Done { damaged: warnings.max(0) as u32 }),
        1 => Ok(Outcome::Canceled),
        _ => Err(err.text("The conversion failed.")),
    }
}

/// Integrated loudness (LUFS) and true peak (dBTP) of a file's audio; None when canceled.
pub fn measure_loudness(input: &str, progress: &mut dyn FnMut(f64) -> bool) -> Result<Option<(f64, f64)>> {
    let input = c_string(input)?;
    let mut callback = Callback { progress };
    let (mut lufs, mut peak) = (0.0f64, 0.0f64);
    let mut err = ErrBuf::new();
    let rc = unsafe {
        cf_audio_measure(input.as_ptr(), 1, Some(progress_trampoline), (&mut callback as *mut Callback).cast(), &mut lufs, &mut peak, err.ptr(), err.len())
    };
    match rc {
        0 => Ok(Some((lufs, peak))),
        1 => Ok(None),
        _ => Err(err.text("The loudness could not be measured.")),
    }
}

/// Runs the ffmpeg program with `args` (argv[0] first) and returns its exit code. Only for a worker process: it
/// reads the process's own command line, and it may call exit().
pub fn ffmpeg_main(args: &[String]) -> i32 {
    let owned: Vec<CString> = args.iter().map(|a| CString::new(a.replace('\0', "")).unwrap_or_default()).collect();
    let mut argv: Vec<*mut c_char> = owned.iter().map(|a| a.as_ptr() as *mut c_char).collect();
    argv.push(null_mut());
    let code = unsafe { cf_ffmpeg_main(owned.len() as c_int, argv.as_mut_ptr()) };
    // The program printed through C's stdio; the process ends with ExitProcess, which would drop what is buffered.
    unsafe { fflush(null_mut()) };
    code
}
