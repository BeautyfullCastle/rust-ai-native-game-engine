//! A small RGBA copy of a PNG file, decoded within fixed limits.

use std::fs;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

/// Largest PNG file that is decoded.
pub(crate) const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Largest PNG image that is decoded, in pixels.
pub(crate) const MAX_PIXELS: u64 = 4096 * 4096;
/// Longest side of the preview, in pixels.
pub(crate) const MAX_SIDE: usize = 256;
const CHANNELS: usize = 4;

#[derive(Debug)]
pub(crate) struct Preview {
    /// Size of the file's image.
    pub(crate) source: [u32; 2],
    /// Size of `rgba`.
    pub(crate) size: [usize; 2],
    pub(crate) rgba: Vec<u8>,
}

/// The preview of the PNG at `path`, or a plain message why there is none.
pub(crate) fn load_preview(path: &Path) -> Result<Preview, String> {
    let metadata = fs::symlink_metadata(path).map_err(unreadable)?;
    if !metadata.is_file() {
        return Err("No preview: this is not a regular file.".into());
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(format!(
            "No preview: the file is over {} MiB.",
            MAX_FILE_BYTES / 1024 / 1024
        ));
    }
    let file = fs::File::open(path).map_err(unreadable)?;
    decode(BufReader::new(file))
}

fn unreadable(error: impl std::fmt::Display) -> String {
    format!("No preview: the image cannot be read ({error}).")
}

fn decode(input: impl Read + Seek) -> Result<Preview, String> {
    let bytes = (MAX_PIXELS as usize) * CHANNELS;
    let mut decoder = png::Decoder::new_with_limits(input, png::Limits { bytes });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let header = decoder.read_header_info().map_err(unreadable)?;
    let source = [header.width, header.height];
    if u64::from(source[0]) * u64::from(source[1]) > MAX_PIXELS {
        return Err(format!(
            "No preview: {} x {} is over {MAX_PIXELS} pixels.",
            source[0], source[1]
        ));
    }
    let mut reader = decoder.read_info().map_err(unreadable)?;
    let mut pixels = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut pixels).map_err(unreadable)?;
    let channels = frame.color_type.samples();
    Ok(shrink(source, &pixels[..frame.buffer_size()], channels))
}

/// Nearest-pixel copy with the longest side at most `MAX_SIDE`.
fn shrink(source: [u32; 2], pixels: &[u8], channels: usize) -> Preview {
    let [width, height] = source.map(|side| side as usize);
    let step = width.max(height).div_ceil(MAX_SIDE).max(1);
    let size = [width.div_ceil(step), height.div_ceil(step)];
    let mut rgba = Vec::with_capacity(size[0] * size[1] * CHANNELS);
    for row in pixels.chunks_exact(width * channels).step_by(step) {
        for pixel in row.chunks_exact(channels).step_by(step) {
            rgba.extend_from_slice(&match *pixel {
                [gray] => [gray, gray, gray, u8::MAX],
                [gray, alpha] => [gray, gray, gray, alpha],
                [red, green, blue] => [red, green, blue, u8::MAX],
                [red, green, blue, alpha, ..] => [red, green, blue, alpha],
                [] => [0; CHANNELS],
            });
        }
    }
    Preview { source, size, rgba }
}
