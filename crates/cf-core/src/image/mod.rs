//! The image converter: one file's bytes in, the new file's bytes out.
//!
//! decode (JPEG shrunk while decoding when the output is at most half the size) -> resize -> turn upright ->
//! fit the output's channels -> encode, carrying the ICC profile, EXIF (orientation reset, location optionally
//! removed), XMP and IPTC across.

pub mod meta;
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
    /// The output's size for a picture displayed at `width` x `height`.
    pub fn target_size(&self, width: u32, height: u32) -> (u32, u32) {
        if width == 0 || height == 0 {
            return (0, 0);
        }
        let by = |scale: f64| ((width as f64 * scale) as u32).max(1).min(65_535 * 4);
        let by_h = |scale: f64| ((height as f64 * scale) as u32).max(1).min(65_535 * 4);
        let scale = match self.resize {
            Resize::Keep => return (width, height),
            Resize::Percent => {
                let s = (self.percent.clamp(1.0, 400.0) / 100.0) as f64;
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
    pub width: u32,
    pub height: u32,
    /// Something the user may want to know (metadata left out, a frame of an animation used).
    pub note: Option<String>,
}

/// What a decoder gives back.
struct Decoded {
    raster: Raster,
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
    Ok(Decoded { raster, orientation, icc: image.icc, exif: image.exif, xmp: image.xmp, iptc: None, note: None })
}

/// Converts one picture. `extension` (lower case, no dot) decides only when the bytes have no signature (TGA).
/// `threads` is how many threads this one picture may use (decoders that can split the work).
pub fn convert(data: &[u8], extension: &str, options: &ImageOptions, threads: u32) -> Result<Converted> {
    let kind = meta::sniff(data);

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
            return Ok(Converted { bytes, width: header.width, height: header.height, note: None });
        }
    }

    let decoded = decode(data, kind, extension, options, threads)?;
    let Decoded { raster, orientation, icc, mut exif, xmp, iptc, note } = decoded;

    // Resize in stored orientation, then turn upright (fewer pixels to turn).
    let turned = orientation >= 5;
    let (display_w, display_h) = if turned { (raster.height, raster.width) } else { (raster.width, raster.height) };
    let (target_w, target_h) = options.target_size(display_w, display_h);
    let (stored_w, stored_h) = if turned { (target_h, target_w) } else { (target_w, target_h) };
    let raster = raster.resize(stored_w, stored_h, options.filter)?;
    let raster = raster.orient(orientation);

    // Metadata for the output.
    let keep_all = options.metadata == Metadata::KeepAll;
    let icc = if options.metadata == Metadata::StripAll { None } else { icc };
    if let Some(exif) = exif.as_mut() {
        meta::exif_reset_orientation(exif);
        if options.strip_gps {
            meta::exif_strip_gps(exif);
        }
    }
    let exif = if keep_all { exif } else { None };
    let xmp = if keep_all { xmp.map(|x| xmp_reset_orientation(&x)) } else { None };
    let iptc = if keep_all { iptc } else { None };
    let meta = cf_native::Meta { icc: icc.as_deref(), exif: exif.as_deref(), xmp: xmp.as_deref() };

    let (width, height) = (raster.width, raster.height);
    let bytes = encode(raster, options, &meta, iptc.as_deref(), threads)?;
    Ok(Converted { bytes, width, height, note })
}

/// The size a picture is displayed at, read from its header only where that is cheap (JPEG, WebP, HEIF, PNG, GIF).
pub fn display_size(data: &[u8]) -> Option<(u32, u32)> {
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
    let (tw, th) = options.target_size(dw, dh);
    let (sw, sh) = if turned { (th, tw) } else { (tw, th) };
    // Decode straight at a smaller size when the output is at most half as large (libjpeg-turbo's DCT scaling).
    let scale = if (sw, sh) != (header.width, header.height) { cf_native::jpeg::scale_for(header.width, header.height, sw, sh) } else { (1, 1) };
    let keep_gray = options.format != OutputFormat::Webp && options.format != OutputFormat::Gif;
    let image = cf_native::jpeg::decode(data, scale, keep_gray).map_err(|e| Error::msg(format!("JPEG: {e}")))?;
    let mut decoded = from_native(image)?;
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
    Ok(Decoded { raster, orientation, icc, exif, xmp, iptc: None, note })
}

fn decode_gif(data: &[u8]) -> Result<Decoded> {
    let fail = |e: gif::DecodingError| Error::msg(format!("GIF: {e}"));
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = options.read_info(Cursor::new(data)).map_err(fail)?;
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
    let note = animated.then(|| "Animated GIF: the first frame was converted.".to_string());
    Ok(Decoded { raster: Raster::new(width.max(1), height.max(1), 4, canvas)?, orientation: 1, icc: None, exif: None, xmp: None, iptc: None, note })
}

fn decode_tiff(data: &[u8]) -> Result<Decoded> {
    use tiff::decoder::{Decoder, DecodingResult};
    use tiff::tags::Tag;
    let fail = |e: tiff::TiffError| Error::msg(format!("TIFF: {e}"));
    let mut decoder = Decoder::new(Cursor::new(data)).map_err(fail)?;
    let (width, height) = decoder.dimensions().map_err(fail)?;
    let color = decoder.colortype().map_err(fail)?;
    let orientation = decoder.get_tag_u32(Tag::Orientation).ok().filter(|o| (1..=8).contains(o)).unwrap_or(1) as u8;
    let icc = decoder.get_tag_u8_vec(Tag::Unknown(34675)).ok();
    let image = decoder.read_image().map_err(fail)?;
    let samples: Vec<u8> = match image {
        DecodingResult::U8(v) => v,
        DecodingResult::U16(v) => v.iter().map(|&s| (s >> 8) as u8).collect(),
        DecodingResult::F32(v) => v.iter().map(|&s| (s.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect(),
        _ => return Err(Error::msg("TIFF: this sample format is not supported.")),
    };
    use tiff::ColorType as C;
    let raster = match color {
        C::Gray(_) => Raster::new(width, height, 1, samples)?,
        C::GrayA(_) => Raster::new(width, height, 4, samples.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect())?,
        C::RGB(_) => Raster::new(width, height, 3, samples)?,
        C::RGBA(_) => Raster::new(width, height, 4, samples)?,
        C::CMYK(_) => {
            let rgb = samples
                .chunks_exact(4)
                .flat_map(|p| {
                    let k = 255 - p[3] as u32;
                    [p[0], p[1], p[2]].map(|c| (((255 - c as u32) * k + 127) / 255) as u8)
                })
                .collect();
            Raster::new(width, height, 3, rgb)?
        }
        other => return Err(Error::msg(format!("TIFF: {other:?} pictures are not supported."))),
    };
    Ok(Decoded { raster, orientation, icc, exif: None, xmp: None, iptc: None, note: None })
}

fn decode_with_image(data: &[u8], format: image::ImageFormat) -> Result<Decoded> {
    let image = image::load_from_memory_with_format(data, format).map_err(|e| Error::msg(format!("{format:?}: {e}")))?;
    let (width, height) = (image.width(), image.height());
    let raster = if image.color().has_alpha() {
        Raster::new(width, height, 4, image.into_rgba8().into_raw())?
    } else if image.color().channel_count() == 1 {
        Raster::new(width, height, 1, image.into_luma8().into_raw())?
    } else {
        Raster::new(width, height, 3, image.into_rgb8().into_raw())?
    };
    Ok(Decoded { raster, orientation: 1, icc: None, exif: None, xmp: None, iptc: None, note: None })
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
            let subsampling = match options.jpeg_subsampling {
                Subsampling::Auto if options.quality >= 90 => cf_native::jpeg::TJSAMP_444,
                Subsampling::Auto => cf_native::jpeg::TJSAMP_420,
                Subsampling::S444 => cf_native::jpeg::TJSAMP_444,
                Subsampling::S422 => cf_native::jpeg::TJSAMP_422,
                Subsampling::S420 => cf_native::jpeg::TJSAMP_420,
            };
            let jpeg_options = cf_native::jpeg::EncodeOptions {
                quality: options.quality.clamp(1, 100),
                subsampling,
                progressive: options.jpeg_progressive,
                optimize: options.jpeg_optimize,
            };
            let bytes = cf_native::jpeg::encode(&raster.data, raster.width, raster.height, raster.channels as u32, &jpeg_options, meta.icc).map_err(Error::msg)?;
            Ok(meta::jpeg_insert_markers(bytes, meta.exif, meta.xmp, iptc))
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
        OutputFormat::Tiff => encode_tiff(&raster, options.tiff_compression, meta.icc),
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

fn encode_tiff(raster: &Raster, compression: TiffCompression, icc: Option<&[u8]>) -> Result<Vec<u8>> {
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
                if let Some(icc) = icc {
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

fn encode_gif(raster: Raster) -> Result<Vec<u8>> {
    let fail = |e: gif::EncodingError| Error::msg(format!("GIF: {e}"));
    if raster.width > 65_535 || raster.height > 65_535 {
        return Err(Error::msg("GIF pictures are at most 65535 pixels on a side."));
    }
    let mut rgba = raster.to_rgba();
    let mut out = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut out, rgba.width as u16, rgba.height as u16, &[]).map_err(fail)?;
        // NeuQuant at speed 10: a good palette without the wait.
        let frame = gif::Frame::from_rgba_speed(rgba.width as u16, rgba.height as u16, &mut rgba.data, 10);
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
        let png = encode_png(&square, 9, &cf_native::Meta::default())?;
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

    #[test]
    fn xmp_orientation_is_reset() {
        let xmp = br#"<rdf tiff:Orientation="6"/><tiff:Orientation>8</tiff:Orientation>"#;
        let out = String::from_utf8(xmp_reset_orientation(xmp)).unwrap();
        assert!(out.contains(r#"tiff:Orientation="1""#) && out.contains("<tiff:Orientation>1</tiff:Orientation>"));
    }
}
