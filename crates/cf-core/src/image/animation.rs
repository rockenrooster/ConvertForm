//! Animated GIF to animated WebP: every frame put together as a player shows it, resized, with its time.

use gif::{DisposalMethod, Repeat};

use super::{Converted, ImageOptions, Raster};
use crate::{Error, Result};

/// None for a GIF with one frame (a still picture: the ordinary path has more ways to save it well), or one larger than
/// a WebP can be.
pub(super) fn gif_to_webp(data: &[u8], options: &ImageOptions) -> Result<Option<Converted>> {
    let fail = |e: gif::DecodingError| Error::msg(format!("GIF: {e}"));
    let mut decoder = super::open_gif(data).map_err(fail)?;
    let (width, height) = (decoder.width() as usize, decoder.height() as usize);
    let size = options.working_size(width as u32, height as u32);
    if width == 0 || height == 0 || size.0 > 16_383 || size.1 > 16_383 {
        return Ok(None);
    }
    let webp = cf_native::webp::Options {
        quality: options.quality.clamp(1, 100) as f32,
        method: options.webp_effort.min(6),
        lossless: options.webp_lossless || options.quality >= 100,
        near_lossless: None,
        exact: false,
        threads: false,
        sharp_yuv: options.webp_sharp_yuv,
        alpha_quality: 100,
    };
    let picture = |canvas: &[u8]| -> Result<Vec<u8>> {
        let mut frame = Raster::new(width as u32, height as u32, 4, canvas.to_vec())?.resize(size.0, size.1, options.filter)?;
        Ok(std::mem::take(&mut frame.data))
    };

    let mut canvas = vec![0u8; width * height * 4];
    // The canvas before the last frame was drawn, when that frame is to be taken off again.
    let mut before: Option<Vec<u8>> = None;
    let mut last: Option<(DisposalMethod, [usize; 4])> = None;
    let mut first: Option<Vec<u8>> = None;
    let mut animation = None;
    let (mut time, mut frames) = (0i32, 0u32);
    let mut note = None;
    loop {
        super::go_on()?;
        let frame = match decoder.read_next_frame() {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            // What came before the damage is worth keeping, as browsers show it.
            Err(_) if frames >= 2 => {
                note = Some(format!("The GIF is damaged after frame {frames}: the frames before were converted."));
                break;
            }
            Err(e) => return Err(fail(e)),
        };
        // The last frame's way of leaving the screen.
        match last {
            Some((DisposalMethod::Background, [x0, y0, x1, y1])) => (y0..y1).for_each(|y| canvas[(y * width + x0) * 4..(y * width + x1) * 4].fill(0)),
            Some((DisposalMethod::Previous, _)) => {
                if let Some(saved) = before.take() {
                    canvas = saved;
                }
            }
            _ => {}
        }
        if frame.dispose == DisposalMethod::Previous {
            before = Some(canvas.clone());
        }
        let (x0, y0) = ((frame.left as usize).min(width), (frame.top as usize).min(height));
        let (x1, y1) = ((x0 + frame.width as usize).min(width), (y0 + frame.height as usize).min(height));
        for (y, row) in (y0..y1).zip(frame.buffer.chunks_exact(frame.width.max(1) as usize * 4)) {
            for (to, from) in canvas[(y * width + x0) * 4..(y * width + x1) * 4].chunks_exact_mut(4).zip(row.chunks_exact(4)) {
                if from[3] != 0 {
                    to.copy_from_slice(from);
                }
            }
        }
        last = Some((frame.dispose, [x0, y0, x1, y1]));
        // In hundredths of a second; browsers show 0 and 1 as a tenth.
        let shown = if frame.delay <= 1 { 100 } else { frame.delay as i32 * 10 };
        frames += 1;
        if frames == 1 {
            first = Some(picture(&canvas)?);
        } else {
            let animation = match &mut animation {
                Some(animation) => animation,
                none => {
                    // GIF counts the repeats after the first play, WebP the plays.
                    let loops = match decoder.repeat() {
                        Repeat::Infinite => 0,
                        Repeat::Finite(n) => n.saturating_add(1),
                    };
                    let mut started = cf_native::webp::Animation::new(size.0, size.1, loops, &webp).map_err(Error::msg)?;
                    started.add(&first.take().unwrap_or_default(), 0).map_err(Error::msg)?;
                    none.insert(started)
                }
            };
            animation.add(&picture(&canvas)?, time).map_err(Error::msg)?;
        }
        time = time.saturating_add(shown);
    }
    let Some(animation) = animation else { return Ok(None) };
    let bytes = animation.finish(time).map_err(Error::msg)?;
    Ok(Some(Converted { bytes, splice: None, width: size.0, height: size.1, note, same_size: size == (width as u32, height as u32) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{OutputFormat, Resize};

    /// Three frames on 40x30: a red screen for 0.5 s; a green corner for 0.2 s that then goes; a blue corner.
    fn gif() -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut out, 40, 30, &[]).unwrap();
            encoder.set_repeat(Repeat::Finite(2)).unwrap();
            let mut add = |w: u16, h: u16, left: u16, color: [u8; 4], delay: u16, dispose: DisposalMethod| {
                let mut pixels = color.repeat(w as usize * h as usize);
                let mut frame = gif::Frame::from_rgba(w, h, &mut pixels);
                (frame.left, frame.delay, frame.dispose) = (left, delay, dispose);
                encoder.write_frame(&frame).unwrap();
            };
            add(40, 30, 0, [255, 0, 0, 255], 50, DisposalMethod::Keep);
            add(10, 10, 30, [0, 255, 0, 255], 20, DisposalMethod::Previous);
            add(10, 10, 0, [0, 0, 255, 255], 0, DisposalMethod::Keep);
        }
        out
    }

    /// (loops, each frame's milliseconds) from the file's chunks.
    fn timing(webp: &[u8]) -> (u16, Vec<u32>) {
        let (mut at, mut loops, mut frames) = (12, 0, Vec::new());
        while at + 8 <= webp.len() {
            let size = u32::from_le_bytes(webp[at + 4..at + 8].try_into().unwrap()) as usize;
            let body = &webp[at + 8..];
            match &webp[at..at + 4] {
                b"ANIM" => loops = u16::from_le_bytes([body[4], body[5]]),
                b"ANMF" => frames.push(u32::from_le_bytes([body[12], body[13], body[14], 0])),
                _ => {}
            }
            at += 8 + size + size % 2;
        }
        (loops, frames)
    }

    #[test]
    fn an_animated_gif_stays_animated_in_webp() {
        let options = ImageOptions { format: OutputFormat::Webp, resize: Resize::Percent, percent: 50.0, ..Default::default() };
        let out = crate::image::convert(&gif(), "gif", &options, 1).unwrap();
        assert_eq!((out.width, out.height, out.note), (20, 15, None));
        let info = cf_native::webp::info(&out.bytes).unwrap();
        assert!(info.animated && (info.width, info.height) == (20, 15));
        // Played three times (once and two repeats); a delay of 0 is a tenth of a second, as browsers have it.
        assert_eq!(timing(&out.bytes), (3, vec![500, 200, 100]));
    }

    #[test]
    fn frames_are_put_together_as_a_player_does() {
        // Every other output shows the first frame, and says so.
        let png = crate::image::convert(&gif(), "gif", &ImageOptions { format: OutputFormat::Png, ..Default::default() }, 1).unwrap();
        assert!(png.note.unwrap().contains("first frame"));
        // A GIF of one frame is a still picture.
        let mut still = Vec::new();
        gif::Encoder::new(&mut still, 4, 4, &[]).unwrap().write_frame(&gif::Frame::from_rgba(4, 4, &mut [9; 64])).unwrap();
        assert!(gif_to_webp(&still, &ImageOptions::default()).unwrap().is_none());
        // Cut off in the third frame: the two before it are kept, with a note.
        let whole = gif();
        let cut = gif_to_webp(&whole[..whole.len() - 12], &ImageOptions::default()).unwrap().unwrap();
        assert!(cut.note.unwrap().contains("damaged after frame 2"));
    }
}
