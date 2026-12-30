//! Safe Rust over the native codecs: libjpeg-turbo (TurboJPEG 3 API, called directly), and the C wrappers in
//! `csrc/` for libwebp, libheif, libavif, libjxl and FFmpeg. Decoded pixels arrive in Rust-owned `Vec`s (the C side
//! allocates them through [cf_rust_alloc]), so nothing is copied twice.

pub mod av;
pub mod jpeg;
pub mod pool;
pub mod stop;

use std::ffi::{CStr, c_char, c_int};
use std::ptr::null_mut;

/// A decoded 8-bit image: 1 (gray), 3 (RGB) or 4 (RGBA, straight alpha) channels, rows packed.
#[derive(Clone, Debug, Default)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    /// The EXIF orientation (1-8) still to apply to the pixels; 1 when the decoder applied it.
    pub orientation: u8,
    pub pixels: Vec<u8>,
    pub icc: Option<Vec<u8>>,
    /// TIFF-structured EXIF, without the "Exif\0\0" header.
    pub exif: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
}

/// Metadata to write into an encoded file.
#[derive(Clone, Copy, Debug, Default)]
pub struct Meta<'a> {
    pub icc: Option<&'a [u8]>,
    pub exif: Option<&'a [u8]>,
    pub xmp: Option<&'a [u8]>,
}

/// A failure from a codec, with its message.
pub type Result<T> = std::result::Result<T, String>;

/// Pixel buffers for the C side, from Rust's global allocator (so [Image::pixels] can own them without a copy).
#[unsafe(no_mangle)]
pub extern "C" fn cf_rust_alloc(size: usize) -> *mut u8 {
    pool::lend(size)
}

/// Frees a buffer from [cf_rust_alloc] that Rust never took over (a failed decode).
///
/// # Safety
/// `p` must come from [cf_rust_alloc] with the same `size`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cf_rust_free(p: *mut u8, size: usize) {
    if p.is_null() {
        return;
    }
    if let Some(buffer) = unsafe { pool::reclaim(p, size) } {
        pool::give(buffer);
    }
}

#[repr(C)]
pub(crate) struct CfImage {
    width: u32,
    height: u32,
    channels: u32,
    orientation: u32,
    pixels: *mut u8,
    pixels_size: usize,
    icc: *mut u8,
    icc_size: usize,
    exif: *mut u8,
    exif_size: usize,
    xmp: *mut u8,
    xmp_size: usize,
}

impl CfImage {
    fn empty() -> Self {
        Self {
            width: 0,
            height: 0,
            channels: 0,
            orientation: 1,
            pixels: null_mut(),
            pixels_size: 0,
            icc: null_mut(),
            icc_size: 0,
            exif: null_mut(),
            exif_size: 0,
            xmp: null_mut(),
            xmp_size: 0,
        }
    }

    /// Takes the pixels over (no copy) and copies the metadata out, then frees what is left on the C side.
    fn into_image(mut self) -> Image {
        let pixels = if self.pixels.is_null() {
            Vec::new()
        } else {
            // SAFETY: lent by cf_rust_alloc on this thread for pixels_size bytes, all written by the decoder.
            unsafe { pool::reclaim(self.pixels, self.pixels_size) }.unwrap_or_default()
        };
        self.pixels = null_mut();
        self.pixels_size = 0;
        let bytes = |p: *mut u8, n: usize| (!p.is_null() && n > 0).then(|| unsafe { std::slice::from_raw_parts(p, n) }.to_vec());
        let image = Image {
            width: self.width,
            height: self.height,
            channels: self.channels,
            orientation: self.orientation.clamp(1, 8) as u8,
            pixels,
            icc: bytes(self.icc, self.icc_size),
            exif: bytes(self.exif, self.exif_size),
            xmp: bytes(self.xmp, self.xmp_size),
        };
        unsafe { cf_image_free(&mut self) };
        image
    }
}

#[repr(C)]
pub(crate) struct CfMeta {
    icc: *const u8,
    icc_size: usize,
    exif: *const u8,
    exif_size: usize,
    xmp: *const u8,
    xmp_size: usize,
}

impl CfMeta {
    fn from(meta: &Meta) -> Self {
        let part = |b: Option<&[u8]>| b.filter(|b| !b.is_empty()).map_or((std::ptr::null(), 0), |b| (b.as_ptr(), b.len()));
        let (icc, icc_size) = part(meta.icc);
        let (exif, exif_size) = part(meta.exif);
        let (xmp, xmp_size) = part(meta.xmp);
        Self { icc, icc_size, exif, exif_size, xmp, xmp_size }
    }
}

#[repr(C)]
struct CfWebpOptions {
    quality: f32,
    method: c_int,
    lossless: c_int,
    near_lossless: c_int,
    exact: c_int,
    threads: c_int,
    sharp_yuv: c_int,
    alpha_quality: c_int,
}

#[repr(C)]
struct CfJxlOptions {
    distance: f32,
    effort: c_int,
    threads: c_int,
}

unsafe extern "C" {
    fn cf_free(p: *mut std::ffi::c_void);
    fn cf_image_free(image: *mut CfImage);
    fn cf_webp_info(data: *const u8, size: usize, width: *mut u32, height: *mut u32, has_alpha: *mut c_int, animated: *mut c_int) -> c_int;
    fn cf_webp_decode(data: *const u8, size: usize, out: *mut CfImage, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_webp_encode(
        pixels: *const u8,
        width: u32,
        height: u32,
        channels: u32,
        options: *const CfWebpOptions,
        meta: *const CfMeta,
        out: *mut *mut u8,
        out_size: *mut usize,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn cf_webp_encode_yuv420(
        y: *const u8,
        u: *const u8,
        v: *const u8,
        width: u32,
        height: u32,
        y_stride: u32,
        uv_stride: u32,
        options: *const CfWebpOptions,
        meta: *const CfMeta,
        out: *mut *mut u8,
        out_size: *mut usize,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn cf_webp_anim_new(width: u32, height: u32, loops: c_int, options: *const CfWebpOptions) -> *mut CfWebpAnim;
    fn cf_webp_anim_add(anim: *mut CfWebpAnim, rgba: *const u8, start_ms: c_int) -> c_int;
    fn cf_webp_anim_finish(anim: *mut CfWebpAnim, end_ms: c_int, out: *mut *mut u8, out_size: *mut usize, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_webp_anim_free(anim: *mut CfWebpAnim);
    fn cf_heif_decode(data: *const u8, size: usize, threads: c_int, out: *mut CfImage, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_heif_decode_planes(data: *const u8, size: usize, threads: c_int, out: *mut CfImage, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_heif_info(data: *const u8, size: usize, width: *mut u32, height: *mut u32) -> c_int;
    fn cf_tiff_decode(data: *const u8, size: usize, threads: c_int, out: *mut CfImage, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_avif_decode(data: *const u8, size: usize, threads: c_int, out: *mut CfImage, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_jxl_decode(data: *const u8, size: usize, threads: c_int, out: *mut CfImage, err: *mut c_char, errlen: usize) -> c_int;
    fn cf_jxl_encode(
        pixels: *const u8,
        width: u32,
        height: u32,
        channels: u32,
        options: *const CfJxlOptions,
        meta: *const CfMeta,
        out: *mut *mut u8,
        out_size: *mut usize,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn cf_jxl_from_jpeg(jpeg: *const u8, size: usize, effort: c_int, threads: c_int, out: *mut *mut u8, out_size: *mut usize, err: *mut c_char, errlen: usize) -> c_int;
}

pub(crate) struct ErrBuf([u8; 512]);

impl ErrBuf {
    pub(crate) fn new() -> Self {
        Self([0; 512])
    }

    pub(crate) fn ptr(&mut self) -> *mut c_char {
        self.0.as_mut_ptr().cast()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn text(&self, fallback: &str) -> String {
        let text = CStr::from_bytes_until_nul(&self.0).map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
        if text.trim().is_empty() { fallback.to_string() } else { text }
    }
}

/// Takes over a buffer the C side allocated with malloc, as a Vec (copied, then freed).
fn take_malloc(p: *mut u8, size: usize) -> Vec<u8> {
    if p.is_null() {
        return Vec::new();
    }
    let out = unsafe { std::slice::from_raw_parts(p, size) }.to_vec();
    unsafe { cf_free(p.cast()) };
    out
}

fn decode_with(
    decode: unsafe extern "C" fn(*const u8, usize, c_int, *mut CfImage, *mut c_char, usize) -> c_int,
    data: &[u8],
    threads: u32,
    what: &str,
) -> Result<Image> {
    let mut image = CfImage::empty();
    let mut err = ErrBuf::new();
    let rc = unsafe { decode(data.as_ptr(), data.len(), threads.max(1) as c_int, &mut image, err.ptr(), err.len()) };
    if rc != 0 {
        return Err(err.text(&format!("The {what} file could not be read.")));
    }
    Ok(image.into_image())
}

#[repr(C)]
struct CfWebpAnim {
    _opaque: [u8; 0],
}

/// The C encoders read width x height x channels bytes, whatever the slice holds.
fn enough(pixels: &[u8], width: u32, height: u32, channels: u32) -> Result<()> {
    let needed = width as usize * height as usize * channels as usize;
    if needed > 0 && pixels.len() >= needed { Ok(()) } else { Err("The pixels are fewer than the picture's size.".into()) }
}

pub mod webp {
    use super::*;

    pub struct Info {
        pub width: u32,
        pub height: u32,
        pub has_alpha: bool,
        pub animated: bool,
    }

    pub fn info(data: &[u8]) -> Option<Info> {
        let (mut width, mut height, mut alpha, mut animated) = (0u32, 0u32, 0, 0);
        (unsafe { cf_webp_info(data.as_ptr(), data.len(), &mut width, &mut height, &mut alpha, &mut animated) } == 0).then_some(Info {
            width,
            height,
            has_alpha: alpha != 0,
            animated: animated != 0,
        })
    }

    pub fn decode(data: &[u8]) -> Result<Image> {
        let mut image = CfImage::empty();
        let mut err = ErrBuf::new();
        let rc = unsafe { cf_webp_decode(data.as_ptr(), data.len(), &mut image, err.ptr(), err.len()) };
        if rc != 0 {
            return Err(err.text("The WebP file could not be read."));
        }
        Ok(image.into_image())
    }

    #[derive(Clone, Copy, Debug)]
    pub struct Options {
        pub quality: f32,
        pub method: u8,
        pub lossless: bool,
        /// 0-99 for near-lossless; None for off.
        pub near_lossless: Option<u8>,
        pub exact: bool,
        pub threads: bool,
        pub sharp_yuv: bool,
        pub alpha_quality: u8,
    }

    impl Options {
        fn native(&self) -> CfWebpOptions {
            CfWebpOptions {
                quality: self.quality,
                method: self.method as c_int,
                lossless: self.lossless as c_int,
                near_lossless: self.near_lossless.map_or(100, |v| v.min(99) as c_int),
                exact: self.exact as c_int,
                threads: self.threads as c_int,
                sharp_yuv: self.sharp_yuv as c_int,
                alpha_quality: self.alpha_quality as c_int,
            }
        }
    }

    /// An animated WebP, made frame by frame.
    pub struct Animation {
        raw: *mut CfWebpAnim,
        frame_size: usize,
    }

    impl Animation {
        /// `loops`: how many times it plays; 0 for ever.
        pub fn new(width: u32, height: u32, loops: u16, options: &Options) -> Result<Self> {
            let raw = unsafe { cf_webp_anim_new(width, height, loops as c_int, &options.native()) };
            if raw.is_null() { Err("The WebP animation could not be started.".into()) } else { Ok(Self { raw, frame_size: width as usize * height as usize * 4 }) }
        }

        /// Adds a whole frame (RGBA), shown from `start_ms` on.
        pub fn add(&mut self, rgba: &[u8], start_ms: i32) -> Result<()> {
            if rgba.len() < self.frame_size || unsafe { cf_webp_anim_add(self.raw, rgba.as_ptr(), start_ms) } != 0 {
                return Err("A frame of the WebP animation could not be encoded.".into());
            }
            Ok(())
        }

        /// The file; the last frame is shown until `end_ms`.
        pub fn finish(self, end_ms: i32) -> Result<Vec<u8>> {
            let (mut out, mut size) = (null_mut(), 0usize);
            let mut err = ErrBuf::new();
            if unsafe { cf_webp_anim_finish(self.raw, end_ms, &mut out, &mut size, err.ptr(), err.len()) } != 0 {
                return Err(err.text("The WebP animation could not be written."));
            }
            Ok(take_malloc(out, size))
        }
    }

    impl Drop for Animation {
        fn drop(&mut self) {
            unsafe { cf_webp_anim_free(self.raw) };
        }
    }

    /// Lossy WebP from YUV 4:2:0 planes in WebP's own range (BT.601 limited): `y` is width x height, `u` and `v` are
    /// (width+1)/2 x (height+1)/2, rows packed.
    pub fn encode_yuv420(y: &[u8], u: &[u8], v: &[u8], width: u32, height: u32, options: &Options, meta: &Meta) -> Result<Vec<u8>> {
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        if y.len() < (width * height) as usize || u.len() < (cw * ch) as usize || v.len() < (cw * ch) as usize {
            return Err("WebP: the planes are smaller than the picture.".into());
        }
        let native = CfWebpOptions {
            quality: options.quality,
            method: options.method as c_int,
            lossless: 0,
            near_lossless: 100,
            exact: 0,
            threads: options.threads as c_int,
            sharp_yuv: 0,
            alpha_quality: options.alpha_quality as c_int,
        };
        let meta = CfMeta::from(meta);
        let (mut out, mut size) = (null_mut(), 0usize);
        let mut err = ErrBuf::new();
        let rc = unsafe {
            cf_webp_encode_yuv420(y.as_ptr(), u.as_ptr(), v.as_ptr(), width, height, width, cw, &native, &meta, &mut out, &mut size, err.ptr(), err.len())
        };
        if rc != 0 {
            return Err(err.text("The WebP encoder failed."));
        }
        Ok(take_malloc(out, size))
    }

    pub fn encode(pixels: &[u8], width: u32, height: u32, channels: u32, options: &Options, meta: &Meta) -> Result<Vec<u8>> {
        enough(pixels, width, height, channels)?;
        let native = options.native();
        let meta = CfMeta::from(meta);
        let (mut out, mut size) = (null_mut(), 0usize);
        let mut err = ErrBuf::new();
        let rc = unsafe { cf_webp_encode(pixels.as_ptr(), width, height, channels, &native, &meta, &mut out, &mut size, err.ptr(), err.len()) };
        if rc != 0 {
            return Err(err.text("The WebP encoder failed."));
        }
        Ok(take_malloc(out, size))
    }
}

pub mod heif {
    use super::*;

    /// The size as displayed (rotations applied).
    pub fn info(data: &[u8]) -> Option<(u32, u32)> {
        let (mut width, mut height) = (0u32, 0u32);
        (unsafe { cf_heif_info(data.as_ptr(), data.len(), &mut width, &mut height) } == 0 && width > 0 && height > 0).then_some((width, height))
    }

    pub fn decode(data: &[u8], threads: u32) -> Result<Image> {
        decode_with(cf_heif_decode, data, threads, "HEIF")
    }

    /// A photo's own Y, Cb and Cr planes, coded as JPEG codes them (8-bit 4:2:0, full range), and an [Image] without
    /// pixels for its metadata. None for a picture coded otherwise, or one that needs [decode]'s second decoder.
    pub fn decode_planes(data: &[u8], threads: u32) -> Result<Option<(jpeg::Planes, Image)>> {
        let mut image = CfImage::empty();
        let mut err = ErrBuf::new();
        match unsafe { cf_heif_decode_planes(data.as_ptr(), data.len(), threads.max(1) as c_int, &mut image, err.ptr(), err.len()) } {
            0 => {}
            1 => return Ok(None),
            _ => return Err(err.text("The HEIF file could not be read.")),
        }
        let mut image = image.into_image();
        let (width, height) = (image.width, image.height);
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        let (luma, half) = (width as usize * height as usize, cw as usize * ch as usize);
        let mut y = std::mem::take(&mut image.pixels);
        if y.len() != luma + 2 * half {
            return Ok(None);
        }
        let chroma = |at: usize| {
            let mut plane = pool::take(half);
            plane.copy_from_slice(&y[at..at + half]);
            plane
        };
        let (u, v) = (chroma(luma), chroma(luma + half));
        y.truncate(luma);
        let planes = jpeg::Planes { width, height, planes: [(y, width, height), (u, cw, ch), (v, cw, ch)], icc: image.icc.take() };
        Ok(Some((planes, image)))
    }
}

pub mod tiff {
    use super::*;

    /// A TIFF's first picture through FFmpeg's reader (faxes, 1-bit scans, palettes, planes apart): the pixels alone.
    /// Not for JPEG inside TIFF, which it would leave black.
    pub fn decode(data: &[u8]) -> Result<Image> {
        decode_with(cf_tiff_decode, data, 1, "TIFF")
    }
}

pub mod avif {
    use super::*;

    pub fn decode(data: &[u8], threads: u32) -> Result<Image> {
        decode_with(cf_avif_decode, data, threads, "AVIF")
    }
}

pub mod jxl {
    use super::*;

    pub fn decode(data: &[u8], threads: u32) -> Result<Image> {
        decode_with(cf_jxl_decode, data, threads, "JPEG XL")
    }

    #[derive(Clone, Copy, Debug)]
    pub struct Options {
        /// 0 = lossless; 1.0 is visually lossless.
        pub distance: f32,
        pub effort: u8,
        pub threads: u32,
    }

    pub fn encode(pixels: &[u8], width: u32, height: u32, channels: u32, options: &Options, meta: &Meta) -> Result<Vec<u8>> {
        enough(pixels, width, height, channels)?;
        let native = CfJxlOptions { distance: options.distance, effort: options.effort as c_int, threads: options.threads.max(1) as c_int };
        let meta = CfMeta::from(meta);
        let (mut out, mut size) = (null_mut(), 0usize);
        let mut err = ErrBuf::new();
        let rc = unsafe { cf_jxl_encode(pixels.as_ptr(), width, height, channels, &native, &meta, &mut out, &mut size, err.ptr(), err.len()) };
        if rc != 0 {
            return Err(err.text("The JPEG XL encoder failed."));
        }
        Ok(take_malloc(out, size))
    }

    /// A JPEG re-packed as JPEG XL without any loss (about 20% smaller; the JPEG can be rebuilt exactly).
    pub fn from_jpeg(jpeg: &[u8], effort: u8, threads: u32) -> Result<Vec<u8>> {
        let (mut out, mut size) = (null_mut(), 0usize);
        let mut err = ErrBuf::new();
        let rc = unsafe { cf_jxl_from_jpeg(jpeg.as_ptr(), jpeg.len(), effort as c_int, threads.max(1) as c_int, &mut out, &mut size, err.ptr(), err.len()) };
        if rc != 0 {
            return Err(err.text("This JPEG cannot be re-packed as JPEG XL."));
        }
        Ok(take_malloc(out, size))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{c_int, c_void};

    /// An 8x8 animation of a red frame, then a blue one, from libjxl's encoder called directly.
    fn red_then_blue_jxl() -> Vec<u8> {
        #[repr(C)]
        struct PixelFormat {
            channels: u32,
            data_type: u32,
            endianness: u32,
            align: usize,
        }
        unsafe extern "C" {
            fn JxlEncoderCreate(memory_manager: *const c_void) -> *mut c_void;
            fn JxlEncoderDestroy(encoder: *mut c_void);
            fn JxlEncoderInitBasicInfo(info: *mut u32);
            fn JxlEncoderSetBasicInfo(encoder: *mut c_void, info: *const u32) -> c_int;
            fn JxlEncoderFrameSettingsCreate(encoder: *mut c_void, source: *const c_void) -> *mut c_void;
            fn JxlEncoderInitFrameHeader(header: *mut u32);
            fn JxlEncoderSetFrameHeader(settings: *mut c_void, header: *const u32) -> c_int;
            fn JxlEncoderAddImageFrame(settings: *mut c_void, format: *const PixelFormat, buffer: *const u8, size: usize) -> c_int;
            fn JxlEncoderCloseInput(encoder: *mut c_void);
            fn JxlEncoderProcessOutput(encoder: *mut c_void, next: *mut *mut u8, avail: *mut usize) -> c_int;
        }
        // JxlBasicInfo: 26 four-byte fields, then 100 bytes of padding. JxlFrameHeader: 14 four-byte fields.
        let mut info = [0u32; 51];
        let mut header = [0u32; 14];
        let format = PixelFormat { channels: 3, data_type: 2, endianness: 0, align: 0 }; // JXL_TYPE_UINT8, native
        let mut out = vec![0u8; 1 << 16];
        unsafe {
            let encoder = JxlEncoderCreate(std::ptr::null());
            JxlEncoderInitBasicInfo(info.as_mut_ptr());
            // xsize, ysize, bits_per_sample, have_animation, num_color_channels, ticks per second (10/1)
            (info[1], info[2], info[3], info[11], info[13], info[20], info[21]) = (8, 8, 8, 1, 3, 10, 1);
            assert_eq!(JxlEncoderSetBasicInfo(encoder, info.as_ptr()), 0);
            let settings = JxlEncoderFrameSettingsCreate(encoder, std::ptr::null());
            JxlEncoderInitFrameHeader(header.as_mut_ptr());
            header[0] = 1; // shown for one tick
            for color in [[255u8, 0, 0], [0, 0, 255]] {
                assert_eq!(JxlEncoderSetFrameHeader(settings, header.as_ptr()), 0);
                let pixels = color.repeat(64);
                assert_eq!(JxlEncoderAddImageFrame(settings, &format, pixels.as_ptr(), pixels.len()), 0);
            }
            JxlEncoderCloseInput(encoder);
            let (mut next, mut avail) = (out.as_mut_ptr(), out.len());
            assert_eq!(JxlEncoderProcessOutput(encoder, &mut next, &mut avail), 0);
            out.truncate(out.len() - avail);
            JxlEncoderDestroy(encoder);
        }
        out
    }

    #[test]
    fn an_animated_jpeg_xl_gives_its_first_frame() {
        let image = super::jxl::decode(&red_then_blue_jxl(), 1).unwrap();
        assert_eq!((image.width, image.height, image.channels), (8, 8, 3));
        let [r, g, b] = [image.pixels[0], image.pixels[1], image.pixels[2]];
        assert!(r > 200 && g < 50 && b < 50, "the first frame is red: {r} {g} {b}");
    }

    #[test]
    fn lossy_jpeg_xl_keeps_its_colors() {
        let options = super::jxl::Options { distance: 1.0, effort: 7, threads: 1 };
        let file = super::jxl::encode(&[255, 0, 0].repeat(64), 8, 8, 3, &options, &super::Meta::default()).unwrap();
        let image = super::jxl::decode(&file, 1).unwrap();
        let [r, g, b] = [image.pixels[0], image.pixels[1], image.pixels[2]];
        assert!(r > 200 && g < 50 && b < 50, "red came back as {r} {g} {b}");
    }

    #[test]
    fn a_stopped_batch_ends_the_slow_encoders() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (w, h) = (256u32, 192u32);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| (i * 7 % 251) as u8).collect();
        let (y, uv) = (vec![90u8; (w * h) as usize], vec![128u8; (w * h / 4) as usize]);
        let meta = super::Meta::default();
        let jpeg_options = super::jpeg::EncodeOptions { quality: 90, subsampling: super::jpeg::TJSAMP_420, progressive: false, optimize: false };
        let jpeg = super::jpeg::encode(&rgb, w, h, 3, &jpeg_options, None).unwrap();
        let webp = |lossless| super::webp::Options { quality: 85.0, method: 4, lossless, near_lossless: None, exact: false, threads: true, sharp_yuv: false, alpha_quality: 100 };
        let jxl = super::jxl::Options { distance: 1.0, effort: 7, threads: 2 };
        let encoders: [(&str, &dyn Fn() -> super::Result<Vec<u8>>); 5] = [
            ("WebP", &|| super::webp::encode(&rgb, w, h, 3, &webp(false), &meta)),
            ("lossless WebP", &|| super::webp::encode(&rgb, w, h, 3, &webp(true), &meta)),
            ("WebP from planes", &|| super::webp::encode_yuv420(&y, &uv, &uv, w, h, &webp(false), &meta)),
            ("JPEG XL", &|| super::jxl::encode(&rgb, w, h, 3, &jxl, &meta)),
            ("JPEG XL from JPEG", &|| super::jxl::from_jpeg(&jpeg, 7, 2)),
        ];
        let stop = AtomicBool::new(false);
        for (name, encode) in encoders {
            let plain = encode().unwrap();
            stop.store(false, Ordering::Relaxed);
            assert_eq!(super::stop::stoppable(&stop, encode).unwrap(), plain, "{name}: being stoppable changes nothing");
            stop.store(true, Ordering::Relaxed);
            assert!(super::stop::stoppable(&stop, encode).is_err(), "{name} ends when stopped");
            assert_eq!(encode().unwrap(), plain, "{name}: the flag is gone afterwards");
        }
    }

    #[test]
    fn a_failed_jpeg_header_does_not_spoil_the_next_one() {
        let options = super::jpeg::EncodeOptions { quality: 90, subsampling: super::jpeg::TJSAMP_420, progressive: false, optimize: false };
        let good = super::jpeg::encode(&[128u8; 16 * 16 * 3], 16, 16, 3, &options, None).unwrap();
        let mut bad = good.clone();
        let mut sof = 2;
        while bad[sof + 1] != 0xC0 {
            sof += 2 + u16::from_be_bytes([bad[sof + 2], bad[sof + 3]]) as usize;
        }
        bad[sof + 5..sof + 9].fill(0xFF); // 65,535 x 65,535: more than libjpeg takes
        assert!(super::jpeg::read_header(&bad).is_err());
        assert_eq!(super::jpeg::read_header(&good).map(|h| h.width), Ok(16));
    }

    #[test]
    fn both_hevc_decoders_give_the_same_pixels() {
        unsafe extern "C" {
            fn cf_heif_decode_by(decoder: *const super::c_char, data: *const u8, size: usize, threads: c_int, out: *mut super::CfImage, err: *mut super::c_char, errlen: usize) -> c_int;
        }
        let data = include_bytes!("../../cf-core/assets/check-tiled.heic");
        let decode = |name: &std::ffi::CStr| {
            let mut image = super::CfImage::empty();
            let mut err = super::ErrBuf::new();
            let rc = unsafe { cf_heif_decode_by(name.as_ptr(), data.as_ptr(), data.len(), 1, &mut image, err.ptr(), err.len()) };
            assert_eq!(rc, 0, "{name:?}: {}", err.text("failed"));
            image.into_image()
        };
        let (fast, reference) = (decode(c"ffmpeg"), decode(c"libde265"));
        assert_eq!((fast.width, fast.height, fast.channels), (2048, 1536, 3));
        assert!(fast.pixels == reference.pixels);
        assert!(super::heif::decode_planes(data, 1).unwrap().is_some(), "coded as JPEG codes it");
    }

    #[test]
    fn libheif_has_no_plugin_folder() {
        unsafe extern "C" {
            fn heif_get_plugin_directories() -> *const *const super::c_char;
        }
        super::heif::info(b"");
        let folder = unsafe { std::ffi::CStr::from_ptr(*heif_get_plugin_directories()) };
        assert_eq!(folder, c"|", "an empty one is the root of the current drive, whose DLLs would all be loaded");
    }

    /// The tiled sample with other names in its HEVC header: full range or not, primaries, transfer and matrix.
    fn named(full_range: u8, names: [u8; 3]) -> Vec<u8> {
        let mut heic = include_bytes!("../../cf-core/assets/check-tiled.heic").to_vec();
        let bits = |names: [u8; 3]| (0..24).map(move |k| names[k / 8] >> (7 - k % 8) & 1);
        let at = (0..heic.len() * 8 - 24).find(|&i| bits([12, 1, 6]).enumerate().all(|(k, b)| heic[(i + k) / 8] >> (7 - (i + k) % 8) & 1 == b)).expect("its own names");
        let mut set = |i: usize, b: u8| heic[i / 8] = heic[i / 8] & !(0x80 >> (i % 8)) | b << (7 - i % 8);
        set(at - 2, full_range);
        bits(names).enumerate().for_each(|(k, b)| set(at + k, b));
        heic
    }

    #[test]
    fn heic_planes_come_as_they_are_coded() {
        let planes = |heic: Vec<u8>| super::heif::decode_planes(&heic, 1).unwrap().map(|(planes, _)| planes.planes);
        // The sample names Display P3, as an iPhone does. libheif, left to itself, sends that through RGB and back.
        let phone = planes(named(1, [12, 1, 6])).expect("coded as JPEG codes it");
        assert!(planes(named(1, [1, 13, 6])).as_ref() == Some(&phone) && planes(named(1, [2, 2, 2])).as_ref() == Some(&phone));
        // Another matrix or range is for libheif's own conversion.
        assert!(planes(named(1, [1, 13, 1])).is_none() && planes(named(0, [12, 1, 6])).is_none());
    }

    #[test]
    fn a_jpeg_xl_claiming_a_huge_size_is_refused() {
        // Only a header: 2^30 x 2^30 pixels, default metadata.
        let error = super::jxl::decode(&[0xFF, 0x0A, 0xFE, 0xFF, 0xFF, 0xFF, 0x33, 0, 0, 0], 1).unwrap_err();
        assert!(error.contains("too large"), "{error}");
    }
}
