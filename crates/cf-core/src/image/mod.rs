//! The image converter: one file's bytes in, the new file's bytes out.
//!
//! decode (JPEG shrunk while decoding when the output is at most half the size) -> resize -> turn upright ->
//! fit the output's channels -> encode, carrying the ICC profile, EXIF (orientation reset, location optionally
//! removed), XMP and IPTC across.

mod animation;
pub mod meta;
mod quantize;
pub mod raster;

use std::io::Cursor;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};
use meta::Sniffed;
pub use raster::{Filter, Raster};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default, Hash)]
pub enum OutputFormat {
    Jpeg,
    #[default]
    Webp,
    Jxl,
    Png,
    Tiff,
    Bmp,
    Gif,
    Ico,
}

impl OutputFormat {
    pub const ALL: [OutputFormat; 8] = [
        OutputFormat::Jpeg,
        OutputFormat::Webp,
        OutputFormat::Jxl,
        OutputFormat::Png,
        OutputFormat::Tiff,
        OutputFormat::Bmp,
        OutputFormat::Gif,
        OutputFormat::Ico,
    ];

    pub fn extension(self) -> &'static str {
        match self {
            OutputFormat::Jpeg => "jpg",
            OutputFormat::Webp => "webp",
            OutputFormat::Jxl => "jxl",
            OutputFormat::Png => "png",
            OutputFormat::Tiff => "tiff",
            OutputFormat::Bmp => "bmp",
            OutputFormat::Gif => "gif",
            OutputFormat::Ico => "ico",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OutputFormat::Jpeg => "JPEG",
            OutputFormat::Webp => "WebP",
            OutputFormat::Jxl => "JPEG XL",
            OutputFormat::Png => "PNG",
            OutputFormat::Tiff => "TIFF",
            OutputFormat::Bmp => "BMP",
            OutputFormat::Gif => "GIF",
            OutputFormat::Ico => "ICO (icon)",
        }
    }

    /// What the format is good for, shown under the choice.
    pub fn hint(self) -> &'static str {
        match self {
            OutputFormat::Jpeg => "Photos, everywhere. No transparency.",
            OutputFormat::Webp => "Photos and graphics, about 30% smaller than JPEG; transparency.",
            OutputFormat::Jxl => "Smallest at high quality; JPEGs re-pack losslessly. Newer viewers only.",
            OutputFormat::Png => "Lossless: screenshots, graphics, transparency.",
            OutputFormat::Tiff => "Lossless, for print and editing software.",
            OutputFormat::Bmp => "Uncompressed Windows bitmap.",
            OutputFormat::Gif => "256 colors; old animations and simple graphics.",
            OutputFormat::Ico => "Windows icons, every size from 16 to 256 pixels.",
        }
    }

    /// The quality setting applies.
    pub fn has_quality(self) -> bool {
        matches!(self, OutputFormat::Jpeg | OutputFormat::Webp | OutputFormat::Jxl)
    }
}

/// How the picture's size changes. Sizes are as displayed (an EXIF-rotated portrait photo counts as portrait).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Resize {
    #[default]
    Keep,
    /// A percentage of each side.
    Percent,
    /// Shrink to fit within a box (max width x max height), never enlarge.
    Fit,
    /// The longer side at most this many pixels.
    LongEdge,
    Width,
    Height,
}

impl Resize {
    pub const ALL: [Resize; 6] = [Resize::Keep, Resize::Percent, Resize::Fit, Resize::LongEdge, Resize::Width, Resize::Height];

    pub fn label(self) -> &'static str {
        match self {
            Resize::Keep => "Keep size",
            Resize::Percent => "Percentage",
            Resize::Fit => "Fit within",
            Resize::LongEdge => "Longest side",
            Resize::Width => "Width",
            Resize::Height => "Height",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Subsampling {
    /// 4:4:4 at quality 90 and above, else 4:2:0 (as libvips does).
    #[default]
    Auto,
    S444,
    S422,
    S420,
}

impl Subsampling {
    pub const ALL: [Subsampling; 4] = [Subsampling::Auto, Subsampling::S444, Subsampling::S422, Subsampling::S420];

    pub fn label(self) -> &'static str {
        match self {
            Subsampling::Auto => "Auto",
            Subsampling::S444 => "4:4:4 (sharpest color)",
            Subsampling::S422 => "4:2:2",
            Subsampling::S420 => "4:2:0 (smallest)",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Metadata {
    /// EXIF, XMP, IPTC and the color profile.
    #[default]
    KeepAll,
    /// Only the color profile (colors stay right; camera, date and location go).
    ColorOnly,
    /// Nothing.
    StripAll,
}

impl Metadata {
    pub const ALL: [Metadata; 3] = [Metadata::KeepAll, Metadata::ColorOnly, Metadata::StripAll];

    pub fn label(self) -> &'static str {
        match self {
            Metadata::KeepAll => "Keep all",
            Metadata::ColorOnly => "Color profile only",
            Metadata::StripAll => "Remove all",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum TiffCompression {
    /// Uncompressed (as libvips writes TIFF by default).
    #[default]
    None,
    Lzw,
    Deflate,
}

impl TiffCompression {
    pub const ALL: [TiffCompression; 3] = [TiffCompression::None, TiffCompression::Lzw, TiffCompression::Deflate];

    pub fn label(self) -> &'static str {
        match self {
            TiffCompression::None => "None",
            TiffCompression::Lzw => "LZW",
            TiffCompression::Deflate => "Deflate",
        }
    }
}

/// Everything that decides an image output.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageOptions {
    pub format: OutputFormat,
    /// 1-100 (JPEG, WebP, JPEG XL). WebP at 100 is lossless, as in Resizer3.
    pub quality: u8,
    pub resize: Resize,
    pub percent: f32,
    pub max_width: u32,
    pub max_height: u32,
    /// The size for LongEdge, Width and Height.
    pub edge: u32,
    /// Fit, LongEdge, Width and Height may enlarge smaller pictures.
    pub upscale: bool,
    pub filter: Filter,
    /// 0-6: higher is smaller and slower.
    pub webp_effort: u8,
    pub webp_lossless: bool,
    /// Sharper color edges (slower).
    pub webp_sharp_yuv: bool,
    /// 0-9 (zlib level): only size and speed change, never the pixels.
    pub png_compression: u8,
    pub jpeg_subsampling: Subsampling,
    pub jpeg_progressive: bool,
    /// Optimized Huffman tables: a few percent smaller, a little slower.
    pub jpeg_optimize: bool,
    /// 1-9: higher is smaller and slower.
    pub jxl_effort: u8,
    /// JPEG inputs become JPEG XL without any loss (and about 20% smaller) when the size is kept.
    pub jxl_lossless_jpeg: bool,
    pub tiff_compression: TiffCompression,
    /// Icons hold every size from 16 to 256 pixels (else only 256).
    pub ico_all_sizes: bool,
    pub metadata: Metadata,
    /// Removes the GPS location from EXIF.
    pub strip_gps: bool,
    /// What transparent areas become in formats without transparency (JPEG, BMP 24-bit).
    pub background: [u8; 3],
}

impl Default for ImageOptions {
    fn default() -> Self {
        Self {
            format: OutputFormat::Webp,
            quality: 85,
            resize: Resize::Keep,
            percent: 50.0,
            max_width: 3840,
            max_height: 2160,
            edge: 1920,
            upscale: false,
            filter: Filter::Lanczos3,
            webp_effort: 4,
            webp_lossless: false,
            webp_sharp_yuv: false,
            png_compression: 6,
            jpeg_subsampling: Subsampling::Auto,
            jpeg_progressive: false,
            jpeg_optimize: false,
            jxl_effort: 6,
            jxl_lossless_jpeg: true,
            tiff_compression: TiffCompression::None,
            ico_all_sizes: true,
            metadata: Metadata::KeepAll,
            strip_gps: false,
            background: [255, 255, 255],
        }
    }
}

impl ImageOptions {
    /// The size the picture is brought to before encoding: [Self::target_size], and for icons at most 256 pixels
    /// (the icon encoder makes its squares from that), so a big photo is decoded straight at icon size.
    pub fn working_size(&self, width: u32, height: u32) -> (u32, u32) {
        let (w, h) = self.target_size(width, height);
        if self.format != OutputFormat::Ico || (w <= 256 && h <= 256) {
            return (w, h);
        }
        let scale = (256.0 / w as f64).min(256.0 / h as f64);
        (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1))
    }

    /// The output's size for a picture displayed at `width` x `height`.
    pub fn target_size(&self, width: u32, height: u32) -> (u32, u32) {
        if width == 0 || height == 0 {
            return (0, 0);
        }
        // A hair over before rounding down: 70 % of 1000 is 700, although 0.7 is stored as 0.6999...
        let by = |scale: f64| ((width as f64 * scale + 1e-6) as u32).max(1).min(65_535 * 4);
        let by_h = |scale: f64| ((height as f64 * scale + 1e-6) as u32).max(1).min(65_535 * 4);
        let scale = match self.resize {
            Resize::Keep => return (width, height),
            Resize::Percent => {
                let s = self.percent.clamp(1.0, 400.0) as f64 / 100.0;
                return (by(s), by_h(s));
            }
            Resize::Fit => {
                let (mw, mh) = (self.max_width.max(1), self.max_height.max(1));
                (mw as f64 / width as f64).min(mh as f64 / height as f64)
            }
            Resize::LongEdge => self.edge.max(1) as f64 / width.max(height) as f64,
            Resize::Width => self.edge.max(1) as f64 / width as f64,
            Resize::Height => self.edge.max(1) as f64 / height as f64,
        };
        if scale >= 1.0 && !self.upscale {
            return (width, height);
        }
        (by(scale), by_h(scale))
    }
}

/// A converted image.
#[derive(Debug)]
pub struct Converted {
    pub bytes: Vec<u8>,
    /// Bytes to put in at this offset when saving (a JPEG's EXIF and XMP markers), so `bytes` is never copied.
    pub splice: Option<(usize, Vec<u8>)>,
    pub width: u32,
    pub height: u32,
    /// Something the user may want to know (metadata left out, a frame of an animation used).
    pub note: Option<String>,
    /// The picture has as many pixels as it had.
    pub same_size: bool,
}

/// What a decoder gives back.
struct Decoded {
    raster: Raster,
    /// The picture's stored size before any shrink-on-load (the JPEG decoder may hand back a scaled-down raster).
    source: (u32, u32),
    /// EXIF orientation still to apply.
    orientation: u8,
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
    iptc: Option<Vec<u8>>,
    note: Option<String>,
}

fn from_native(image: cf_native::Image) -> Result<Decoded> {
    let orientation = image.orientation;
    let raster = Raster::new(image.width, image.height, image.channels as u8, image.pixels)?;
    Ok(Decoded { source: (image.width, image.height), raster, orientation, icc: image.icc, exif: image.exif, xmp: image.xmp, iptc: None, note: None })
}

/// A small HEIC for the self-check (nothing here writes the format): 2048x1536 in 12 tiles, its colors coded as phones
/// code them. Red, green, blue and a gray ramp of 64 steps, a quarter of the picture each.
pub const CHECK_HEIC: &[u8] = include_bytes!("../../assets/check-tiled.heic");

/// Pictures over this many pixels are refused, not decoded: a damaged or hostile header can claim 65,535 x 65,535
/// pixels (17 GB) in a few bytes, and memory that cannot be had closes the app. cf_image.c has the same limit.
const MAX_PIXELS: u64 = 1_000_000_000;

/// The memory a decoder may take for one picture: the largest one with four channels.
const MAX_BYTES: usize = MAX_PIXELS as usize * 4;

fn check_size(what: &str, width: u32, height: u32) -> Result<()> {
    let pixels = width as u64 * height as u64;
    if pixels <= MAX_PIXELS {
        return Ok(());
    }
    Err(Error::msg(format!("{what} too large: {width} x {height} pixels ({} MP), over the {} MP ConvertForm handles.", pixels / 1_000_000, MAX_PIXELS / 1_000_000)))
}

/// Converts one picture. `extension` (lower case, no dot) decides only when the bytes have no signature (TGA).
/// `threads` is how many threads this one picture may use (decoders that can split the work).
pub fn convert(data: &[u8], extension: &str, options: &ImageOptions, threads: u32) -> Result<Converted> {
    let kind = meta::sniff(data);
    if let Some((w, h)) = display_size(data) {
        check_size("The picture is", w, h)?;
        let (w, h) = options.working_size(w, h);
        check_size("The output would be", w, h)?;
    }

    // JPEG -> JPEG XL without loss, when the size and orientation stay.
    if options.format == OutputFormat::Jxl && options.jxl_lossless_jpeg && kind == Sniffed::Jpeg && options.metadata == Metadata::KeepAll && !options.strip_gps {
        let header = cf_native::jpeg::read_header(data).map_err(Error::msg)?;
        let markers = meta::jpeg_markers(data);
        let orientation = markers.exif.as_deref().map_or(1, meta::exif_orientation);
        let (w, h) = if orientation >= 5 { (header.height, header.width) } else { (header.width, header.height) };
        if options.target_size(w, h) == (w, h)
            && orientation == 1
            && let Ok(bytes) = cf_native::jxl::from_jpeg(data, options.jxl_effort.clamp(1, 9), threads)
        {
            return Ok(Converted { bytes, splice: None, width: header.width, height: header.height, note: None, same_size: true });
        }
        // Stopped, not refused: no second try the long way.
        go_on()?;
    }

    if kind == Sniffed::Jpeg
        && options.format == OutputFormat::Jpeg
        && options.jpeg_subsampling == Subsampling::Auto
        && let Some(converted) = jpeg_transcode(data, options)?
    {
        return Ok(converted);
    }

    if kind == Sniffed::Jpeg
        && lossy_webp(options)
        && let Some(converted) = jpeg_to_webp_planes(data, options, threads)?
    {
        return Ok(converted);
    }

    if kind == Sniffed::Gif
        && options.format == OutputFormat::Webp
        && let Some(converted) = animation::gif_to_webp(data, options)?
    {
        return Ok(converted);
    }

    let decoded = match kind {
        Sniffed::Heif => match heif_photo(data, options, threads)? {
            Some(Photo::File(converted)) => return Ok(converted),
            Some(Photo::Picture(decoded)) => decoded,
            None => decode(data, kind, extension, options, threads)?,
        },
        _ => decode(data, kind, extension, options, threads)?,
    };
    go_on()?;
    let Decoded { raster, source, orientation, icc, exif, xmp, iptc, note } = decoded;

    // Resize in stored orientation, then turn upright (fewer pixels to turn). The target comes from the picture's own
    // size, not from a raster the decoder already shrank.
    let turned = orientation >= 5;
    let (display_w, display_h) = if turned { (source.1, source.0) } else { (source.0, source.1) };
    let (target_w, target_h) = options.working_size(display_w, display_h);
    check_size("The output would be", target_w, target_h)?;
    let (stored_w, stored_h) = if turned { (target_h, target_w) } else { (target_w, target_h) };
    let raster = raster.resize(stored_w, stored_h, options.filter)?;
    let raster = raster.orient(orientation);
    go_on()?;

    // Metadata for the output.
    let icc = icc.filter(|_| options.metadata != Metadata::StripAll);
    let exif = output_exif(exif, options, true);
    let xmp = output_xmp(xmp, options, true);
    let iptc = iptc.filter(|_| options.metadata == Metadata::KeepAll);
    let meta = cf_native::Meta { icc: icc.as_deref(), exif: exif.as_deref(), xmp: xmp.as_deref() };

    let (width, height) = (raster.width, raster.height);
    let bytes = encode(raster, options, &meta, iptc.as_deref(), threads)?;
    let splice = if options.format == OutputFormat::Jpeg { meta::jpeg_marker_splice(&bytes, meta.exif, meta.xmp, iptc.as_deref()) } else { None };
    Ok(Converted { bytes, splice, width, height, note, same_size: (target_w, target_h) == (display_w, display_h) })
}

/// An error once the batch was stopped: nothing more is done for a picture nobody waits for. Asked between the steps
/// (the slow encoders ask for themselves while they work).
fn go_on() -> Result<()> {
    if cf_native::stop::requested() { Err(Error::msg("Stopped.")) } else { Ok(()) }
}

/// A lossy WebP whose planes libwebp takes as they are (sharp YUV wants the RGB).
fn lossy_webp(options: &ImageOptions) -> bool {
    options.format == OutputFormat::Webp && !options.webp_lossless && options.quality < 100 && !options.webp_sharp_yuv
}

fn jpeg_subsampling(options: &ImageOptions) -> i32 {
    match options.jpeg_subsampling {
        Subsampling::Auto if options.quality >= 90 => cf_native::jpeg::TJSAMP_444,
        Subsampling::Auto => cf_native::jpeg::TJSAMP_420,
        Subsampling::S444 => cf_native::jpeg::TJSAMP_444,
        Subsampling::S422 => cf_native::jpeg::TJSAMP_422,
        Subsampling::S420 => cf_native::jpeg::TJSAMP_420,
    }
}

fn jpeg_options(options: &ImageOptions) -> cf_native::jpeg::EncodeOptions {
    cf_native::jpeg::EncodeOptions {
        quality: options.quality.clamp(1, 100),
        subsampling: jpeg_subsampling(options),
        progressive: options.jpeg_progressive,
        optimize: options.jpeg_optimize,
    }
}

/// JPEG to JPEG at the same size: re-encoded without leaving the YUV domain, keeping the source's chroma subsampling
/// (no color conversion, nothing lost to it, and no larger than it needs to be). Requantizing the DCT coefficients
/// directly was measured too: 4% larger files at no better quality, and slower. The pixels are not turned, so the EXIF orientation stays
/// as it was; when the metadata asked for would drop it, the full path turns the pixels. Without any metadata at all
/// (no color profile either) the full path is taken too.
fn jpeg_transcode(data: &[u8], options: &ImageOptions) -> Result<Option<Converted>> {
    let header = cf_native::jpeg::read_header(data).map_err(|e| Error::msg(format!("JPEG: {e}")))?;
    let markers = meta::jpeg_markers(data);
    let orientation = markers.exif.as_deref().map_or(1, meta::exif_orientation);
    let (w, h) = if orientation >= 5 { (header.height, header.width) } else { (header.width, header.height) };
    if options.target_size(w, h) != (w, h) || (orientation != 1 && options.metadata != Metadata::KeepAll) || options.metadata == Metadata::StripAll {
        return Ok(None);
    }
    let Some(bytes) = cf_native::jpeg::transcode(data, options.quality, options.jpeg_optimize, options.jpeg_progressive).map_err(|e| Error::msg(format!("JPEG: {e}")))?
    else {
        return Ok(None);
    };
    // The ICC profile is in the new file already (unless no metadata at all is wanted: then it is encoded again
    // without one). EXIF, XMP and IPTC go back in as they were, the location removed if asked.
    let splice = match options.metadata {
        Metadata::KeepAll => {
            let (exif, xmp) = (output_exif(markers.exif, options, false), output_xmp(markers.xmp, options, false));
            meta::jpeg_marker_splice(&bytes, exif.as_deref(), xmp.as_deref(), markers.iptc.as_deref())
        }
        Metadata::ColorOnly | Metadata::StripAll => None,
    };
    Ok(Some(Converted { bytes, splice, width: header.width, height: header.height, note: None, same_size: true }))
}

/// JPEG to lossy WebP without RGB in between: the JPEG is decoded to its Y, Cb and Cr planes (shrunk while decoding when
/// the output is at most half the size), each plane is resized on its own, brought from JPEG's full range to WebP's
/// BT.601 range, turned upright, and handed to the WebP encoder as they are. Both color conversions and the chroma
/// up- and down-sampling of the RGB route are skipped; the result is the same picture.
fn jpeg_to_webp_planes(data: &[u8], options: &ImageOptions, threads: u32) -> Result<Option<Converted>> {
    let header = cf_native::jpeg::read_header(data).map_err(|e| Error::msg(format!("JPEG: {e}")))?;
    let markers = meta::jpeg_markers(data);
    let orientation = markers.exif.as_deref().map_or(1, meta::exif_orientation);
    let turned = orientation >= 5;
    let (dw, dh) = if turned { (header.height, header.width) } else { (header.width, header.height) };
    let (tw, th) = options.working_size(dw, dh);
    let (sw, sh) = if turned { (th, tw) } else { (tw, th) };
    if sw > 16_383 || sh > 16_383 {
        return Ok(None);
    }
    let scale = if (sw, sh) != (header.width, header.height) { dct_scale(header.width, header.height, sw, sh) } else { (1, 1) };
    let Some(planes) = cf_native::jpeg::decode_planes(data, scale).map_err(|e| Error::msg(format!("JPEG: {e}")))? else {
        return Ok(None);
    };
    let same_size = (sw, sh) == (header.width, header.height);
    Ok(Some(Converted { same_size, ..planes_to_webp(planes, (sw, sh), orientation, markers.exif, markers.xmp, options, threads)? }))
}

/// The filter for chroma planes. Catmull-Rom: measured on photos against the RGB route (libvips' Lanczos, then
/// libwebp's averaging), Lanczos on the chroma planes kept detail the eye does not see at more bytes, and bilinear lost
/// a little; Catmull-Rom scores better than the RGB route on every measure at the same size.
fn chroma_filter(options: &ImageOptions) -> Filter {
    if options.filter == Filter::Nearest { Filter::Nearest } else { Filter::CatmullRom }
}

/// Planes brought to `w` x `h`, the chroma to `cw` x `ch`; a gray picture gets neutral chroma.
fn resize_planes(planes: [(Vec<u8>, u32, u32); 3], (w, h): (u32, u32), (cw, ch): (u32, u32), options: &ImageOptions) -> Result<[Raster; 3]> {
    let plane = |(buffer, pw, ph): (Vec<u8>, u32, u32), w: u32, h: u32, filter: Filter| {
        if buffer.is_empty() {
            let mut neutral = cf_native::pool::take(w as usize * h as usize);
            neutral.fill(128);
            return Raster::new(w, h, 1, neutral);
        }
        Raster::new(pw, ph, 1, buffer)?.resize(w, h, filter)
    };
    let [y, u, v] = planes;
    Ok([plane(y, w, h, options.filter)?, plane(u, cw, ch, chroma_filter(options))?, plane(v, cw, ch, chroma_filter(options))?])
}

/// Lossy WebP from full-range planes, brought to `size` and turned upright. Whether that is the picture's own size is
/// for the caller to say.
fn planes_to_webp(
    planes: cf_native::jpeg::Planes,
    size: (u32, u32),
    orientation: u8,
    exif: Option<Vec<u8>>,
    xmp: Option<Vec<u8>>,
    options: &ImageOptions,
    threads: u32,
) -> Result<Converted> {
    go_on()?;
    // JPEG (JFIF) stores full-range BT.601; WebP stores Y in 16-235 and chroma in 16-240.
    let luma: [u8; 256] = std::array::from_fn(|v| (16.0 + v as f32 * 219.0 / 255.0 + 0.5) as u8);
    let chroma: [u8; 256] = std::array::from_fn(|v| (128.0 + (v as f32 - 128.0) * 224.0 / 255.0 + 0.5).clamp(0.0, 255.0) as u8);
    let half = (size.0.div_ceil(2), size.1.div_ceil(2));
    let [y, u, v] = resize_planes(planes.planes, size, half, options)?;
    let finish = |mut plane: Raster, table: &[u8; 256]| {
        for value in plane.data.iter_mut() {
            *value = table[*value as usize];
        }
        plane.orient(orientation)
    };
    let (y, u, v) = (finish(y, &luma), finish(u, &chroma), finish(v, &chroma));

    let icc = planes.icc.filter(|_| options.metadata != Metadata::StripAll);
    let (exif, xmp) = (output_exif(exif, options, true), output_xmp(xmp, options, true));
    let meta = cf_native::Meta { icc: icc.as_deref(), exif: exif.as_deref(), xmp: xmp.as_deref() };
    let webp = cf_native::webp::Options {
        quality: options.quality.clamp(1, 100) as f32,
        method: options.webp_effort.min(6),
        lossless: false,
        near_lossless: None,
        exact: false,
        threads: threads > 1,
        sharp_yuv: false,
        alpha_quality: 100,
    };
    let (width, height) = (y.width, y.height);
    let bytes = cf_native::webp::encode_yuv420(&y.data, &u.data, &v.data, width, height, &webp, &meta).map_err(Error::msg)?;
    Ok(Converted { bytes, splice: None, width, height, note: None, same_size: false })
}

/// What a HEIC photo's own planes gave.
enum Photo {
    /// The finished file: lossy WebP and 4:2:0 JPEG store the same kind of planes.
    File(Converted),
    /// The picture in RGB, at the output's size already.
    Picture(Decoded),
}

/// A phone's HEIC through its own planes: they are resized as they are (half as many samples as RGB), and turned into
/// RGB, with libjpeg-turbo's SIMD code, only for the outputs that need it. libheif's own conversion took a third as
/// long as the decoding, and measured on photos this is closer to the original. None for a HEIF that is coded otherwise
/// (10-bit, transparent, other colors): [decode] takes it.
fn heif_photo(data: &[u8], options: &ImageOptions, threads: u32) -> Result<Option<Photo>> {
    let Some((mut planes, info)) = cf_native::heif::decode_planes(data, threads).map_err(Error::msg)? else {
        return Ok(None);
    };
    go_on()?;
    let source = (planes.width, planes.height);
    let size = options.working_size(source.0, source.1);
    if lossy_webp(options) && size.0 <= 16_383 && size.1 <= 16_383 {
        let webp = planes_to_webp(planes, size, 1, info.exif, info.xmp, options, threads)?;
        return Ok(Some(Photo::File(Converted { same_size: size == source, ..webp })));
    }
    if options.format == OutputFormat::Jpeg && jpeg_subsampling(options) == cf_native::jpeg::TJSAMP_420 {
        let icc = planes.icc.filter(|_| options.metadata != Metadata::StripAll);
        let [y, u, v] = resize_planes(planes.planes, size, (size.0.div_ceil(2), size.1.div_ceil(2)), options)?;
        let bytes = cf_native::jpeg::encode_planes_420([&y.data, &u.data, &v.data], size.0, size.1, &jpeg_options(options), icc.as_deref()).map_err(Error::msg)?;
        let (exif, xmp) = (output_exif(info.exif, options, true), output_xmp(info.xmp, options, true));
        let splice = meta::jpeg_marker_splice(&bytes, exif.as_deref(), xmp.as_deref(), None);
        return Ok(Some(Photo::File(Converted { bytes, splice, width: size.0, height: size.1, note: None, same_size: size == source })));
    }
    let icc = planes.icc.take();
    let [y, u, v] = resize_planes(planes.planes, size, size, options)?;
    let rgb = cf_native::jpeg::planes_to_rgb([&y.data, &u.data, &v.data], size.0, size.1).map_err(Error::msg)?;
    let raster = Raster::new(size.0, size.1, 3, rgb)?;
    Ok(Some(Photo::Picture(Decoded { source, raster, orientation: 1, icc, exif: info.exif, xmp: info.xmp, iptc: None, note: None })))
}

/// How much of a JPEG's reduction is left to the resampler after the DCT's own shrink-on-load. The DCT shrinks block by
/// block and aliases more than Lanczos: measured on photos, a 50% reduction done entirely by the DCT scored SSIM 0.992
/// against 0.997 for a full decode and Lanczos. At least a 2x reduction is left to Lanczos (libvips' rule), so a
/// shrink-on-load costs no quality.
const DCT_HEADROOM: f64 = 2.0;

/// The JPEG decode scale for a `sw` x `sh` result (see cf_native::jpeg::scale_with_headroom).
fn dct_scale(width: u32, height: u32, sw: u32, sh: u32) -> (u32, u32) {
    cf_native::jpeg::scale_with_headroom(width, height, sw, sh, DCT_HEADROOM)
}

/// The size a picture is displayed at, read from its header only where that is cheap (JPEG, WebP, HEIF, PNG, GIF).
fn display_size(data: &[u8]) -> Option<(u32, u32)> {
    match meta::sniff(data) {
        Sniffed::Jpeg => {
            let header = cf_native::jpeg::read_header(data).ok()?;
            let orientation = meta::jpeg_markers(data).exif.as_deref().map_or(1, meta::exif_orientation);
            Some(if orientation >= 5 { (header.height, header.width) } else { (header.width, header.height) })
        }
        Sniffed::Webp => cf_native::webp::info(data).map(|i| (i.width, i.height)),
        Sniffed::Heif => cf_native::heif::info(data),
        Sniffed::Png if data.len() >= 24 => Some((u32::from_be_bytes(data[16..20].try_into().ok()?), u32::from_be_bytes(data[20..24].try_into().ok()?))),
        Sniffed::Gif if data.len() >= 10 => Some((u16::from_le_bytes([data[6], data[7]]) as u32, u16::from_le_bytes([data[8], data[9]]) as u32)),
        _ => None,
    }
}

/// The EXIF to write: only when all metadata is kept, its orientation reset when the pixels were turned upright, and
/// without GPS when the location is to go.
fn output_exif(exif: Option<Vec<u8>>, options: &ImageOptions, upright: bool) -> Option<Vec<u8>> {
    let mut exif = exif.filter(|_| options.metadata == Metadata::KeepAll)?;
    if upright {
        meta::exif_reset_orientation(&mut exif);
    }
    if options.strip_gps {
        meta::exif_strip_gps(&mut exif);
    }
    Some(exif)
}

/// The XMP to write: only when all metadata is kept, its orientation reset when the pixels were turned upright, and
/// without GPS when the location is to go.
fn output_xmp(xmp: Option<Vec<u8>>, options: &ImageOptions, upright: bool) -> Option<Vec<u8>> {
    let xmp = xmp.filter(|_| options.metadata == Metadata::KeepAll)?;
    let xmp = if upright { xmp_reset_orientation(&xmp) } else { xmp };
    Some(if options.strip_gps { xmp_strip_gps(&xmp) } else { xmp })
}

/// XMP without its GPS properties (exif:GPSLatitude, drone-dji:GpsLongitude, ...), written as attributes or as
/// elements. Everything else stays as it was.
fn xmp_strip_gps(xmp: &[u8]) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(xmp) else { return xmp.to_vec() };
    let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.to_ascii_lowercase().find(":gps") {
        let start = rest[..at].rfind(|c: char| !is_name(c)).map_or(0, |i| i + 1);
        let end = at + rest[at..].find(|c: char| !is_name(c)).unwrap_or(rest.len() - at);
        let (before, name, after) = (&rest[..start], &rest[start..end], &rest[end..]);
        // What to keep before the property, and how much after its name goes with it.
        let property = if name.starts_with("xmlns:") {
            None
        } else if let Some(open) = before.strip_suffix('<') {
            match after.find('>') {
                Some(i) if after[..i].ends_with('/') => Some((open, i + 1)),
                Some(_) => after.find(&format!("</{name}>")).map(|i| (open, i + name.len() + 3)),
                None => None,
            }
        } else if before.ends_with(|c: char| c.is_ascii_whitespace()) && (after.starts_with("=\"") || after.starts_with("='")) {
            after[2..].find(&after[1..2]).map(|i| (before.trim_end(), i + 3))
        } else {
            None
        };
        match property {
            Some((keep, len)) => {
                out.push_str(keep);
                rest = &after[len..];
            }
            None => {
                out.push_str(&rest[..end]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.into_bytes()
}

/// XMP's tiff:Orientation set to 1, in either form it is written.
fn xmp_reset_orientation(xmp: &[u8]) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(xmp) else { return xmp.to_vec() };
    let mut out = text.to_string();
    for n in 2..=8 {
        out = out.replace(&format!("tiff:Orientation=\"{n}\""), "tiff:Orientation=\"1\"");
        out = out.replace(&format!("<tiff:Orientation>{n}</tiff:Orientation>"), "<tiff:Orientation>1</tiff:Orientation>");
    }
    out.into_bytes()
}

fn decode(data: &[u8], kind: Sniffed, extension: &str, options: &ImageOptions, threads: u32) -> Result<Decoded> {
    match kind {
        Sniffed::Jpeg => decode_jpeg(data, options),
        Sniffed::Webp => cf_native::webp::decode(data).map_err(Error::msg).and_then(from_native).map(|mut d| {
            if d.exif.is_some() {
                d.orientation = d.exif.as_deref().map_or(1, meta::exif_orientation);
            }
            d
        }),
        Sniffed::Heif => cf_native::heif::decode(data, threads).map_err(Error::msg).and_then(from_native),
        Sniffed::Avif => cf_native::avif::decode(data, threads).map_err(Error::msg).and_then(from_native),
        Sniffed::Jxl => cf_native::jxl::decode(data, threads).map_err(Error::msg).and_then(from_native),
        Sniffed::Png => decode_png(data),
        Sniffed::Gif => decode_gif(data),
        Sniffed::Tiff => decode_tiff(data),
        Sniffed::Bmp => decode_with_image(data, image::ImageFormat::Bmp),
        Sniffed::Ico => decode_with_image(data, image::ImageFormat::Ico),
        Sniffed::Qoi => decode_with_image(data, image::ImageFormat::Qoi),
        Sniffed::Pnm => decode_with_image(data, image::ImageFormat::Pnm),
        Sniffed::Unknown if extension == "tga" => decode_with_image(data, image::ImageFormat::Tga),
        Sniffed::Unknown => Err(Error::msg("Not a picture ConvertForm can read (unknown or damaged file).")),
    }
}

fn decode_jpeg(data: &[u8], options: &ImageOptions) -> Result<Decoded> {
    let header = cf_native::jpeg::read_header(data).map_err(|e| Error::msg(format!("JPEG: {e}")))?;
    let markers = meta::jpeg_markers(data);
    let orientation = markers.exif.as_deref().map_or(1, meta::exif_orientation);
    let turned = orientation >= 5;
    let (dw, dh) = if turned { (header.height, header.width) } else { (header.width, header.height) };
    let (tw, th) = options.working_size(dw, dh);
    let (sw, sh) = if turned { (th, tw) } else { (tw, th) };
    // Decode straight at a smaller size when the output is at most half as large (libjpeg-turbo's DCT scaling).
    let scale = if (sw, sh) != (header.width, header.height) { dct_scale(header.width, header.height, sw, sh) } else { (1, 1) };
    let keep_gray = options.format != OutputFormat::Webp && options.format != OutputFormat::Gif;
    let image = cf_native::jpeg::decode(data, scale, keep_gray).map_err(|e| Error::msg(format!("JPEG: {e}")))?;
    let mut decoded = from_native(image)?;
    decoded.source = (header.width, header.height);
    decoded.orientation = orientation;
    decoded.exif = markers.exif;
    decoded.xmp = markers.xmp;
    decoded.iptc = markers.iptc;
    Ok(decoded)
}

fn decode_png(data: &[u8]) -> Result<Decoded> {
    let fail = |e: png::DecodingError| Error::msg(format!("PNG: {e}"));
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(fail)?;
    let size = reader.output_buffer_size().ok_or_else(|| Error::msg("PNG: the picture is too large."))?;
    let mut buffer = vec![0u8; size];
    let frame = reader.next_frame(&mut buffer).map_err(fail)?;
    buffer.truncate(frame.buffer_size());
    let (width, height) = (frame.width, frame.height);
    let raster = match frame.color_type {
        png::ColorType::Grayscale => Raster::new(width, height, 1, buffer)?,
        png::ColorType::Rgb => Raster::new(width, height, 3, buffer)?,
        png::ColorType::Rgba => Raster::new(width, height, 4, buffer)?,
        png::ColorType::GrayscaleAlpha => {
            let data = buffer.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect();
            Raster::new(width, height, 4, data)?
        }
        png::ColorType::Indexed => return Err(Error::msg("PNG: palette expansion failed.")),
    };
    let info = reader.info();
    let icc = info.icc_profile.as_ref().map(|p| p.to_vec());
    let exif = info.exif_metadata.as_ref().map(|e| e.to_vec());
    let xmp = info.utf8_text.iter().find(|chunk| chunk.keyword == "XML:com.adobe.xmp").and_then(|chunk| chunk.get_text().ok()).map(String::into_bytes);
    let orientation = exif.as_deref().map_or(1, meta::exif_orientation);
    let note = (info.animation_control.is_some()).then(|| "Animated PNG: the first frame was converted.".to_string());
    Ok(Decoded { source: (raster.width, raster.height), raster, orientation, icc, exif, xmp, iptc: None, note })
}

/// The crate's own limit, 50 MB, refused pictures over 12 megapixels.
fn open_gif(data: &[u8]) -> std::result::Result<gif::Decoder<Cursor<&[u8]>>, gif::DecodingError> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.set_memory_limit(gif::MemoryLimit::Bytes(std::num::NonZeroU64::new(MAX_BYTES as u64).expect("not zero")));
    options.read_info(Cursor::new(data))
}

fn decode_gif(data: &[u8]) -> Result<Decoded> {
    let fail = |e: gif::DecodingError| Error::msg(format!("GIF: {e}"));
    let mut decoder = open_gif(data).map_err(fail)?;
    let (width, height) = (decoder.width() as u32, decoder.height() as u32);
    let frame = decoder.read_next_frame().map_err(fail)?.ok_or_else(|| Error::msg("GIF: no picture in the file."))?;
    // The first frame, placed on the logical screen.
    let mut canvas = vec![0u8; width as usize * height as usize * 4];
    let (fw, fh, left, top) = (frame.width as usize, frame.height as usize, frame.left as usize, frame.top as usize);
    for y in 0..fh {
        let ty = top + y;
        if ty >= height as usize {
            break;
        }
        for x in 0..fw {
            let tx = left + x;
            if tx >= width as usize {
                break;
            }
            let from = (y * fw + x) * 4;
            let to = (ty * width as usize + tx) * 4;
            canvas[to..to + 4].copy_from_slice(&frame.buffer[from..from + 4]);
        }
    }
    let animated = decoder.read_next_frame().ok().flatten().is_some();
    let note = animated.then(|| "Animated GIF: the first frame was converted (WebP keeps the animation).".to_string());
    let raster = Raster::new(width.max(1), height.max(1), 4, canvas)?;
    Ok(Decoded { source: (raster.width, raster.height), raster, orientation: 1, icc: None, exif: None, xmp: None, iptc: None, note })
}

type TiffDecoder<'a> = tiff::decoder::Decoder<Cursor<&'a [u8]>>;

/// TIFFs. The kinds the crate does not know (faxes and other 1-bit scans, palettes, a plane for each color) are read by
/// FFmpeg.
fn decode_tiff(data: &[u8]) -> Result<Decoded> {
    use tiff::tags::Tag;
    let fail = |e: tiff::TiffError| Error::msg(format!("TIFF: {e}"));
    // The crate's own limit, 256 MB, refused 16-bit photos over 45 megapixels.
    let mut limits = tiff::decoder::Limits::default();
    (limits.decoding_buffer_size, limits.intermediate_buffer_size, limits.ifd_value_size) = (MAX_BYTES, MAX_BYTES, MAX_BYTES);
    let mut decoder = TiffDecoder::new(Cursor::new(data)).map_err(fail)?.with_limits(limits);
    let (width, height) = decoder.dimensions().map_err(fail)?;
    check_size("The picture is", width, height)?;
    let orientation = decoder.get_tag_u32(Tag::Orientation).ok().filter(|o| (1..=8).contains(o)).unwrap_or(1) as u8;
    let icc = decoder.get_tag_u8_vec(Tag::Unknown(34675)).ok();
    let xmp = decoder.get_tag_u8_vec(Tag::Unknown(700)).ok();
    let compression = decoder.get_tag_u32(Tag::Compression).unwrap_or(1);
    // JPEG strips that are cut off would come out gray, with no error.
    let mut end = |at: Tag, size: Tag| Some(decoder.get_tag_u64_vec(at).ok()?.into_iter().zip(decoder.get_tag_u64_vec(size).ok()?).map(|(at, size)| at.saturating_add(size)).max());
    if compression == 7 && end(Tag::StripOffsets, Tag::StripByteCounts).or_else(|| end(Tag::TileOffsets, Tag::TileByteCounts)).flatten() > Some(data.len() as u64) {
        return Err(Error::msg("TIFF: the file is cut off."));
    }
    let unknown = match read_tiff(&mut decoder, width, height) {
        Ok(Some(raster)) => return Ok(Decoded { source: (width, height), raster, orientation, icc, exif: None, xmp, iptc: None, note: None }),
        Ok(None) => Error::msg("TIFF: this kind of picture is not supported."),
        Err(e @ tiff::TiffError::UnsupportedError(_)) => fail(e),
        Err(e) => return Err(fail(e)),
    };
    // Uncompressed, faxes, LZW, deflate and PackBits: of any other FFmpeg would make a black picture, and of
    // floating-point differences a wrong one.
    if !matches!(compression, 1..=5 | 8 | 32773 | 32946) || decoder.get_tag_u32(Tag::Predictor).is_ok_and(|p| p > 2) {
        return Err(unknown);
    }
    // FFmpeg's limit for any picture.
    if (width as u64 * 8 + 1024) * (height as u64 + 128) >= i32::MAX as u64 {
        return Err(Error::msg(format!("TIFF: a scan of this kind can have 268 MP, this one has {} MP ({width} x {height}).", width as u64 * height as u64 / 1_000_000)));
    }
    let decoded = cf_native::tiff::decode(data).map_err(Error::msg).and_then(from_native)?;
    Ok(Decoded { orientation, icc, xmp, ..decoded })
}

/// The picture in 8 bits, or None for a kind [decode_tiff] has another reader for.
fn read_tiff(decoder: &mut TiffDecoder, width: u32, height: u32) -> tiff::TiffResult<Option<Raster>> {
    use tiff::ColorType as C;
    use tiff::decoder::DecodingResult;
    let color = decoder.colortype()?;
    let (C::Gray(depth) | C::GrayA(depth) | C::RGB(depth) | C::RGBA(depth) | C::CMYK(depth) | C::YCbCr(depth)) = color else { return Ok(None) };
    if depth < 8 {
        return Ok(None);
    }
    let samples: Vec<u8> = match decoder.read_image()? {
        DecodingResult::U8(v) => v,
        DecodingResult::U16(v) => v.iter().map(|&s| (s >> 8) as u8).collect(),
        DecodingResult::F32(v) => v.iter().map(|&s| (s.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect(),
        _ => return Ok(None),
    };
    let (channels, pixels) = match color {
        C::Gray(_) => (1, samples),
        C::GrayA(_) => (4, samples.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect()),
        C::RGB(_) => (3, samples),
        C::RGBA(_) => (4, samples),
        C::YCbCr(_) => {
            // As JPEG has them, whose strips the crate gives in their own colors.
            let plane = |i: usize| samples.iter().skip(i).step_by(3).copied().collect::<Vec<u8>>();
            (3, cf_native::jpeg::planes_to_rgb([&plane(0), &plane(1), &plane(2)], width, height).unwrap_or_default())
        }
        _ => {
            let rgb = samples.chunks_exact(4).flat_map(|p| {
                let k = 255 - p[3] as u32;
                [p[0], p[1], p[2]].map(|c| (((255 - c as u32) * k + 127) / 255) as u8)
            });
            (3, rgb.collect())
        }
    };
    // One plane after another comes as the first alone.
    Ok(Raster::new(width, height, channels, pixels).ok())
}

fn decode_with_image(data: &[u8], format: image::ImageFormat) -> Result<Decoded> {
    use image::ImageDecoder;
    let fail = |e: image::ImageError| Error::msg(format!("{format:?}: {e}"));
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    // The crate's own limit is 512 MB.
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_BYTES as u64);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(fail)?;
    let (width, height) = decoder.dimensions();
    check_size("The picture is", width, height)?;
    let image = image::DynamicImage::from_decoder(decoder).map_err(fail)?;
    let raster = if image.color().has_alpha() {
        Raster::new(width, height, 4, image.into_rgba8().into_raw())?
    } else if image.color().channel_count() == 1 {
        Raster::new(width, height, 1, image.into_luma8().into_raw())?
    } else {
        Raster::new(width, height, 3, image.into_rgb8().into_raw())?
    };
    Ok(Decoded { source: (raster.width, raster.height), raster, orientation: 1, icc: None, exif: None, xmp: None, iptc: None, note: None })
}

fn encode(raster: Raster, options: &ImageOptions, meta: &cf_native::Meta, iptc: Option<&[u8]>, threads: u32) -> Result<Vec<u8>> {
    // Formats that can hold alpha drop it when every pixel is opaque: smaller files, same picture.
    let raster = if raster.has_alpha() && !matches!(options.format, OutputFormat::Gif | OutputFormat::Ico) && raster.alpha_is_opaque() {
        raster.drop_alpha()
    } else {
        raster
    };
    match options.format {
        OutputFormat::Jpeg => {
            let raster = raster.flatten(options.background);
            // EXIF, XMP and IPTC are spliced in when the file is written (Converted::splice).
            let _ = iptc;
            cf_native::jpeg::encode(&raster.data, raster.width, raster.height, raster.channels as u32, &jpeg_options(options), meta.icc).map_err(Error::msg)
        }
        OutputFormat::Webp => {
            let raster = if raster.channels == 1 { raster.to_rgb() } else { raster };
            let webp = cf_native::webp::Options {
                quality: options.quality.clamp(1, 100) as f32,
                method: options.webp_effort.min(6),
                lossless: options.webp_lossless || options.quality >= 100,
                near_lossless: None,
                exact: false,
                threads: threads > 1,
                sharp_yuv: options.webp_sharp_yuv,
                alpha_quality: 100,
            };
            cf_native::webp::encode(&raster.data, raster.width, raster.height, raster.channels as u32, &webp, meta).map_err(Error::msg)
        }
        OutputFormat::Jxl => {
            let q = options.quality.clamp(1, 100) as f32;
            // cjxl's quality-to-distance mapping; 100 is lossless.
            let distance = if q >= 100.0 {
                0.0
            } else if q >= 30.0 {
                0.1 + (100.0 - q) * 0.09
            } else {
                6.4 + 2.5f32.powf((30.0 - q) / 5.0) / 6.25
            };
            let jxl = cf_native::jxl::Options { distance, effort: options.jxl_effort.clamp(1, 9), threads };
            cf_native::jxl::encode(&raster.data, raster.width, raster.height, raster.channels as u32, &jxl, meta).map_err(Error::msg)
        }
        OutputFormat::Png => encode_png(&raster, options.png_compression, meta),
        OutputFormat::Tiff => encode_tiff(&raster, options.tiff_compression, meta),
        OutputFormat::Bmp => Ok(encode_bmp(&raster.to_rgb())),
        OutputFormat::Gif => encode_gif(raster),
        OutputFormat::Ico => encode_ico(raster, options),
    }
}

fn encode_png(raster: &Raster, level: u8, meta: &cf_native::Meta) -> Result<Vec<u8>> {
    let fail = |e: png::EncodingError| Error::msg(format!("PNG: {e}"));
    let mut out = Vec::with_capacity(raster.data.len() / 2);
    {
        let mut info = png::Info::with_size(raster.width, raster.height);
        info.color_type = match raster.channels {
            1 => png::ColorType::Grayscale,
            3 => png::ColorType::Rgb,
            _ => png::ColorType::Rgba,
        };
        info.bit_depth = png::BitDepth::Eight;
        info.icc_profile = meta.icc.map(|p| p.to_vec().into());
        info.exif_metadata = meta.exif.map(|e| e.to_vec().into());
        let mut encoder = png::Encoder::with_info(&mut out, info).map_err(fail)?;
        encoder.set_deflate_compression(match level.min(9) {
            0 => png::DeflateCompression::NoCompression,
            n => png::DeflateCompression::Level(n),
        });
        encoder.set_filter(if level == 0 { png::Filter::NoFilter } else { png::Filter::Adaptive });
        if let Some(xmp) = meta.xmp.and_then(|x| std::str::from_utf8(x).ok()) {
            encoder.add_itxt_chunk("XML:com.adobe.xmp".into(), xmp.to_string()).map_err(fail)?;
        }
        let mut writer = encoder.write_header().map_err(fail)?;
        writer.write_image_data(&raster.data).map_err(fail)?;
        writer.finish().map_err(fail)?;
    }
    Ok(out)
}

/// With the color profile and XMP; EXIF would need its own directory, translated entry by entry.
fn encode_tiff(raster: &Raster, compression: TiffCompression, meta: &cf_native::Meta) -> Result<Vec<u8>> {
    use tiff::encoder::{Compression, DeflateLevel, TiffEncoder, colortype};
    let fail = |e: tiff::TiffError| Error::msg(format!("TIFF: {e}"));
    let mut out = Cursor::new(Vec::with_capacity(raster.data.len() + 1024));
    {
        let mut encoder = TiffEncoder::new(&mut out).map_err(fail)?.with_compression(match compression {
            TiffCompression::None => Compression::Uncompressed,
            TiffCompression::Lzw => Compression::Lzw,
            TiffCompression::Deflate => Compression::Deflate(DeflateLevel::Balanced),
        });
        macro_rules! write {
            ($color:ty) => {{
                let mut image = encoder.new_image::<$color>(raster.width, raster.height).map_err(fail)?;
                if let Some(xmp) = meta.xmp {
                    image.encoder().write_tag(tiff::tags::Tag::Unknown(700), xmp).map_err(fail)?;
                }
                if let Some(icc) = meta.icc {
                    image.encoder().write_tag(tiff::tags::Tag::Unknown(34675), icc).map_err(fail)?;
                }
                image.write_data(&raster.data).map_err(fail)?;
            }};
        }
        match raster.channels {
            1 => write!(colortype::Gray8),
            3 => write!(colortype::RGB8),
            _ => write!(colortype::RGBA8),
        }
    }
    Ok(out.into_inner())
}

/// A Windows bitmap: 24-bit, or 32-bit with alpha (BITMAPV4HEADER with an alpha mask).
fn encode_bmp(raster: &Raster) -> Vec<u8> {
    let alpha = raster.channels == 4;
    let (w, h) = (raster.width as usize, raster.height as usize);
    let bpp = if alpha { 4 } else { 3 };
    let row = (w * bpp).div_ceil(4) * 4;
    let header = if alpha { 108 } else { 40 };
    let offset = 14 + header;
    let size = offset + row * h;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(offset as u32).to_le_bytes());
    out.extend_from_slice(&(header as u32).to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes()); // positive: bottom-up rows
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&((bpp * 8) as u16).to_le_bytes());
    out.extend_from_slice(&(if alpha { 3u32 } else { 0u32 }).to_le_bytes()); // BI_BITFIELDS or BI_RGB
    out.extend_from_slice(&((row * h) as u32).to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes()); // 72 dpi
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    if alpha {
        for mask in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000] {
            out.extend_from_slice(&mask.to_le_bytes());
        }
        out.extend_from_slice(b"BGRs"); // LCS_sRGB, stored little-endian as 'sRGB'
        out.extend_from_slice(&[0; 48]); // endpoints, gamma
    }
    let channels = raster.channels as usize;
    for y in (0..h).rev() {
        let start = out.len();
        for px in raster.data[y * w * channels..(y + 1) * w * channels].chunks_exact(channels) {
            out.extend_from_slice(&[px[2], px[1], px[0]]);
            if alpha {
                out.push(px[3]);
            }
        }
        out.resize(start + row, 0);
    }
    out
}

/// GIF: a 256-color palette from Wu's quantizer, Floyd-Steinberg dithered (see quantize.rs).
fn encode_gif(raster: Raster) -> Result<Vec<u8>> {
    let fail = |e: gif::EncodingError| Error::msg(format!("GIF: {e}"));
    if raster.width > 65_535 || raster.height > 65_535 {
        return Err(Error::msg("GIF pictures are at most 65535 pixels on a side."));
    }
    let raster = if matches!(raster.channels, 3 | 4) { raster } else { raster.to_rgba() };
    let (width, height, channels) = (raster.width as usize, raster.height as usize, raster.channels as usize);
    // GIF transparency is all or nothing: a pixel more than half see-through becomes clear, the rest opaque.
    let has_clear = channels == 4 && raster.data.chunks_exact(4).any(|p| p[3] < 128);
    let colors = if has_clear { 255 } else { 256 };
    let clear_index = |palette: &[[u8; 3]]| has_clear.then_some(palette.len() as u8);
    let (palette, indexes) = quantize::exact(&raster.data, channels, colors).unwrap_or_else(|| {
        let palette = quantize::palette(&raster.data, channels, colors);
        let indexes = quantize::remap(&raster.data, channels, width, height, &palette, clear_index(&palette));
        (palette, indexes)
    });
    let clear = clear_index(&palette);
    let mut colors: Vec<u8> = palette.iter().flatten().copied().collect();
    if has_clear || colors.is_empty() {
        colors.extend([0, 0, 0]);
    }
    let frame = gif::Frame {
        width: width as u16,
        height: height as u16,
        palette: Some(colors),
        transparent: clear,
        buffer: std::borrow::Cow::Owned(indexes),
        ..Default::default()
    };
    let mut out = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut out, width as u16, height as u16, &[]).map_err(fail)?;
        encoder.write_frame(&frame).map_err(fail)?;
    }
    Ok(out)
}

/// A Windows icon: PNG-compressed entries, the picture fitted into each square size with transparent padding.
fn encode_ico(raster: Raster, options: &ImageOptions) -> Result<Vec<u8>> {
    let sizes: &[u32] = if options.ico_all_sizes { &[16, 24, 32, 48, 64, 128, 256] } else { &[256] };
    // The 256 square once from the original; the smaller ones from it (a big photo is resized only once).
    let largest = raster.fit_square(256, options.filter)?;
    let mut images = Vec::with_capacity(sizes.len());
    for &size in sizes {
        let square = if size == 256 { largest.clone() } else { largest.clone().resize(size, size, options.filter)? };
        let png = encode_png(&square, 6, &cf_native::Meta::default())?;
        images.push((size, png));
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (size, png) in &images {
        let side = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }
    for (_, png) in images {
        out.extend_from_slice(&png);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_batch_ends_a_conversion_between_its_steps() {
        let raster = Raster::new(64, 48, 3, vec![120; 64 * 48 * 3]).unwrap();
        let png = encode_png(&raster, 1, &cf_native::Meta::default()).unwrap();
        let stop = std::sync::atomic::AtomicBool::new(true);
        for format in OutputFormat::ALL {
            let options = ImageOptions { format, ..Default::default() };
            let stopped = cf_native::stop::stoppable(&stop, || convert(&png, "png", &options, 1));
            assert_eq!(stopped.err().map(|e| e.message).as_deref(), Some("Stopped."), "{}", format.label());
            assert!(convert(&png, "png", &options, 1).is_ok(), "{}", format.label());
        }
    }

    #[test]
    fn target_sizes_follow_resizer3() {
        let mut o = ImageOptions::default();
        assert_eq!(o.target_size(6000, 4000), (6000, 4000));
        o.resize = Resize::Percent;
        o.percent = 50.0;
        assert_eq!(o.target_size(6000, 4000), (3000, 2000));
        assert_eq!(o.target_size(3, 3), (1, 1));
        o.resize = Resize::Fit;
        assert_eq!(o.target_size(6000, 4000), (3240, 2160));
        assert_eq!(o.target_size(4000, 6000), (1440, 2160), "portrait fits by height");
        assert_eq!(o.target_size(1920, 1080), (1920, 1080), "never enlarged");
        o.upscale = true;
        assert_eq!(o.target_size(1920, 1080), (3840, 2160));
        o.upscale = false;
        o.resize = Resize::LongEdge;
        o.edge = 1000;
        assert_eq!(o.target_size(4000, 3000), (1000, 750));
        assert_eq!(o.target_size(3000, 4000), (750, 1000));
        o.resize = Resize::Width;
        assert_eq!(o.target_size(4000, 3000), (1000, 750));
        o.resize = Resize::Height;
        assert_eq!(o.target_size(4000, 3000), (1333, 1000));
    }

    #[test]
    fn whole_percents_and_fits_are_exact() {
        // 70 % of 1000 is 700, although 0.7 is stored as 0.6999...
        let mut o = ImageOptions { resize: Resize::Percent, upscale: true, ..Default::default() };
        for percent in 1..=400u32 {
            o.percent = percent as f32;
            for side in [123u32, 1000, 4000, 6000] {
                assert_eq!(o.target_size(side, side).0, (side * percent / 100).max(1), "{percent} % of {side}");
            }
        }
        // Fit lands on the box exactly.
        o.resize = Resize::Fit;
        (o.max_width, o.max_height) = (1920, 100_000);
        for width in 1921..6000 {
            assert_eq!(o.target_size(width, 1000).0, 1920, "{width} px wide");
        }
    }

    /// The samples' picture, 640x480: red, green, blue and a gray ramp.
    fn check_color(x: u32, y: u32) -> [i32; 3] {
        match (x / 320, y / 240) {
            (0, 0) => [200, 40, 40],
            (1, 0) => [40, 170, 60],
            (0, _) => [50, 70, 210],
            _ => [(x as i32 - 320) / 5 * 4; 3],
        }
    }

    /// How far a file's colors are from the samples' picture on average (every 7th pixel each way is looked at).
    fn color_error(bytes: &[u8]) -> f64 {
        let back = decode(bytes, meta::sniff(bytes), "", &ImageOptions::default(), 1).unwrap().raster;
        let scale = 640.0 / back.width as f32;
        let (mut off, mut count) = (0i64, 0i64);
        for y in (0..back.height).step_by(7) {
            for x in (0..back.width).step_by(7) {
                let at = (y * back.width + x) as usize * back.channels as usize;
                let expected = check_color(((x as f32 + 0.5) * scale) as u32, ((y as f32 + 0.5) * scale) as u32);
                off += (0..3).map(|c| (back.data[at + c] as i32 - expected[c]).abs() as i64).sum::<i64>();
                count += 3;
            }
        }
        off as f64 / count as f64
    }

    #[test]
    fn heic_photos_keep_their_colors_in_every_output() {
        // Windows' own encoder codes with another matrix than phones do, and does not name it.
        let small = include_bytes!("../../assets/check.heic").as_slice();
        let windows = include_bytes!("../../assets/check-windows.heic").as_slice();
        for (from, file) in [("phone", small), ("Windows", windows)] {
            for (percent, size) in [(100.0, (640, 480)), (50.0, (320, 240)), (150.0, (960, 720))] {
                for (format, quality) in [(OutputFormat::Png, 85), (OutputFormat::Jpeg, 85), (OutputFormat::Jpeg, 95), (OutputFormat::Webp, 85), (OutputFormat::Webp, 100)] {
                    let options = ImageOptions { format, quality, resize: Resize::Percent, percent, upscale: true, ..Default::default() };
                    let out = convert(file, "heic", &options, 1).unwrap();
                    assert_eq!((out.width, out.height), size, "{format:?} {percent}%");
                    let mean = color_error(&out.bytes);
                    // Lossy coding is up to 2 off; the wrong matrix was 7.5.
                    assert!(mean < 3.0, "{from}, {format:?} q{quality} at {percent}%: {mean:.1} off on average");
                }
            }
        }
        // A phone's goes the quick way, the other through libheif's conversion.
        assert!(cf_native::heif::decode_planes(small, 1).unwrap().is_some());
        assert!(cf_native::heif::decode_planes(windows, 1).unwrap().is_none());
    }

    #[test]
    fn tiled_heic_photos_come_out_whole() {
        // The first tile is decoded twice (once for its colors), by the same decoder.
        for (format, threads) in [(OutputFormat::Jpeg, 1), (OutputFormat::Jpeg, 8), (OutputFormat::Bmp, 8)] {
            let out = convert(CHECK_HEIC, "heic", &ImageOptions { format, ..Default::default() }, threads).unwrap();
            assert_eq!((out.width, out.height), (2048, 1536));
            let mean = color_error(&out.bytes);
            assert!(mean < 2.0, "{format:?}, {threads} threads: {mean:.1} off on average");
        }
        assert!(cf_native::heif::decode_planes(CHECK_HEIC, 4).unwrap().is_some());
    }

    /// A TIFF whose picture is one strip, with a tag of some program's own at the end.
    fn tiff_of(width: u32, height: u32, samples: u32, bits: u32, compression: u32, photometric: u32, strip: &[u8]) -> Vec<u8> {
        let mut out = b"II*\0".to_vec();
        out.extend((8 + strip.len().next_multiple_of(2) as u32).to_le_bytes());
        out.extend(strip);
        out.resize(8 + strip.len().next_multiple_of(2), 0);
        let tags = [(256, width), (257, height), (258, bits), (259, compression), (262, photometric), (273, 8), (277, samples), (278, height), (279, strip.len() as u32), (65000, 7)];
        out.extend((tags.len() as u16).to_le_bytes());
        for (tag, value) in tags {
            out.extend([tag as u16, 4, 1, 0].map(u16::to_le_bytes).concat());
            out.extend(value.to_le_bytes());
        }
        out.extend([0; 4]);
        out
    }

    #[test]
    fn scanned_tiffs_are_read() {
        let read = |tiff: &[u8]| decode(tiff, Sniffed::Tiff, "tif", &ImageOptions::default(), 1).map(|d| d.raster);
        // One bit a pixel, 1 = white: the first row half white, the second all white.
        let mut file = tiff_of(16, 2, 1, 1, 1, 1, &[0xff, 0, 0xff, 0xff]);
        let scan = read(&file).unwrap();
        assert_eq!((scan.width, scan.height, scan.channels), (16, 2, 1));
        assert_eq!(scan.data, [vec![255; 8], vec![0; 8], vec![255; 16]].concat());
        // The last tag made a predictor that neither reader undoes in one bit.
        let last = file.len() - 16;
        file[last..last + 2].copy_from_slice(&317u16.to_le_bytes());
        file[last + 8] = 3;
        assert!(read(&file).is_err());
        // A fax (Group 4) of noise is damaged, not a black page.
        let error = read(&tiff_of(640, 400, 1, 1, 4, 0, &[0x35; 64])).err().expect("noise is no fax");
        assert!(error.message.contains("damaged"), "{error}");
        // JPEG inside TIFF comes out as the JPEG does by itself.
        let jpeg = sample_jpeg(None);
        let alone = decode(&jpeg, Sniffed::Jpeg, "jpg", &ImageOptions::default(), 1).unwrap().raster;
        let mut tiff = tiff_of(alone.width, alone.height, 3, 8, 7, 6, &jpeg);
        let inside = read(&tiff).unwrap();
        assert_eq!((inside.width, inside.height, inside.channels), (alone.width, alone.height, 3));
        let off = inside.data.iter().zip(&alone.data).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() as f64 / alone.data.len() as f64;
        assert!(off < 3.0, "{off:.1} off on average");
        // Its strip is said to go on after the end of the file.
        let size = tiff.len() - 20;
        tiff[size + 2] = 1;
        let error = read(&tiff).err().expect("cut off");
        assert!(error.message.contains("cut off"), "{error}");
        // The JPEG of old, which nothing here reads, is no black picture either.
        assert!(read(&tiff_of(alone.width, alone.height, 3, 8, 6, 6, &jpeg)).is_err());
    }

    #[test]
    fn an_output_says_whether_it_was_resized() {
        let jpeg = sample_jpeg(Some(6));
        let tiff = convert(&jpeg, "jpg", &ImageOptions { format: OutputFormat::Tiff, ..Default::default() }, 1).unwrap().bytes;
        for (from, data) in [("jpg", jpeg.as_slice()), ("heic", CHECK_HEIC), ("tif", &tiff)] {
            for format in [OutputFormat::Jpeg, OutputFormat::Webp, OutputFormat::Png] {
                let half = ImageOptions { format, resize: Resize::Percent, percent: 50.0, ..Default::default() };
                assert!(convert(data, from, &ImageOptions { format, ..Default::default() }, 1).unwrap().same_size, "{from} to {format:?}");
                assert!(!convert(data, from, &half, 1).unwrap().same_size, "{from} to {format:?}, half the size");
            }
        }
    }

    #[test]
    fn tiff_keeps_xmp() {
        let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmp:Rating="4"/></x:xmpmeta>"#;
        let jpeg = meta::jpeg_insert_markers(sample_jpeg(None), None, Some(xmp), None);
        let tiff = convert(&jpeg, "jpg", &ImageOptions { format: OutputFormat::Tiff, ..Default::default() }, 1).unwrap();
        let webp = convert(&tiff.bytes, "tif", &ImageOptions { format: OutputFormat::Webp, ..Default::default() }, 1).unwrap();
        for bytes in [&tiff.bytes, &webp.bytes] {
            assert!(String::from_utf8_lossy(bytes).contains(r#"xmp:Rating="4""#));
        }
    }

    #[test]
    fn remove_location_also_clears_xmp_gps() {
        let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description exif:GPSLatitude="52,22.5N" exif:GPSLongitude="4,53.4E" xmp:Rating="4"><exif:GPSAltitude>12/1</exif:GPSAltitude><dc:subject>trip</dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let jpeg = meta::jpeg_insert_markers(sample_jpeg(None), None, Some(xmp), None);
        for format in [OutputFormat::Jpeg, OutputFormat::Webp, OutputFormat::Png] {
            let options = ImageOptions { format, metadata: Metadata::KeepAll, strip_gps: true, ..Default::default() };
            let out = written(&convert(&jpeg, "jpg", &options, 1).unwrap());
            let text = String::from_utf8_lossy(&out);
            assert!(!text.contains("exif:GPS"), "{format:?} kept the location");
            assert!(text.contains(r#"xmp:Rating="4""#) && text.contains("<dc:subject>trip</dc:subject>"), "{format:?} lost the rest of the XMP");
        }
    }

    #[test]
    fn huge_pictures_are_refused_before_decoding() {
        let gif = |w: u16, h: u16| {
            let [w0, w1] = w.to_le_bytes();
            let [h0, h1] = h.to_le_bytes();
            [&b"GIF89a"[..], &[w0, w1, h0, h1, 0x80, 0, 0, 0, 0, 0, 255, 255, 255, 0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0, 0x3B]].concat()
        };
        let png = [&b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"[..], &[0, 1, 0, 0, 0, 1, 0, 0, 8, 6, 0, 0, 0, 0, 0, 0, 0]].concat();
        let mut jpeg = sample_jpeg(None);
        let mut sof = 2;
        while jpeg[sof + 1] != 0xC0 {
            sof += 2 + u16::from_be_bytes([jpeg[sof + 2], jpeg[sof + 3]]) as usize;
        }
        jpeg[sof + 5..sof + 9].copy_from_slice(&[0xFF, 0xDC, 0xFF, 0xDC]); // 65,500 x 65,500: libjpeg's largest
        for (file, extension) in [(gif(65535, 65535), "gif"), (png, "png"), (jpeg, "jpg")] {
            let error = convert(&file, extension, &ImageOptions::default(), 1).unwrap_err().to_string();
            assert!(error.starts_with("The picture is too large: "), "{extension}: {error}");
        }
        // 400 MP reads, but not made 16 times larger.
        let options = ImageOptions { resize: Resize::Percent, percent: 400.0, upscale: true, ..Default::default() };
        let error = convert(&gif(20000, 20000), "gif", &options, 1).unwrap_err().to_string();
        assert!(error.starts_with("The output would be too large: 80000 x 80000"), "{error}");
    }

    #[test]
    fn bmp_headers_are_right() {
        let rgb = Raster::new(3, 2, 3, vec![10; 18]).unwrap();
        let bmp = encode_bmp(&rgb);
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize, bmp.len());
        assert_eq!(bmp.len(), 54 + 12 * 2, "rows padded to 4 bytes");
        let decoded = image::load_from_memory(&bmp).unwrap().into_rgb8();
        assert_eq!(decoded.dimensions(), (3, 2));
        let rgba = Raster::new(2, 2, 4, vec![1, 2, 3, 128, 4, 5, 6, 255, 7, 8, 9, 0, 10, 11, 12, 64]).unwrap();
        let decoded = image::load_from_memory(&encode_bmp(&rgba)).unwrap().into_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [1, 2, 3, 128]);
        assert_eq!(decoded.get_pixel(1, 1).0, [10, 11, 12, 64]);
    }

    #[test]
    fn png_tiff_gif_ico_round_trip() {
        let data: Vec<u8> = (0..40 * 30).flat_map(|i| [(i % 251) as u8, (i % 7 * 30) as u8, 200, 255]).collect();
        let raster = Raster::new(40, 30, 4, data).unwrap();
        let mut options = ImageOptions { format: OutputFormat::Png, ..Default::default() };
        for format in [OutputFormat::Png, OutputFormat::Tiff, OutputFormat::Gif, OutputFormat::Ico, OutputFormat::Bmp] {
            options.format = format;
            let bytes = encode(raster.clone(), &options, &cf_native::Meta::default(), None, 1).unwrap();
            let back = decode(&bytes, meta::sniff(&bytes), format.extension(), &ImageOptions::default(), 1).unwrap();
            if format == OutputFormat::Ico {
                assert_eq!((back.raster.width, back.raster.height), (256, 256), "{format:?}: the largest icon");
            } else {
                assert_eq!((back.raster.width, back.raster.height), (40, 30), "{format:?}");
            }
            if matches!(format, OutputFormat::Png | OutputFormat::Tiff | OutputFormat::Bmp) {
                // Lossless, and the opaque alpha was dropped.
                assert_eq!(back.raster.channels, 3, "{format:?}");
                assert_eq!(&back.raster.data[..3], &raster.data[..3], "{format:?}");
            }
        }
    }

    /// A 400x300 photo-like JPEG, optionally with an EXIF orientation.
    fn sample_jpeg(orientation: Option<u16>) -> Vec<u8> {
        let pixels: Vec<u8> = (0..400 * 300).flat_map(|i| [(i % 400 * 255 / 400) as u8, (i / 400 * 255 / 300) as u8, 90]).collect();
        let options = cf_native::jpeg::EncodeOptions { quality: 90, subsampling: cf_native::jpeg::TJSAMP_420, progressive: false, optimize: false };
        let jpeg = cf_native::jpeg::encode(&pixels, 400, 300, 3, &options, None).unwrap();
        match orientation {
            None => jpeg,
            Some(o) => {
                let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
                exif.extend_from_slice(&o.to_le_bytes());
                exif.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
                meta::jpeg_insert_markers(jpeg, Some(&exif), None, None)
            }
        }
    }

    #[test]
    fn jpeg_resizes_are_exact_after_shrink_on_load() {
        let jpeg = sample_jpeg(None);
        for (resize, expect) in [(Resize::Percent, (100, 75)), (Resize::Fit, (160, 120)), (Resize::Keep, (400, 300))] {
            for format in [OutputFormat::Png, OutputFormat::Bmp, OutputFormat::Jpeg, OutputFormat::Webp] {
                let options = ImageOptions { format, resize, percent: 25.0, max_width: 160, max_height: 160, ..Default::default() };
                let out = convert(&jpeg, "jpg", &options, 1).unwrap();
                assert_eq!((out.width, out.height), expect, "{resize:?} to {format:?}");
            }
        }
        let ico = convert(&jpeg, "jpg", &ImageOptions { format: OutputFormat::Ico, ..Default::default() }, 1).unwrap();
        assert_eq!(&ico.bytes[..4], &[0, 0, 1, 0]);
    }

    /// The file as it is written: the bytes with the splice put in.
    fn written(converted: &Converted) -> Vec<u8> {
        match &converted.splice {
            Some((at, extra)) => [&converted.bytes[..*at], extra, &converted.bytes[*at..]].concat(),
            None => converted.bytes.clone(),
        }
    }

    #[test]
    fn same_size_jpeg_keeps_its_orientation_tag_and_subsampling() {
        let jpeg = sample_jpeg(Some(6));
        let options = ImageOptions { format: OutputFormat::Jpeg, quality: 90, ..Default::default() };
        let out = convert(&jpeg, "jpg", &options, 1).unwrap();
        let file = written(&out);
        assert_eq!((out.width, out.height), (400, 300), "stored size: the pixels were not turned");
        assert_eq!(meta::jpeg_markers(&file).exif.as_deref().map(meta::exif_orientation), Some(6));
        assert_eq!(cf_native::jpeg::read_header(&file).unwrap().subsampling, cf_native::jpeg::TJSAMP_420, "4:2:0 kept, not 4:4:4");
        // Without the EXIF kept, the pixels are turned instead.
        let stripped = convert(&jpeg, "jpg", &ImageOptions { metadata: Metadata::StripAll, ..options.clone() }, 1).unwrap();
        assert_eq!((stripped.width, stripped.height), (300, 400));
        // To WebP the picture is turned upright and the tag reset.
        let webp = convert(&jpeg, "jpg", &ImageOptions { format: OutputFormat::Webp, ..Default::default() }, 1).unwrap();
        assert_eq!((webp.width, webp.height), (300, 400));
    }

    #[test]
    fn jpeg_to_webp_through_planes_matches_the_rgb_route() {
        let jpeg = sample_jpeg(Some(6));
        let options = ImageOptions { format: OutputFormat::Webp, quality: 90, resize: Resize::Percent, percent: 50.0, ..Default::default() };
        let planes = jpeg_to_webp_planes(&jpeg, &options, 1).unwrap().unwrap();
        assert_eq!((planes.width, planes.height), (150, 200), "turned upright and halved");
        let rgb_route = {
            let decoded = decode(&jpeg, Sniffed::Jpeg, "jpg", &options, 1).unwrap();
            let raster = decoded.raster.resize(200, 150, Filter::Lanczos3).unwrap().orient(6);
            encode(raster, &options, &cf_native::Meta::default(), None, 1).unwrap()
        };
        let a = cf_native::webp::decode(&planes.bytes).unwrap();
        let b = cf_native::webp::decode(&rgb_route).unwrap();
        assert_eq!((a.width, a.height), (b.width, b.height));
        let diff: f64 = a.pixels.iter().zip(&b.pixels).map(|(x, y)| (*x as f64 - *y as f64).abs()).sum::<f64>() / a.pixels.len() as f64;
        assert!(diff < 2.5, "mean difference {diff}");
    }

    /// GIF quality and speed against NeuQuant on a real photo (run by hand: --ignored). Measured once on a 1.5-MP photo,
    /// one thread: Wu + Floyd-Steinberg 61 ms, PSNR 28.43 dB, blurred 41.37 dB; libimagequant at speed 4 775 ms,
    /// 28.57 dB, 37.05 dB; at speed 10 253 ms, 27.66 dB, 38.66 dB; NeuQuant 251 ms, 29.02 dB, 38.01 dB.
    /// PSNR of the pixels, and of the pictures blurred 3x3 (closer to how dithering is seen).
    #[test]
    #[ignore]
    fn gif_quality() {
        let Ok(path) = std::env::var("CF_GIF_SAMPLE") else { return };
        let data = std::fs::read(path).unwrap();
        let options = ImageOptions { format: OutputFormat::Png, resize: Resize::Percent, percent: 25.0, ..Default::default() };
        let decoded = decode(&data, Sniffed::Jpeg, "jpg", &options, 1).unwrap();
        let (w, h) = options.working_size(decoded.source.0, decoded.source.1);
        let raster = decoded.raster.resize(w, h, Filter::Lanczos3).unwrap().to_rgb();
        let (w, h) = (raster.width as usize, raster.height as usize);
        let blur = |px: &[u8]| -> Vec<f64> {
            let mut out = vec![0.0; px.len()];
            for y in 1..h - 1 {
                for x in 1..w - 1 {
                    for c in 0..3 {
                        let mut s = 0.0;
                        for dy in 0..3 {
                            for dx in 0..3 {
                                s += px[((y + dy - 1) * w + x + dx - 1) * 3 + c] as f64;
                            }
                        }
                        out[(y * w + x) * 3 + c] = s / 9.0;
                    }
                }
            }
            out
        };
        let reference = blur(&raster.data);
        let report = |name: &str, ms: f64, pal: &[[u8; 3]], idx: &[u8]| {
            let px: Vec<u8> = idx.iter().flat_map(|&i| pal[i as usize]).collect();
            let mse = px.iter().zip(&raster.data).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum::<f64>() / px.len() as f64;
            let blurred = blur(&px);
            let bmse = blurred.iter().zip(&reference).map(|(a, b)| (a - b).powi(2)).sum::<f64>() / px.len() as f64;
            let psnr = |m: f64| 10.0 * (255.0f64 * 255.0 / m).log10();
            println!("{name:24} {ms:7.1} ms   PSNR {:5.2} dB   blurred {:5.2} dB", psnr(mse), psnr(bmse));
        };
        let one = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        one.install(|| {
            let t = std::time::Instant::now();
            let pal = quantize::palette(&raster.data, 3, 256);
            let idx = quantize::remap(&raster.data, 3, w, h, &pal, None);
            report("Wu + Floyd-Steinberg", t.elapsed().as_secs_f64() * 1e3, &pal, &idx);
            // The error passed on, in sixteenths: less dithering, smaller GIFs.
            for strength in [16, 14, 12, 10] {
                let idx = quantize::remap_with(&raster.data, 3, w, h, &pal, None, strength);
                let mut frame = gif::Frame { width: w as u16, height: h as u16, ..Default::default() };
                frame.palette = Some(pal.iter().flatten().copied().collect());
                frame.buffer = std::borrow::Cow::Owned(idx.clone());
                let mut out = Vec::new();
                gif::Encoder::new(&mut out, w as u16, h as u16, &[]).unwrap().write_frame(&frame).unwrap();
                report(&format!("  strength {strength}/16, {} KB", out.len() / 1024), 0.0, &pal, &idx);
            }
            let mut rgba = raster.clone().to_rgba();
            let t = std::time::Instant::now();
            let frame = gif::Frame::from_rgba_speed(w as u16, h as u16, &mut rgba.data, 10);
            let pal: Vec<[u8; 3]> = frame.palette.as_ref().unwrap().chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            report("NeuQuant speed 10", t.elapsed().as_secs_f64() * 1e3, &pal, &frame.buffer);
        });
    }

    #[test]
    fn xmp_orientation_is_reset() {
        let xmp = br#"<rdf tiff:Orientation="6"/><tiff:Orientation>8</tiff:Orientation>"#;
        let out = String::from_utf8(xmp_reset_orientation(xmp)).unwrap();
        assert!(out.contains(r#"tiff:Orientation="1""#) && out.contains("<tiff:Orientation>1</tiff:Orientation>"));
    }

    #[test]
    fn xmp_gps_goes_in_every_form() {
        let xmp = "<rdf:Description xmlns:gps=\"x\" exif:GPSLatitude='1N'\n   drone-dji:GpsLongitude=\"2E\" xmp:Rating=\"4\"><exif:GPSVersionID>2.2.0.0</exif:GPSVersionID><exif:GPSFoo/></rdf:Description>";
        let out = String::from_utf8(xmp_strip_gps(xmp.as_bytes())).unwrap();
        assert_eq!(out, "<rdf:Description xmlns:gps=\"x\" xmp:Rating=\"4\"></rdf:Description>");
    }
}
