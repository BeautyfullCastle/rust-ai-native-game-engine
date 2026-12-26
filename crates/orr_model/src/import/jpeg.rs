//! Baseline and progressive JPEG base color images of the common import.
use super::notes::{ImportNote, Item};
use crate::{invalid, Error, Image, MAX_IMAGE_EXTENT};
use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

pub(super) const SIGNATURE: [u8; 3] = [0xff, 0xd8, 0xff];
const SOS: u8 = 0xda;
const EOI: u8 = 0xd9;
/// Bytes put after each entropy coded segment of the control copy. FF would be a marker.
const PADDING: [u8; 8] = [0x55; 8];
/// Every block of every scan can end a segment; far above what a 2048 square image needs.
const MAX_SEGMENTS: usize = 1 << 20;

/// What the markers say, read before the decoder allocates anything.
struct Header {
    width: u32,
    height: u32,
    channels: usize,
    /// EXIF orientation other than "as stored".
    turned: bool,
    profile: bool,
    /// Where each entropy coded segment ends.
    ends: Vec<usize>,
}

/// Decodes one image to opaque RGBA8 of at most `remaining` bytes.
pub(super) fn decode(bytes: &[u8], remaining: usize, image: &Item, notes: &mut Vec<ImportNote>) -> Result<Image, Error> {
    let fail = |why: String| invalid(format!("image {image}: JPEG: {why}"));
    let header = scan(bytes).map_err(fail)?;
    let (width, height) = (header.width, header.height);
    if width == 0 || height == 0 || width > MAX_IMAGE_EXTENT || height > MAX_IMAGE_EXTENT {
        return Err(fail(format!("{width}x{height} is outside 1..={MAX_IMAGE_EXTENT}")));
    }
    let pixels = width as usize * height as usize;
    if pixels * 4 > remaining {
        return Err(invalid("decoded image budget exceeded"));
    }
    let mut rgba8 = vec![0; pixels * 4];
    let samples = pixels * header.channels;
    decode_samples(bytes, header.channels, &mut rgba8[..samples]).map_err(fail)?;
    // The decoder reads zeros past the end of a short segment and reports nothing.
    // Data that is all there never reaches the padding, so both results are equal.
    let mut control = vec![0; samples];
    if decode_samples(&padded(bytes, &header.ends), header.channels, &mut control).is_err() || control != rgba8[..samples] {
        return Err(fail("the image data is shorter than the image".into()));
    }
    super::expand_opaque(&mut rgba8, header.channels);
    if header.turned {
        notes.push(ImportNote::ImageOrientationIgnored { image: image.clone() });
    }
    if header.profile {
        notes.push(ImportNote::ColorProfileIgnored { image: image.clone() });
    }
    Ok(Image { width, height, rgba8 })
}

fn decode_samples(bytes: &[u8], channels: usize, out: &mut [u8]) -> Result<(), String> {
    let color = if channels == 1 { ColorSpace::Luma } else { ColorSpace::RGB };
    let options = DecoderOptions::default()
        .set_strict_mode(true)
        .set_max_width(MAX_IMAGE_EXTENT as usize)
        .set_max_height(MAX_IMAGE_EXTENT as usize)
        .jpeg_set_out_colorspace(color);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_into(out).map_err(|e| format!("{e:?}"))
}

fn padded(bytes: &[u8], ends: &[usize]) -> Vec<u8> {
    let mut copy = Vec::with_capacity(bytes.len() + ends.len() * PADDING.len());
    let mut from = 0;
    for &end in ends {
        copy.extend_from_slice(&bytes[from..end]);
        copy.extend_from_slice(&PADDING);
        from = end;
    }
    copy.extend_from_slice(&bytes[from..]);
    copy
}

/// Walks every marker up to the end of image. The decoder accepts some cut
/// files and fills the rest with a flat color, so the end must be present.
fn scan(bytes: &[u8]) -> Result<Header, String> {
    let cut = || "the file is truncated".to_owned();
    if !bytes.starts_with(&SIGNATURE) {
        return Err("not a JPEG file, the mimeType does not match".into());
    }
    let mut at = 2;
    let (mut frame, mut turned, mut profile, mut ends) = (None, false, false, Vec::new());
    let (mut progressive, mut first_scan) = (false, true);
    loop {
        match bytes.get(at) {
            Some(0xff) => {}
            Some(_) => return Err(format!("no marker at byte {at}")),
            None => return Err(cut()),
        }
        while bytes.get(at) == Some(&0xff) {
            at += 1;
        }
        let marker = *bytes.get(at).ok_or_else(cut)?;
        at += 1;
        if marker == EOI {
            break;
        }
        if matches!(marker, 0x00..=0x01 | 0xd0..=0xd8) {
            return Err(format!("unexpected marker {marker:#04x}"));
        }
        let length = bytes.get(at..at + 2).ok_or_else(cut)?;
        let length = usize::from(u16::from_be_bytes([length[0], length[1]]));
        let body = bytes.get(at + 2..at + length).ok_or_else(cut)?;
        at += length;
        match marker {
            0xc0..=0xc2 if frame.is_none() => {
                progressive = marker == 0xc2;
                frame = Some(frame_header(body)?);
            }
            0xc4 | 0xcc => {}
            0xc0..=0xcf => return Err("only one baseline or progressive Huffman frame is supported".into()),
            0xe1 => turned |= body.strip_prefix(b"Exif\0\0").is_some_and(is_turned),
            0xe2 => profile |= body.starts_with(b"ICC_PROFILE\0"),
            // Adobe transform 0 means the three channels are stored without a YCbCr transform.
            0xee if body.starts_with(b"Adobe") && body.get(11) != Some(&1) => {
                return Err("CMYK, YCCK and RGB-stored (Adobe marker) files are not supported".into());
            }
            SOS => {
                at = scan_data_end(bytes, at, &mut ends)?;
                // The decoder has to meet the marker that ends the first progressive
                // scan while it still reads that scan, so that one is not padded.
                if progressive && first_scan {
                    ends.pop();
                }
                first_scan = false;
            }
            _ => {}
        }
    }
    match frame {
        Some((width, height, channels)) if !first_scan => Ok(Header { width, height, channels, turned, profile, ends }),
        _ => Err("no image data".into()),
    }
}

/// Width, height and channel count of a start-of-frame segment.
fn frame_header(body: &[u8]) -> Result<(u32, u32, usize), String> {
    let &[precision, h0, h1, w0, w1, channels, ..] = body else {
        return Err("short frame header".into());
    };
    if precision != 8 {
        return Err(format!("{precision}-bit samples are not supported"));
    }
    if !matches!(channels, 1 | 3) {
        return Err(format!("{channels} channels (CMYK or YCCK) are not supported, use RGB or grayscale"));
    }
    let size = |high, low| u32::from(u16::from_be_bytes([high, low]));
    Ok((size(w0, w1), size(h0, h1), usize::from(channels)))
}

/// The position of the marker that ends the scan data at `from`. Records the
/// end of every segment, restart intervals included.
fn scan_data_end(bytes: &[u8], mut from: usize, ends: &mut Vec<usize>) -> Result<usize, String> {
    loop {
        let data = bytes.get(from..).unwrap_or_default();
        // FF00 is a stuffed byte and FFFF is fill.
        let found = data.windows(2).position(|pair| pair[0] == 0xff && !matches!(pair[1], 0x00 | 0xff));
        let end = from + found.ok_or("the file is truncated")?;
        if ends.len() >= MAX_SEGMENTS {
            return Err("too many scans or restart markers".into());
        }
        ends.push(end);
        if !matches!(bytes[end + 1], 0xd0..=0xd7) {
            return Ok(end);
        }
        from = end + 2;
    }
}

/// Whether the TIFF block of an EXIF segment asks for a rotation or a mirror.
fn is_turned(tiff: &[u8]) -> bool {
    orientation(tiff).is_some_and(|value| (2..=8).contains(&value))
}

fn orientation(tiff: &[u8]) -> Option<u16> {
    let big = tiff.starts_with(b"MM");
    let short = |at: usize| {
        let b = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if big { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
    };
    let long = |at: usize| {
        let b = tiff.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
    };
    let directory = usize::try_from(long(4)?).ok()?;
    let entries = usize::from(short(directory)?);
    (0..entries)
        .map(|i| directory.saturating_add(2 + i * 12))
        .find(|&entry| short(entry) == Some(0x0112))
        .and_then(|entry| short(entry + 8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_is_the_final_rgba_size() {
        let bytes = include_bytes!("../../tests/fixtures/jpeg/gray.jpg");
        let item = Item { index: 0, name: None };
        let exact = 24 * 16 * 4;
        assert_eq!(decode(bytes, exact, &item, &mut Vec::new()).unwrap().rgba8.len(), exact);
        assert!(decode(bytes, exact - 1, &item, &mut Vec::new()).unwrap_err().to_string().contains("budget"));
    }
}
