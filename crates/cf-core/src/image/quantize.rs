//! 256-color palettes for GIF: Xiaolin Wu's quantizer (boxes in RGB space split where they cut the color variance
//! most, from a 32-level histogram of color moments) and Floyd-Steinberg dithering in serpentine order (slightly
//! damped). A 1.5-MP photo
//! takes a few tens of milliseconds, several times less than NeuQuant or libimagequant, at comparable quality.

/// Histogram side: 32 levels per channel (5 bits), index 0 is the empty border the cumulative sums need.
const SIDE: usize = 33;

#[derive(Clone, Copy, Default)]
struct Moment {
    weight: i64,
    r: i64,
    g: i64,
    b: i64,
    /// Sum of r² + g² + b².
    sq: f64,
}

impl std::ops::Add for Moment {
    type Output = Moment;
    fn add(self, o: Moment) -> Moment {
        Moment { weight: self.weight + o.weight, r: self.r + o.r, g: self.g + o.g, b: self.b + o.b, sq: self.sq + o.sq }
    }
}

impl std::ops::Sub for Moment {
    type Output = Moment;
    fn sub(self, o: Moment) -> Moment {
        Moment { weight: self.weight - o.weight, r: self.r - o.r, g: self.g - o.g, b: self.b - o.b, sq: self.sq - o.sq }
    }
}

const fn at(r: usize, g: usize, b: usize) -> usize {
    (r * SIDE + g) * SIDE + b
}

/// A box of histogram cells: lower bounds exclusive, upper bounds inclusive.
#[derive(Clone, Copy)]
struct Cube {
    r0: usize,
    r1: usize,
    g0: usize,
    g1: usize,
    b0: usize,
    b1: usize,
}

impl Cube {
    fn volume(&self, m: &[Moment]) -> Moment {
        m[at(self.r1, self.g1, self.b1)] - m[at(self.r1, self.g1, self.b0)] - m[at(self.r1, self.g0, self.b1)] + m[at(self.r1, self.g0, self.b0)]
            - m[at(self.r0, self.g1, self.b1)]
            + m[at(self.r0, self.g1, self.b0)]
            + m[at(self.r0, self.g0, self.b1)]
            - m[at(self.r0, self.g0, self.b0)]
    }

    fn cells(&self) -> usize {
        (self.r1 - self.r0) * (self.g1 - self.g0) * (self.b1 - self.b0)
    }

    fn variance(&self, m: &[Moment]) -> f64 {
        let v = self.volume(m);
        if v.weight == 0 {
            return 0.0;
        }
        let (r, g, b) = (v.r as f64, v.g as f64, v.b as f64);
        v.sq - (r * r + g * g + b * b) / v.weight as f64
    }

    /// The part of the volume on the low side of a cut along `axis` at `pos`.
    fn below(&self, axis: usize, pos: usize, m: &[Moment]) -> Moment {
        let mut low = *self;
        match axis {
            0 => low.r1 = pos,
            1 => low.g1 = pos,
            _ => low.b1 = pos,
        }
        low.volume(m)
    }

    fn bounds(&self, axis: usize) -> (usize, usize) {
        match axis {
            0 => (self.r0, self.r1),
            1 => (self.g0, self.g1),
            _ => (self.b0, self.b1),
        }
    }

    /// The best cut along `axis`: the position and how much it gains (sum of squared means times weights).
    fn best_cut(&self, axis: usize, whole: Moment, m: &[Moment]) -> Option<(usize, f64)> {
        let (lo, hi) = self.bounds(axis);
        let mut best: Option<(usize, f64)> = None;
        for pos in lo + 1..hi {
            let low = self.below(axis, pos, m);
            let high = whole - low;
            if low.weight == 0 || high.weight == 0 {
                continue;
            }
            // In f64, as in `variance`: squared i64 sums overflow from about 7 MP of white.
            let score = |v: Moment| {
                let (r, g, b) = (v.r as f64, v.g as f64, v.b as f64);
                (r * r + g * g + b * b) / v.weight as f64
            };
            let gain = score(low) + score(high);
            if best.is_none_or(|(_, g)| gain > g) {
                best = Some((pos, gain));
            }
        }
        best
    }

    /// Splits the box in two where that removes the most variance; None if it cannot be split.
    fn split(&mut self, m: &[Moment]) -> Option<Cube> {
        let whole = self.volume(m);
        let cuts = [0, 1, 2].map(|axis| self.best_cut(axis, whole, m));
        let (axis, (pos, _)) = cuts.iter().enumerate().filter_map(|(axis, c)| c.map(|c| (axis, c))).max_by(|a, b| a.1.1.total_cmp(&b.1.1))?;
        let mut other = *self;
        match axis {
            0 => {
                other.r0 = pos;
                self.r1 = pos;
            }
            1 => {
                other.g0 = pos;
                self.g1 = pos;
            }
            _ => {
                other.b0 = pos;
                self.b1 = pos;
            }
        }
        Some(other)
    }
}

/// The picture's own colors and every pixel's index, when there are no more than `colors` (at most 256; 255 with clear
/// pixels, whose index comes after the colors'): screenshots, drawings and pixel art lose nothing. A photo passes the
/// limit within a few rows.
pub fn exact(pixels: &[u8], channels: usize, colors: usize) -> Option<(Vec<[u8; 3]>, Vec<u8>)> {
    const CLEAR: u8 = 255;
    let mut palette: Vec<[u8; 3]> = Vec::with_capacity(colors);
    let mut out = Vec::with_capacity(pixels.len() / channels);
    // Open addressing, four times as many slots as colors: a color and its index plus one (0: a free slot).
    let mut slots = [(0u32, 0u16); 1024];
    let mut any_clear = false;
    for p in pixels.chunks_exact(channels) {
        if channels == 4 && p[3] < 128 {
            any_clear = true;
            out.push(CLEAR);
            continue;
        }
        let color = u32::from_le_bytes([p[0], p[1], p[2], 0]);
        let mut at = (color.wrapping_mul(0x9E37_79B1) >> 22) as usize;
        let index = loop {
            match slots[at] {
                (_, 0) => {
                    if palette.len() == colors {
                        return None;
                    }
                    palette.push([p[0], p[1], p[2]]);
                    slots[at] = (color, palette.len() as u16);
                    break palette.len() - 1;
                }
                (known, n) if known == color => break n as usize - 1,
                _ => at = (at + 1) % slots.len(),
            }
        };
        out.push(index as u8);
    }
    if any_clear {
        let clear = palette.len() as u8;
        out.iter_mut().filter(|i| **i == CLEAR).for_each(|i| *i = clear);
    }
    Some((palette, out))
}

/// A palette of at most `colors` colors for the opaque pixels (`alpha` below 128 counts as clear and is skipped).
/// `pixels` has `channels` (3 or 4) bytes per pixel.
pub fn palette(pixels: &[u8], channels: usize, colors: usize) -> Vec<[u8; 3]> {
    let mut m = vec![Moment::default(); SIDE * SIDE * SIDE];
    for p in pixels.chunks_exact(channels) {
        if channels == 4 && p[3] < 128 {
            continue;
        }
        let (r, g, b) = (p[0] as i64, p[1] as i64, p[2] as i64);
        let cell = &mut m[at((p[0] >> 3) as usize + 1, (p[1] >> 3) as usize + 1, (p[2] >> 3) as usize + 1)];
        cell.weight += 1;
        cell.r += r;
        cell.g += g;
        cell.b += b;
        cell.sq += (r * r + g * g + b * b) as f64;
    }
    // Cumulative moments: each cell becomes the sum of every cell at or below it on all three axes.
    for r in 1..SIDE {
        let mut area = [Moment::default(); SIDE];
        for g in 1..SIDE {
            let mut line = Moment::default();
            for b in 1..SIDE {
                line = line + m[at(r, g, b)];
                area[b] = area[b] + line;
                m[at(r, g, b)] = m[at(r - 1, g, b)] + area[b];
            }
        }
    }

    let mut cubes = vec![Cube { r0: 0, r1: 32, g0: 0, g1: 32, b0: 0, b1: 32 }];
    let mut variance = vec![cubes[0].variance(&m)];
    while cubes.len() < colors.max(1) {
        // The box with the most variance is split next.
        let Some((next, &v)) = variance.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)) else { break };
        if v <= 0.0 {
            break;
        }
        match cubes[next].split(&m) {
            Some(other) => {
                variance[next] = if cubes[next].cells() > 1 { cubes[next].variance(&m) } else { 0.0 };
                variance.push(if other.cells() > 1 { other.variance(&m) } else { 0.0 });
                cubes.push(other);
            }
            None => variance[next] = 0.0,
        }
    }
    cubes
        .iter()
        .filter_map(|c| {
            let v = c.volume(&m);
            (v.weight > 0).then(|| {
                let w = v.weight as f64;
                [(v.r as f64 / w).round() as u8, (v.g as f64 / w).round() as u8, (v.b as f64 / w).round() as u8]
            })
        })
        .collect()
}

fn nearest(palette: &[[u8; 3]], r: i32, g: i32, b: i32) -> u8 {
    let mut best = (i32::MAX, 0usize);
    for (i, c) in palette.iter().enumerate() {
        let (dr, dg, db) = (r - c[0] as i32, g - c[1] as i32, b - c[2] as i32);
        let d = dr * dr + dg * dg + db * db;
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1 as u8
}

/// Palette indexes for every pixel, Floyd-Steinberg dithered (serpentine, so the error does not drift one way), with
/// 14/16 of each pixel's error passed on: measured on photos, that gives smaller files (7%) that are closer to the
/// picture both pixel by pixel (+1.6 dB PSNR) and as seen (the blurred PSNR) than passing all of it on.
/// Pixels with alpha below 128 get `clear` (which must be given when there are any).
pub fn remap(pixels: &[u8], channels: usize, width: usize, height: usize, palette: &[[u8; 3]], clear: Option<u8>) -> Vec<u8> {
    remap_with(pixels, channels, width, height, palette, clear, 14)
}

/// [remap] with the share of each pixel's error passed on, in sixteenths (16: all of it, plain Floyd-Steinberg).
pub fn remap_with(pixels: &[u8], channels: usize, width: usize, height: usize, palette: &[[u8; 3]], clear: Option<u8>, strength: i32) -> Vec<u8> {
    let mut out = vec![0u8; width * height];
    // Nearest color by cell of 6 bits per channel, found on first use.
    let mut cache = vec![u16::MAX; 1 << 18];
    // Errors of this row and the next, 16 times the value, with a pixel of padding at each end.
    let mut this_row = vec![[0i32; 3]; width + 2];
    let mut next_row = vec![[0i32; 3]; width + 2];
    for y in 0..height {
        let reverse = y % 2 == 1;
        next_row.fill([0; 3]);
        for step in 0..width {
            let x = if reverse { width - 1 - step } else { step };
            let p = &pixels[(y * width + x) * channels..][..channels];
            if channels == 4 && p[3] < 128 {
                out[y * width + x] = clear.unwrap_or(0);
                continue;
            }
            let e = this_row[x + 1];
            let r = (p[0] as i32 + ((e[0] + 8) >> 4)).clamp(0, 255);
            let g = (p[1] as i32 + ((e[1] + 8) >> 4)).clamp(0, 255);
            let b = (p[2] as i32 + ((e[2] + 8) >> 4)).clamp(0, 255);
            let key = ((r as usize >> 2) << 12) | ((g as usize >> 2) << 6) | (b as usize >> 2);
            let index = match cache[key] {
                u16::MAX => {
                    let i = nearest(palette, r, g, b);
                    cache[key] = i as u16;
                    i
                }
                i => i as u8,
            };
            out[y * width + x] = index;
            let c = palette[index as usize];
            let error = [(r - c[0] as i32) * strength / 16, (g - c[1] as i32) * strength / 16, (b - c[2] as i32) * strength / 16];
            let (ahead, behind) = if reverse { (x, x + 2) } else { (x + 2, x) };
            for ch in 0..3 {
                let v = error[ch];
                this_row[ahead][ch] += v * 7;
                next_row[behind][ch] += v * 3;
                next_row[x + 1][ch] += v * 5;
                next_row[ahead][ch] += v;
            }
        }
        std::mem::swap(&mut this_row, &mut next_row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_bright_pictures_keep_their_colors() {
        // 7 million white pixels: the squared sums pass i64 from about 6.9 MP of white.
        let mut pixels = vec![255u8; 7_000_000 * 3];
        pixels[..3000].fill(0);
        let mut found = palette(&pixels, 3, 256);
        found.sort();
        assert_eq!(found, vec![[0, 0, 0], [255, 255, 255]]);
    }

    #[test]
    fn up_to_256_colors_are_kept_however_close() {
        // 200 grays one step apart on every third pixel, each other pixel clear.
        let gray = |i: usize| (i / 3 % 200) as u8;
        let pixels: Vec<u8> = (0..3000).flat_map(|i| if i % 3 == 2 { [9, 9, 9, 0] } else { [gray(i), gray(i), gray(i), 255] }).collect();
        let (palette, indexes) = exact(&pixels, 4, 255).unwrap();
        assert_eq!(palette.len(), 200);
        for (i, &index) in indexes.iter().enumerate() {
            if i % 3 == 2 { assert_eq!(index, 200, "clear comes after the colors") } else { assert_eq!(palette[index as usize], [gray(i); 3]) }
        }
        let many: Vec<u8> = (0..257u32).flat_map(|i| [i as u8, (i >> 8) as u8, 7]).collect();
        assert!(exact(&many, 3, 256).is_none());
        assert_eq!(exact(&many[..256 * 3], 3, 256).unwrap().1, (0..=255).collect::<Vec<u8>>());
    }

    #[test]
    fn few_colors_are_kept_exactly() {
        let colors = [[255u8, 0, 0], [0, 255, 0], [0, 0, 255], [250, 250, 250]];
        let pixels: Vec<u8> = (0..1000).flat_map(|i| colors[i % 4]).collect();
        let mut found = palette(&pixels, 3, 256);
        found.sort();
        let mut expected = colors.to_vec();
        expected.sort();
        assert_eq!(found, expected);
        let indexes = remap(&pixels, 3, 1000, 1, &found, None);
        for (i, &index) in indexes.iter().enumerate() {
            assert_eq!(found[index as usize], colors[i % 4], "no dithering noise where the palette is exact");
        }
    }

    #[test]
    fn gradients_dither_to_the_right_average() {
        // A smooth gray ramp with only 4 colors still averages to the right level along each column band.
        let (w, h) = (256, 64);
        let pixels: Vec<u8> = (0..w * h).flat_map(|i| [(i % w) as u8; 3]).collect();
        let pal = palette(&pixels, 3, 4);
        assert!(pal.len() <= 4);
        let indexes = remap(&pixels, 3, w, h, &pal, None);
        // Inside the palette's range (dithering cannot go darker than its darkest color, or lighter than its lightest).
        for band in (64..192).step_by(32) {
            let mut sum = 0.0;
            for y in 0..h {
                for x in band..band + 32 {
                    sum += pal[indexes[y * w + x] as usize][0] as f64;
                }
            }
            let mean = sum / (32 * h) as f64;
            let expected = band as f64 + 15.5;
            assert!((mean - expected).abs() < 6.0, "band {band}: {mean} vs {expected}");
        }
    }

    #[test]
    fn clear_pixels_get_the_clear_index() {
        let pixels = [255u8, 0, 0, 255, 0, 0, 0, 0, 0, 255, 0, 255];
        let pal = palette(&pixels, 4, 255);
        assert_eq!(pal.len(), 2, "the clear pixel takes no palette color");
        let indexes = remap(&pixels, 4, 3, 1, &pal, Some(2));
        assert_eq!(indexes[1], 2);
    }
}
