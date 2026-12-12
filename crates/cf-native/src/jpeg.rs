//! JPEG through libjpeg-turbo's TurboJPEG 3 API: header reads, DCT-domain scaled decoding (shrink-on-load: a
//! 24-MP photo decoded straight to 1/2, 1/4 or 1/8 size), and encoding with an ICC profile. Each thread keeps its
//! own compressor and decompressor.

use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_int, c_uchar, c_void};
use std::ptr::null_mut;

use crate::{Image, Result};

type TjHandle = *mut c_void;

const TJINIT_COMPRESS: c_int = 0;
const TJINIT_DECOMPRESS: c_int = 1;

pub const TJSAMP_444: i32 = 0;
pub const TJSAMP_422: i32 = 1;
pub const TJSAMP_420: i32 = 2;
pub const TJSAMP_GRAY: i32 = 3;

const TJPF_RGB: c_int = 0;
const TJPF_GRAY: c_int = 6;
const TJPF_CMYK: c_int = 11;

pub const TJCS_RGB: i32 = 0;
pub const TJCS_YCBCR: i32 = 1;
pub const TJCS_GRAY: i32 = 2;
pub const TJCS_CMYK: i32 = 3;
pub const TJCS_YCCK: i32 = 4;

const TJPARAM_STOPONWARNING: c_int = 0;
const TJPARAM_QUALITY: c_int = 3;
const TJPARAM_SUBSAMP: c_int = 4;
const TJPARAM_JPEGWIDTH: c_int = 5;
const TJPARAM_JPEGHEIGHT: c_int = 6;
const TJPARAM_PRECISION: c_int = 7;
const TJPARAM_COLORSPACE: c_int = 8;
const TJPARAM_OPTIMIZE: c_int = 11;
const TJPARAM_PROGRESSIVE: c_int = 12;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TjScalingFactor {
    num: c_int,
    denom: c_int,
}

unsafe extern "C" {
    fn tj3Init(init_type: c_int) -> TjHandle;
    fn tj3Destroy(handle: TjHandle);
    fn tj3Set(handle: TjHandle, param: c_int, value: c_int) -> c_int;
    fn tj3Get(handle: TjHandle, param: c_int) -> c_int;
    fn tj3GetErrorStr(handle: TjHandle) -> *mut c_char;
    fn tj3DecompressHeader(handle: TjHandle, jpeg: *const c_uchar, size: usize) -> c_int;
    fn tj3SetScalingFactor(handle: TjHandle, factor: TjScalingFactor) -> c_int;
    fn tj3GetScalingFactors(count: *mut c_int) -> *mut TjScalingFactor;
    fn tj3Decompress8(handle: TjHandle, jpeg: *const c_uchar, size: usize, dst: *mut c_uchar, pitch: c_int, pixel_format: c_int) -> c_int;
    fn tj3Compress8(
        handle: TjHandle,
        src: *const c_uchar,
        width: c_int,
        pitch: c_int,
        height: c_int,
        pixel_format: c_int,
        jpeg: *mut *mut c_uchar,
        size: *mut usize,
    ) -> c_int;
    fn tj3Free(buffer: *mut c_void);
    fn tj3SetICCProfile(handle: TjHandle, icc: *mut c_uchar, size: usize) -> c_int;
    fn tj3GetICCProfile(handle: TjHandle, icc: *mut *mut c_uchar, size: *mut usize) -> c_int;
}

struct Handle(TjHandle);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { tj3Destroy(self.0) };
        }
    }
}

thread_local! {
    static DECOMPRESSOR: RefCell<Option<Handle>> = const { RefCell::new(None) };
    static COMPRESSOR: RefCell<Option<Handle>> = const { RefCell::new(None) };
}

fn with_handle<T>(compress: bool, work: impl FnOnce(TjHandle) -> Result<T>) -> Result<T> {
    let slot = if compress { &COMPRESSOR } else { &DECOMPRESSOR };
    slot.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.is_none() {
            let handle = unsafe { tj3Init(if compress { TJINIT_COMPRESS } else { TJINIT_DECOMPRESS }) };
            if handle.is_null() {
                return Err("libjpeg-turbo could not start.".to_string());
            }
            *cell = Some(Handle(handle));
        }
        let handle = cell.as_ref().map(|h| h.0).unwrap_or(null_mut());
        work(handle)
    })
}

fn error_text(handle: TjHandle) -> String {
    let text = unsafe { tj3GetErrorStr(handle) };
    if text.is_null() {
        return "JPEG error".into();
    }
    unsafe { CStr::from_ptr(text) }.to_string_lossy().trim().to_string()
}

/// What a JPEG's header says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub width: u32,
    pub height: u32,
    pub subsampling: i32,
    pub colorspace: i32,
    /// 8 for ordinary JPEGs, 12 or 16 for the rare extended ones.
    pub precision: i32,
}

pub fn read_header(data: &[u8]) -> Result<Header> {
    with_handle(false, |handle| {
        if unsafe { tj3DecompressHeader(handle, data.as_ptr(), data.len()) } != 0 {
            return Err(error_text(handle));
        }
        let get = |param| unsafe { tj3Get(handle, param) };
        Ok(Header {
            width: get(TJPARAM_JPEGWIDTH).max(0) as u32,
            height: get(TJPARAM_JPEGHEIGHT).max(0) as u32,
            subsampling: get(TJPARAM_SUBSAMP),
            colorspace: get(TJPARAM_COLORSPACE),
            precision: get(TJPARAM_PRECISION),
        })
    })
}

/// The scaling factors libjpeg-turbo can decode at directly (num/denom, e.g. 1/8 ... 2/1).
pub fn scaling_factors() -> Vec<(u32, u32)> {
    let mut count = 0;
    let factors = unsafe { tj3GetScalingFactors(&mut count) };
    if factors.is_null() || count <= 0 {
        return vec![(1, 1)];
    }
    unsafe { std::slice::from_raw_parts(factors, count as usize) }.iter().map(|f| (f.num.max(1) as u32, f.denom.max(1) as u32)).collect()
}

/// A dimension after scaling by num/denom, as libjpeg-turbo rounds it (TJSCALED).
pub fn scaled(dimension: u32, (num, denom): (u32, u32)) -> u32 {
    ((dimension as u64 * num as u64).div_ceil(denom as u64)) as u32
}

/// The smallest direct decode scale that still gives at least `min_w` x `min_h` (shrink-on-load). (1, 1) when the
/// target is not smaller than half the image: scaling then costs quality for little speed.
pub fn scale_for(width: u32, height: u32, min_w: u32, min_h: u32) -> (u32, u32) {
    let mut best = (1, 1);
    for factor in scaling_factors() {
        // Only real reductions, by at least 2x: finer DCT scales (7/8, 3/4 ...) blur more than a good resampler.
        if factor.0 * 2 > factor.1 {
            continue;
        }
        if scaled(width, factor) >= min_w && scaled(height, factor) >= min_h && factor.0 * best.1 < best.0 * factor.1 {
            best = factor;
        }
    }
    best
}

/// Decodes to RGB (3 channels) or gray (1 channel, for grayscale JPEGs when `keep_gray`), at `scale`. CMYK and YCCK
/// JPEGs (print files) are converted to RGB. The ICC profile comes along.
pub fn decode(data: &[u8], scale: (u32, u32), keep_gray: bool) -> Result<Image> {
    with_handle(false, |handle| {
        if unsafe { tj3DecompressHeader(handle, data.as_ptr(), data.len()) } != 0 {
            return Err(error_text(handle));
        }
        // Warnings (a truncated file, damaged data) stop the decode: such files are reported, not half converted.
        unsafe { tj3Set(handle, TJPARAM_STOPONWARNING, 1) };
        let colorspace = unsafe { tj3Get(handle, TJPARAM_COLORSPACE) };
        let precision = unsafe { tj3Get(handle, TJPARAM_PRECISION) };
        if precision != 8 {
            return Err(format!("{precision}-bit JPEGs are not supported."));
        }
        let factor = TjScalingFactor { num: scale.0 as c_int, denom: scale.1 as c_int };
        if unsafe { tj3SetScalingFactor(handle, factor) } != 0 {
            return Err(error_text(handle));
        }
        let width = scaled(unsafe { tj3Get(handle, TJPARAM_JPEGWIDTH) }.max(0) as u32, scale);
        let height = scaled(unsafe { tj3Get(handle, TJPARAM_JPEGHEIGHT) }.max(0) as u32, scale);
        if width == 0 || height == 0 {
            return Err("The JPEG has no picture.".into());
        }

        let cmyk = colorspace == TJCS_CMYK || colorspace == TJCS_YCCK;
        let (format, channels) = if cmyk {
            (TJPF_CMYK, 4)
        } else if colorspace == TJCS_GRAY && keep_gray {
            (TJPF_GRAY, 1)
        } else {
            (TJPF_RGB, 3)
        };
        let mut pixels = vec![0u8; width as usize * height as usize * channels];
        let rc = unsafe { tj3Decompress8(handle, data.as_ptr(), data.len(), pixels.as_mut_ptr(), (width as usize * channels) as c_int, format) };
        if rc != 0 {
            return Err(error_text(handle));
        }
        let icc = {
            let (mut buffer, mut size) = (null_mut(), 0usize);
            if unsafe { tj3GetICCProfile(handle, &mut buffer, &mut size) } == 0 && !buffer.is_null() && size > 0 {
                let bytes = unsafe { std::slice::from_raw_parts(buffer, size) }.to_vec();
                unsafe { tj3Free(buffer.cast()) };
                Some(bytes)
            } else {
                None
            }
        };
        let (pixels, channels, icc) = if cmyk {
            // A CMYK profile does not describe RGB pixels: it is dropped with the conversion.
            (cmyk_to_rgb(&pixels), 3, None)
        } else {
            (pixels, channels as u32, icc)
        };
        Ok(Image { width, height, channels, orientation: 1, pixels, icc, exif: None, xmp: None })
    })
}

/// Adobe-style (inverted) CMYK to RGB, the simple way print workflows expect when no colour management is applied.
fn cmyk_to_rgb(cmyk: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(cmyk.len() / 4 * 3);
    for px in cmyk.chunks_exact(4) {
        let k = px[3] as u32;
        for &c in &px[..3] {
            rgb.push(((c as u32 * k + 127) / 255) as u8);
        }
    }
    rgb
}

#[derive(Clone, Copy, Debug)]
pub struct EncodeOptions {
    pub quality: u8,
    /// TJSAMP_444, TJSAMP_422, TJSAMP_420 (ignored for gray input).
    pub subsampling: i32,
    pub progressive: bool,
    pub optimize: bool,
}

/// Encodes RGB (3) or gray (1) pixels. `icc` is embedded as APP2 markers.
pub fn encode(pixels: &[u8], width: u32, height: u32, channels: u32, options: &EncodeOptions, icc: Option<&[u8]>) -> Result<Vec<u8>> {
    let format = match channels {
        1 => TJPF_GRAY,
        3 => TJPF_RGB,
        _ => return Err("JPEG needs RGB or gray pixels.".into()),
    };
    with_handle(true, |handle| {
        let set = |param, value| unsafe { tj3Set(handle, param, value) };
        set(TJPARAM_QUALITY, options.quality.clamp(1, 100) as c_int);
        set(TJPARAM_SUBSAMP, if channels == 1 { TJSAMP_GRAY } else { options.subsampling });
        set(TJPARAM_PROGRESSIVE, options.progressive as c_int);
        set(TJPARAM_OPTIMIZE, (options.optimize || options.progressive) as c_int);
        let mut icc_copy = icc.map(<[u8]>::to_vec);
        let (icc_ptr, icc_len) = icc_copy.as_mut().map_or((null_mut(), 0), |v| (v.as_mut_ptr(), v.len()));
        unsafe { tj3SetICCProfile(handle, icc_ptr, icc_len) };
        let (mut out, mut size) = (null_mut(), 0usize);
        let rc = unsafe {
            tj3Compress8(handle, pixels.as_ptr(), width as c_int, (width * channels) as c_int, height as c_int, format, &mut out, &mut size)
        };
        // The profile stays set on the handle: clear it for the next file.
        unsafe { tj3SetICCProfile(handle, null_mut(), 0) };
        if rc != 0 {
            if !out.is_null() {
                unsafe { tj3Free(out.cast()) };
            }
            return Err(error_text(handle));
        }
        let bytes = unsafe { std::slice::from_raw_parts(out, size) }.to_vec();
        unsafe { tj3Free(out.cast()) };
        Ok(bytes)
    })
}
