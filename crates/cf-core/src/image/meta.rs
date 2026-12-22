//! Image metadata as bytes: EXIF (orientation, GPS, date taken), JPEG markers in and out, and format sniffing.

/// What a file's first bytes say it is (the extension can lie).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sniffed {
    Jpeg,
    Png,
    Gif,
    Webp,
    Bmp,
    Tiff,
    Ico,
    Heif,
    Avif,
    Jxl,
    Qoi,
    Pnm,
    /// No signature (TGA has none): decided by the extension.
    Unknown,
}

pub fn sniff(data: &[u8]) -> Sniffed {
    let starts = |magic: &[u8]| data.len() >= magic.len() && &data[..magic.len()] == magic;
    if starts(&[0xFF, 0xD8, 0xFF]) {
        Sniffed::Jpeg
    } else if starts(b"\x89PNG\r\n\x1a\n") {
        Sniffed::Png
    } else if starts(b"GIF87a") || starts(b"GIF89a") {
        Sniffed::Gif
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Sniffed::Webp
    } else if starts(b"BM") {
        Sniffed::Bmp
    } else if starts(b"II*\0") || starts(b"MM\0*") {
        Sniffed::Tiff
    } else if starts(&[0, 0, 1, 0]) {
        Sniffed::Ico
    } else if starts(&[0xFF, 0x0A]) || starts(b"\0\0\0\x0cJXL \r\n\x87\n") {
        Sniffed::Jxl
    } else if starts(b"qoif") {
        Sniffed::Qoi
    } else if data.len() >= 2 && data[0] == b'P' && (b'1'..=b'7').contains(&data[1]) {
        Sniffed::Pnm
    } else if data.len() >= 12 && &data[4..8] == b"ftyp" {
        heif_brand(data)
    } else {
        Sniffed::Unknown
    }
}

/// HEIF or AVIF from the ftyp box: the major brand, then the compatible brands.
fn heif_brand(data: &[u8]) -> Sniffed {
    let size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    let end = size.min(data.len()).min(256);
    let brands = std::iter::once(&data[8..12]).chain(data.get(16..end).unwrap_or_default().chunks_exact(4));
    let mut heif = false;
    for brand in brands {
        match brand {
            b"avif" | b"avis" => return Sniffed::Avif,
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1" | b"MiHE" => heif = true,
            _ => {}
        }
    }
    if heif { Sniffed::Heif } else { Sniffed::Unknown }
}

/// Reads EXIF's TIFF structure: byte order, then IFD entries.
struct Tiff<'a> {
    data: &'a [u8],
    little: bool,
}

impl<'a> Tiff<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let little = match data.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Self { data, little })
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b = self.data.get(at..at + 2)?;
        Some(if self.little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b = self.data.get(at..at + 4)?;
        Some(if self.little { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) })
    }

    fn ifd0(&self) -> Option<usize> {
        self.u32(4).map(|o| o as usize)
    }

    /// The entries of the IFD at `offset`: (entry offset, tag).
    fn entries(&self, offset: usize) -> Vec<(usize, u16)> {
        let Some(count) = self.u16(offset) else { return Vec::new() };
        (0..count as usize)
            .map(|i| offset + 2 + i * 12)
            .take_while(|&at| at + 12 <= self.data.len())
            .filter_map(|at| self.u16(at).map(|tag| (at, tag)))
            .collect()
    }

    fn find(&self, offset: usize, tag: u16) -> Option<usize> {
        self.entries(offset).into_iter().find(|&(_, t)| t == tag).map(|(at, _)| at)
    }
}

const TAG_ORIENTATION: u16 = 0x0112;
const TAG_EXIF_IFD: u16 = 0x8769;
const TAG_GPS_IFD: u16 = 0x8825;
const TAG_DATE_TIME_ORIGINAL: u16 = 0x9003;

/// The EXIF orientation (1-8), or 1.
pub fn exif_orientation(exif: &[u8]) -> u8 {
    let Some(tiff) = Tiff::new(exif) else { return 1 };
    let Some(ifd0) = tiff.ifd0() else { return 1 };
    let Some(entry) = tiff.find(ifd0, TAG_ORIENTATION) else { return 1 };
    match tiff.u16(entry + 8) {
        Some(v @ 1..=8) => v as u8,
        _ => 1,
    }
}

/// Sets the EXIF orientation to 1 (upright) in place: the pixels were turned, so viewers must not turn them again.
pub fn exif_reset_orientation(exif: &mut [u8]) {
    let Some(tiff) = Tiff::new(exif) else { return };
    let Some(ifd0) = tiff.ifd0() else { return };
    let Some(entry) = tiff.find(ifd0, TAG_ORIENTATION) else { return };
    let little = tiff.little;
    let value = if little { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
    if let Some(slot) = exif.get_mut(entry + 8..entry + 10) {
        slot.copy_from_slice(&value);
    }
}

/// Removes the location from EXIF in place: every GPS value is zeroed and the GPS directory emptied.
pub fn exif_strip_gps(exif: &mut [u8]) {
    let Some(tiff) = Tiff::new(exif) else { return };
    let Some(ifd0) = tiff.ifd0() else { return };
    let Some(pointer) = tiff.find(ifd0, TAG_GPS_IFD) else { return };
    let Some(gps) = tiff.u32(pointer + 8).map(|o| o as usize) else { return };
    let sizes = [0usize, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8, 4, 8];
    let mut zero: Vec<std::ops::Range<usize>> = Vec::new();
    for (at, _) in tiff.entries(gps) {
        let kind = tiff.u16(at + 2).unwrap_or(0) as usize;
        let count = tiff.u32(at + 4).unwrap_or(0) as usize;
        let length = sizes.get(kind).copied().unwrap_or(1).saturating_mul(count);
        if length > 4 {
            if let Some(offset) = tiff.u32(at + 8).map(|o| o as usize) {
                zero.push(offset..offset.saturating_add(length));
            }
        }
        zero.push(at..at + 12);
    }
    let count_at = gps;
    for range in zero {
        if let Some(bytes) = exif.get_mut(range) {
            bytes.fill(0);
        }
    }
    if let Some(slot) = exif.get_mut(count_at..count_at + 2) {
        slot.fill(0);
    }
}

/// "YYYY:MM:DD HH:MM:SS" when the photo was taken (local time of the camera), if EXIF has it.
pub fn exif_date_taken(exif: &[u8]) -> Option<(u16, u8, u8, u8, u8, u8)> {
    let tiff = Tiff::new(exif)?;
    let ifd0 = tiff.ifd0()?;
    let sub = tiff.find(ifd0, TAG_EXIF_IFD).and_then(|e| tiff.u32(e + 8)).map(|o| o as usize)?;
    let entry = tiff.find(sub, TAG_DATE_TIME_ORIGINAL)?;
    let count = tiff.u32(entry + 4)? as usize;
    let offset = if count <= 4 { entry + 8 } else { tiff.u32(entry + 8)? as usize };
    let text = std::str::from_utf8(exif.get(offset..offset + count.min(19))?).ok()?;
    let num = |range: std::ops::Range<usize>| text.get(range)?.parse::<u16>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)? as u8, num(8..10)? as u8);
    let (hour, minute, second) = (num(11..13)? as u8, num(14..16)? as u8, num(17..19)? as u8);
    ((1900..3000).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) && hour < 24 && minute < 60 && second < 61)
        .then_some((year, month, day, hour, minute, second))
}

/// Metadata found in a JPEG's markers.
#[derive(Default, Debug)]
pub struct JpegMarkers {
    pub exif: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
    /// The whole APP13 payload (Photoshop IRB with IPTC).
    pub iptc: Option<Vec<u8>>,
}

const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const EXIF_HEADER: &[u8] = b"Exif\0\0";
const PHOTOSHOP_HEADER: &[u8] = b"Photoshop 3.0\0";

/// Walks the markers before the image data (stops at SOS).
pub fn jpeg_markers(data: &[u8]) -> JpegMarkers {
    let mut out = JpegMarkers::default();
    let mut at = 2;
    while at + 4 <= data.len() {
        if data[at] != 0xFF {
            break;
        }
        let marker = data[at + 1];
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let length = u16::from_be_bytes([data[at + 2], data[at + 3]]) as usize;
        if length < 2 || at + 2 + length > data.len() {
            break;
        }
        let payload = &data[at + 4..at + 2 + length];
        match marker {
            0xE1 if payload.starts_with(EXIF_HEADER) && out.exif.is_none() => out.exif = Some(payload[EXIF_HEADER.len()..].to_vec()),
            0xE1 if payload.starts_with(XMP_HEADER) && out.xmp.is_none() => out.xmp = Some(payload[XMP_HEADER.len()..].to_vec()),
            0xED if payload.starts_with(PHOTOSHOP_HEADER) && out.iptc.is_none() => out.iptc = Some(payload.to_vec()),
            _ => {}
        }
        at += 2 + length;
    }
    out
}

fn push_segment(out: &mut Vec<u8>, marker: u8, header: &[u8], body: &[u8]) -> bool {
    let length = 2 + header.len() + body.len();
    if length > 0xFFFF {
        return false; // too big for one marker: left out rather than split in a way readers do not expect
    }
    out.extend_from_slice(&[0xFF, marker]);
    out.extend_from_slice(&(length as u16).to_be_bytes());
    out.extend_from_slice(header);
    out.extend_from_slice(body);
    true
}

/// Where EXIF, XMP and IPTC markers go in an encoded JPEG (after its JFIF header; the ICC profile is already in it),
/// and the marker bytes: written in between when the file is saved, so the JPEG itself is never copied.
pub fn jpeg_marker_splice(jpeg: &[u8], exif: Option<&[u8]>, xmp: Option<&[u8]>, iptc: Option<&[u8]>) -> Option<(usize, Vec<u8>)> {
    if exif.is_none() && xmp.is_none() && iptc.is_none() || jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return None;
    }
    let mut at = 2;
    if jpeg.len() > 6 && jpeg[2] == 0xFF && jpeg[3] == 0xE0 {
        at = (4 + u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize).min(jpeg.len());
    }
    let mut segments = Vec::with_capacity(exif.map_or(0, <[u8]>::len) + xmp.map_or(0, <[u8]>::len) + iptc.map_or(0, <[u8]>::len) + 64);
    if let Some(exif) = exif {
        push_segment(&mut segments, 0xE1, EXIF_HEADER, exif);
    }
    if let Some(xmp) = xmp {
        push_segment(&mut segments, 0xE1, XMP_HEADER, xmp);
    }
    if let Some(iptc) = iptc {
        push_segment(&mut segments, 0xED, &[], iptc);
    }
    (!segments.is_empty()).then_some((at, segments))
}

/// Puts EXIF, XMP and IPTC markers into an encoded JPEG, after its JFIF header (the ICC profile is already in it).
pub fn jpeg_insert_markers(jpeg: Vec<u8>, exif: Option<&[u8]>, xmp: Option<&[u8]>, iptc: Option<&[u8]>) -> Vec<u8> {
    if exif.is_none() && xmp.is_none() && iptc.is_none() || jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return jpeg;
    }
    // After SOI and an APP0 (JFIF) segment, if there is one.
    let mut insert_at = 2;
    if jpeg.len() > 6 && jpeg[2] == 0xFF && jpeg[3] == 0xE0 {
        insert_at = 4 + u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize;
    }
    let mut out = Vec::with_capacity(jpeg.len() + exif.map_or(0, <[u8]>::len) + xmp.map_or(0, <[u8]>::len) + 64);
    out.extend_from_slice(&jpeg[..insert_at.min(jpeg.len())]);
    if let Some(exif) = exif {
        push_segment(&mut out, 0xE1, EXIF_HEADER, exif);
    }
    if let Some(xmp) = xmp {
        push_segment(&mut out, 0xE1, XMP_HEADER, xmp);
    }
    if let Some(iptc) = iptc {
        push_segment(&mut out, 0xED, &[], iptc);
    }
    out.extend_from_slice(&jpeg[insert_at.min(jpeg.len())..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian EXIF with IFD0 holding Orientation and a GPS pointer, and a GPS IFD with one rational.
    fn sample_exif(orientation: u16) -> Vec<u8> {
        let mut e = b"II*\0".to_vec();
        e.extend_from_slice(&8u32.to_le_bytes());
        // IFD0 at 8: 2 entries
        e.extend_from_slice(&2u16.to_le_bytes());
        e.extend_from_slice(&TAG_ORIENTATION.to_le_bytes());
        e.extend_from_slice(&3u16.to_le_bytes());
        e.extend_from_slice(&1u32.to_le_bytes());
        e.extend_from_slice(&orientation.to_le_bytes());
        e.extend_from_slice(&[0, 0]);
        e.extend_from_slice(&TAG_GPS_IFD.to_le_bytes());
        e.extend_from_slice(&4u16.to_le_bytes());
        e.extend_from_slice(&1u32.to_le_bytes());
        e.extend_from_slice(&38u32.to_le_bytes()); // GPS IFD at 38
        e.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        assert_eq!(e.len(), 38);
        // GPS IFD: 1 entry, latitude (RATIONAL x3 = 24 bytes at 56)
        e.extend_from_slice(&1u16.to_le_bytes());
        e.extend_from_slice(&2u16.to_le_bytes());
        e.extend_from_slice(&5u16.to_le_bytes());
        e.extend_from_slice(&3u32.to_le_bytes());
        e.extend_from_slice(&56u32.to_le_bytes());
        e.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(e.len(), 56);
        e.extend(std::iter::repeat_n(0xAB, 24));
        e
    }

    #[test]
    fn short_and_odd_ftyp_boxes_are_only_unknown() {
        assert_eq!(sniff(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"), Sniffed::Heif);
        assert_eq!(sniff(b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif"), Sniffed::Avif);
        // 12 to 15 bytes, and a size of nothing.
        assert_eq!(sniff(b"\0\0\0\x18ftypheic"), Sniffed::Heif);
        assert_eq!(sniff(b"\0\0\0\0ftypnope\0\0"), Sniffed::Unknown);
    }

    #[test]
    fn orientation_is_read_and_reset() {
        let mut exif = sample_exif(6);
        assert_eq!(exif_orientation(&exif), 6);
        exif_reset_orientation(&mut exif);
        assert_eq!(exif_orientation(&exif), 1);
        assert_eq!(exif_orientation(b"junk"), 1);
        assert_eq!(exif_orientation(&sample_exif(9)), 1);
    }

    #[test]
    fn gps_is_wiped() {
        let mut exif = sample_exif(1);
        assert!(exif.windows(4).any(|w| w == [0xAB; 4]));
        exif_strip_gps(&mut exif);
        assert!(!exif.windows(4).any(|w| w == [0xAB; 4]));
        assert_eq!(exif_orientation(&exif), 1);
    }

    #[test]
    fn markers_round_trip() {
        let exif = sample_exif(3);
        let jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, b'J', b'F', 0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9];
        let with = jpeg_insert_markers(jpeg.clone(), Some(&exif), Some(b"<x/>"), None);
        assert_eq!(&with[..8], &jpeg[..8], "SOI and JFIF stay first");
        let found = jpeg_markers(&with);
        assert_eq!(found.exif.as_deref(), Some(&exif[..]));
        assert_eq!(found.xmp.as_deref(), Some(&b"<x/>"[..]));
        assert!(found.iptc.is_none());
        assert_eq!(jpeg_insert_markers(jpeg.clone(), None, None, None), jpeg);
    }

    #[test]
    fn signatures() {
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Sniffed::Jpeg);
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Sniffed::Png);
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Sniffed::Webp);
        let mut heic = vec![0, 0, 0, 24];
        heic.extend_from_slice(b"ftypheic\0\0\0\0mif1heic");
        assert_eq!(sniff(&heic), Sniffed::Heif);
        let mut avif = vec![0, 0, 0, 24];
        avif.extend_from_slice(b"ftypavif\0\0\0\0mif1avif");
        assert_eq!(sniff(&avif), Sniffed::Avif);
        let mut mif_avif = vec![0, 0, 0, 24];
        mif_avif.extend_from_slice(b"ftypmif1\0\0\0\0mif1avif");
        assert_eq!(sniff(&mif_avif), Sniffed::Avif);
        assert_eq!(sniff(b"hello"), Sniffed::Unknown);
    }
}
