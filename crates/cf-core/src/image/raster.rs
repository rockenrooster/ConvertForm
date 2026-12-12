//! Pixels in memory and what is done to them: resizing (SIMD Lanczos and friends), turning upright, removing or
//! flattening alpha, and changing the channel count.

use fast_image_resize as fr;
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// 8-bit pixels: 1 (gray), 3 (RGB) or 4 (RGBA, straight alpha) channels, rows packed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub channels: u8,
    pub data: Vec<u8>,
}

/// A dropped picture's buffer goes back to the thread's pool for the next picture (see cf_native::pool).
impl Drop for Raster {
    fn drop(&mut self) {
        cf_native::pool::give(std::mem::take(&mut self.data));
    }
}

impl Raster {
    pub fn new(width: u32, height: u32, channels: u8, data: Vec<u8>) -> Result<Raster> {
        if !matches!(channels, 1 | 3 | 4) || data.len() != width as usize * height as usize * channels as usize || width == 0 || height == 0 {
            return Err(Error::msg("The decoder returned an empty or malformed picture."));
        }
        Ok(Raster { width, height, channels, data })
    }

    pub fn has_alpha(&self) -> bool {
        self.channels == 4
    }

    /// True when every pixel is fully opaque (alpha 255).
    pub fn alpha_is_opaque(&self) -> bool {
        self.channels != 4 || self.data.chunks_exact(4).all(|px| px[3] == 255)
    }

    /// Drops the alpha channel without blending (for pictures whose alpha is all opaque).
    pub fn drop_alpha(self) -> Raster {
        if self.channels != 4 {
            return self;
        }
        let mut data = Vec::with_capacity(self.data.len() / 4 * 3);
        for px in self.data.chunks_exact(4) {
            data.extend_from_slice(&px[..3]);
        }
        Raster { width: self.width, height: self.height, channels: 3, data }
    }

    /// Blends transparency onto `background` (for formats without alpha: JPEG, BMP 24-bit).
    pub fn flatten(self, background: [u8; 3]) -> Raster {
        if self.channels != 4 {
            return self;
        }
        let mut data = Vec::with_capacity(self.data.len() / 4 * 3);
        for px in self.data.chunks_exact(4) {
            let a = px[3] as u32;
            for c in 0..3 {
                data.push(((px[c] as u32 * a + background[c] as u32 * (255 - a) + 127) / 255) as u8);
            }
        }
        Raster { width: self.width, height: self.height, channels: 3, data }
    }

    pub fn to_rgb(self) -> Raster {
        match self.channels {
            1 => {
                let data = self.data.iter().flat_map(|&g| [g, g, g]).collect();
                Raster { width: self.width, height: self.height, channels: 3, data }
            }
            _ => self,
        }
    }

    pub fn to_rgba(self) -> Raster {
        match self.channels {
            1 => Raster { width: self.width, height: self.height, channels: 4, data: self.data.iter().flat_map(|&g| [g, g, g, 255]).collect() },
            3 => Raster { width: self.width, height: self.height, channels: 4, data: self.data.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() },
            _ => self,
        }
    }

    /// True when R = G = B everywhere (a gray picture stored as color).
    pub fn is_gray(&self) -> bool {
        match self.channels {
            1 => true,
            3 => self.data.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]),
            _ => false,
        }
    }

    /// Turns the picture upright for an EXIF orientation (1-8).
    pub fn orient(self, orientation: u8) -> Raster {
        if !(2..=8).contains(&orientation) {
            return self;
        }
        let (w, h, c) = (self.width as usize, self.height as usize, self.channels as usize);
        // Orientations 5-8 swap width and height.
        let (ow, oh) = if orientation >= 5 { (h, w) } else { (w, h) };
        let mut out = cf_native::pool::take(self.data.len());
        for y in 0..h {
            let row = &self.data[y * w * c..(y + 1) * w * c];
            for x in 0..w {
                // Where source pixel (x, y) lands in the upright picture.
                let (dx, dy) = match orientation {
                    2 => (w - 1 - x, y),
                    3 => (w - 1 - x, h - 1 - y),
                    4 => (x, h - 1 - y),
                    5 => (y, x),
                    6 => (h - 1 - y, x),
                    7 => (h - 1 - y, w - 1 - x),
                    _ => (y, w - 1 - x), // 8
                };
                let to = (dy * ow + dx) * c;
                out[to..to + c].copy_from_slice(&row[x * c..x * c + c]);
            }
        }
        Raster { width: ow as u32, height: oh as u32, channels: self.channels, data: out }
    }

    /// Fits the picture into a square canvas of `size` (transparent padding), for icons.
    pub fn fit_square(self, size: u32, filter: Filter) -> Result<Raster> {
        let rgba = self.to_rgba();
        let scale = size as f64 / rgba.width.max(rgba.height) as f64;
        let w = ((rgba.width as f64 * scale).round() as u32).clamp(1, size);
        let h = ((rgba.height as f64 * scale).round() as u32).clamp(1, size);
        let resized = rgba.resize(w, h, filter)?;
        let mut out = vec![0u8; size as usize * size as usize * 4];
        let (ox, oy) = ((size - w) / 2, (size - h) / 2);
        for y in 0..h as usize {
            let src = &resized.data[y * w as usize * 4..(y + 1) * w as usize * 4];
            let start = ((oy as usize + y) * size as usize + ox as usize) * 4;
            out[start..start + src.len()].copy_from_slice(src);
        }
        Raster::new(size, size, 4, out)
    }

    /// Resizes to exactly `width` x `height` (alpha-aware: colors are premultiplied while filtering).
    pub fn resize(mut self, width: u32, height: u32, filter: Filter) -> Result<Raster> {
        if width == self.width && height == self.height {
            return Ok(self);
        }
        let pixel_type = match self.channels {
            1 => fr::PixelType::U8,
            3 => fr::PixelType::U8x3,
            _ => fr::PixelType::U8x4,
        };
        let (width, height) = (width.max(1), height.max(1));
        let data = std::mem::take(&mut self.data);
        let src = fr::images::Image::from_vec_u8(self.width, self.height, data, pixel_type).map_err(|e| Error::msg(format!("Resize: {e}")))?;
        // The output buffer from the pool: the resizer writes every pixel.
        let out = cf_native::pool::take(width as usize * height as usize * self.channels as usize);
        let mut dst = fr::images::Image::from_vec_u8(width, height, out, pixel_type).map_err(|e| Error::msg(format!("Resize: {e}")))?;
        let options = fr::ResizeOptions::new().resize_alg(filter.algorithm(self.width, self.height, width, height));
        let mut resizer = fr::Resizer::new();
        resizer.resize(&src, &mut dst, &options).map_err(|e| Error::msg(format!("Resize: {e}")))?;
        cf_native::pool::give(src.into_vec());
        Ok(Raster { width: dst.width(), height: dst.height(), channels: self.channels, data: dst.into_vec() })
    }
}

/// The resampling filter.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Filter {
    /// Sharp and clean: the usual choice for photos (libvips' thumbnail uses it).
    #[default]
    Lanczos3,
    /// A little softer than Lanczos, fewer halos.
    CatmullRom,
    /// Soft, no ringing at all.
    Mitchell,
    /// Averages whole pixels: smooth reductions of line art and text.
    Area,
    Bilinear,
    /// No smoothing (pixel art).
    Nearest,
}

impl Filter {
    pub const ALL: [Filter; 6] = [Filter::Lanczos3, Filter::CatmullRom, Filter::Mitchell, Filter::Area, Filter::Bilinear, Filter::Nearest];

    pub fn label(self) -> &'static str {
        match self {
            Filter::Lanczos3 => "Lanczos (sharp)",
            Filter::CatmullRom => "Catmull-Rom",
            Filter::Mitchell => "Mitchell (soft)",
            Filter::Area => "Area average",
            Filter::Bilinear => "Bilinear",
            Filter::Nearest => "Nearest (pixel art)",
        }
    }

    fn algorithm(self, sw: u32, sh: u32, dw: u32, dh: u32) -> fr::ResizeAlg {
        match self {
            Filter::Lanczos3 => fr::ResizeAlg::Convolution(fr::FilterType::Lanczos3),
            Filter::CatmullRom => fr::ResizeAlg::Convolution(fr::FilterType::CatmullRom),
            Filter::Mitchell => fr::ResizeAlg::Convolution(fr::FilterType::Mitchell),
            Filter::Bilinear => fr::ResizeAlg::Convolution(fr::FilterType::Bilinear),
            Filter::Nearest => fr::ResizeAlg::Nearest,
            Filter::Area => {
                // Box filter over the source pixels that make each output pixel (an upscale falls back to bilinear).
                if dw < sw && dh < sh { fr::ResizeAlg::Convolution(fr::FilterType::Box) } else { fr::ResizeAlg::Convolution(fr::FilterType::Bilinear) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3x2 RGB with distinct pixels 0..6 (value = index * 10 in all channels).
    fn sample() -> Raster {
        let data = (0..6u8).flat_map(|i| [i * 10, i * 10, i * 10]).collect();
        Raster::new(3, 2, 3, data).unwrap()
    }

    fn px(r: &Raster, x: usize, y: usize) -> u8 {
        r.data[(y * r.width as usize + x) * r.channels as usize]
    }

    #[test]
    fn orientations_turn_pixels_upright() {
        // Source layout:  0 1 2 / 3 4 5
        let r6 = sample().orient(6); // rotate 90 CW: 3 0 / 4 1 / 5 2
        assert_eq!((r6.width, r6.height), (2, 3));
        assert_eq!([px(&r6, 0, 0), px(&r6, 1, 0), px(&r6, 0, 2), px(&r6, 1, 2)], [30, 0, 50, 20]);
        let r8 = sample().orient(8); // rotate 90 CCW: 2 5 / 1 4 / 0 3
        assert_eq!([px(&r8, 0, 0), px(&r8, 1, 0), px(&r8, 0, 2)], [20, 50, 0]);
        let r3 = sample().orient(3); // 180: 5 4 3 / 2 1 0
        assert_eq!([px(&r3, 0, 0), px(&r3, 2, 1)], [50, 0]);
        let r2 = sample().orient(2); // mirror: 2 1 0 / 5 4 3
        assert_eq!([px(&r2, 0, 0), px(&r2, 0, 1)], [20, 50]);
        let r5 = sample().orient(5); // transpose: 0 3 / 1 4 / 2 5
        assert_eq!([px(&r5, 1, 0), px(&r5, 0, 2)], [30, 20]);
        let r7 = sample().orient(7); // transverse: 5 2 / 4 1 / 3 0
        assert_eq!([px(&r7, 0, 0), px(&r7, 1, 2)], [50, 0]);
        assert_eq!(sample().orient(1), sample());
    }

    #[test]
    fn alpha_is_handled() {
        let rgba = Raster::new(2, 1, 4, vec![255, 0, 0, 255, 0, 0, 255, 0]).unwrap();
        assert!(!rgba.alpha_is_opaque());
        let flat = rgba.clone().flatten([255, 255, 255]);
        assert_eq!(flat.data, vec![255, 0, 0, 255, 255, 255]);
        let opaque = Raster::new(1, 1, 4, vec![1, 2, 3, 255]).unwrap();
        assert!(opaque.alpha_is_opaque());
        assert_eq!(opaque.drop_alpha().data, vec![1, 2, 3]);
    }

    #[test]
    fn resizing_keeps_flat_colors() {
        let flat = Raster::new(64, 48, 3, vec![120; 64 * 48 * 3]).unwrap();
        for filter in Filter::ALL {
            let small = flat.clone().resize(16, 12, filter).unwrap();
            assert_eq!((small.width, small.height, small.data.len()), (16, 12, 16 * 12 * 3));
            assert!(small.data.iter().all(|&v| v.abs_diff(120) <= 1), "{filter:?}");
        }
        let icon = flat.fit_square(32, Filter::Lanczos3).unwrap();
        assert_eq!((icon.width, icon.height, icon.channels), (32, 32, 4));
        // 64x48 in a 32 square: 32x24, padded 4 rows top and bottom.
        assert_eq!(icon.data[3], 0, "the corner is transparent padding");
        assert_eq!(icon.data[(16 * 32 + 16) * 4 + 3], 255);
    }
}
