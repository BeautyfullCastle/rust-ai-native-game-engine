//! The picture of the window in the title bar and the task bar (see [`crate::App::icon`]).

use std::fs::File;
use std::io::{BufRead, BufReader, Seek};
use std::path::Path;

use winit::window::{Icon, WindowAttributes};

/// The largest side in pixels. No desktop draws a window icon larger, and X11 copies all of it.
const MAX_SIDE: u32 = 1024;
/// What a file may hold: the pixels of the largest icon, uncompressed, and some text chunks.
const MAX_BYTES: u64 = 8 << 20;

/// Straight-alpha RGBA8 pixels of a square picture.
#[derive(Debug, PartialEq, Eq)]
struct Pixels {
    side: u32,
    rgba: Vec<u8>,
}

/// Reads a PNG file. The error names the file.
pub(crate) fn read(path: &Path) -> Result<Icon, String> {
    let named = |e: String| format!("icon {}: {e}", path.display());
    let file = File::open(path).map_err(|e| named(e.to_string()))?;
    let size = file.metadata().map_err(|e| named(e.to_string()))?.len();
    if size > MAX_BYTES {
        return Err(named(format!("the file is larger than {} MiB", MAX_BYTES >> 20)));
    }
    let pixels = decode(BufReader::new(file)).map_err(named)?;
    Icon::from_rgba(pixels.rgba, pixels.side, pixels.side).map_err(|e| named(e.to_string()))
}

fn decode(png: impl BufRead + Seek) -> Result<Pixels, String> {
    let mut decoder = png::Decoder::new(png);
    // Every kind of PNG becomes 8 bits per channel without a palette.
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("not a readable PNG: {e}"))?;
    let (width, height) = reader.info().size();
    if width != height || width > MAX_SIDE {
        return Err(format!("the picture is {width}x{height}; an icon is a square of at most {MAX_SIDE}x{MAX_SIDE} pixels"));
    }
    let mut bytes = vec![0; reader.output_buffer_size().ok_or("the picture is too large")?];
    let frame = reader.next_frame(&mut bytes).map_err(|e| format!("not a readable PNG: {e}"))?;
    bytes.truncate(frame.buffer_size());
    let rgba = match frame.color_type {
        png::ColorType::Rgba => bytes,
        png::ColorType::Rgb => bytes.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => bytes.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => bytes.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("the palette was not resolved".to_string()),
    };
    Ok(Pixels { side: width, rgba })
}

/// Gives the window its icon. X11 and Windows show it; Wayland and macOS take the icon of the installed program.
pub(crate) fn dress(attributes: WindowAttributes, icon: Option<Icon>) -> WindowAttributes {
    // Windows has one icon for the title bar and another for the task bar and Alt+Tab.
    #[cfg(windows)]
    let attributes = winit::platform::windows::WindowAttributesExtWindows::with_taskbar_icon(attributes, icon.clone());
    attributes.with_window_icon(icon)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn file(side: [u32; 2], color: png::ColorType, depth: png::BitDepth, palette: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, side[0], side[1]);
        encoder.set_color(color);
        encoder.set_depth(depth);
        if !palette.is_empty() {
            encoder.set_palette(palette.to_vec());
            encoder.set_trns(vec![255, 0]);
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        out
    }

    #[test]
    fn every_kind_of_png_becomes_rgba() {
        use png::{BitDepth::*, ColorType::*};
        let one = |color, depth, palette: &[u8], data: &[u8]| {
            let pixels = decode(Cursor::new(file([1, 1], color, depth, palette, data))).unwrap();
            assert_eq!(pixels.side, 1);
            pixels.rgba
        };
        assert_eq!(one(Rgba, Eight, &[], &[1, 2, 3, 4]), [1, 2, 3, 4]);
        assert_eq!(one(Rgb, Eight, &[], &[1, 2, 3]), [1, 2, 3, 255]);
        assert_eq!(one(GrayscaleAlpha, Eight, &[], &[9, 7]), [9, 9, 9, 7]);
        assert_eq!(one(Grayscale, One, &[], &[0x80]), [255, 255, 255, 255]);
        assert_eq!(one(Rgba, Sixteen, &[], &[1, 0, 2, 0, 3, 0, 4, 0]), [1, 2, 3, 4]);
        assert_eq!(one(Indexed, Eight, &[10, 20, 30, 40, 50, 60], &[0]), [10, 20, 30, 255]);
        assert_eq!(one(Indexed, Eight, &[10, 20, 30, 40, 50, 60], &[1]), [40, 50, 60, 0]);
    }

    #[test]
    fn a_picture_that_is_no_icon_is_refused_with_the_reason() {
        let gray = |w: u32, h: u32| file([w, h], png::ColorType::Grayscale, png::BitDepth::Eight, &[], &vec![0; (w * h) as usize]);
        assert!(decode(Cursor::new(gray(MAX_SIDE, MAX_SIDE))).is_ok());
        assert!(decode(Cursor::new(gray(2, 3))).unwrap_err().contains("2x3"));
        assert!(decode(Cursor::new(gray(MAX_SIDE + 1, MAX_SIDE + 1))).unwrap_err().contains("at most 1024x1024"));
        let whole = gray(16, 16);
        assert!(decode(Cursor::new(&whole[..whole.len() - 20])).unwrap_err().contains("not a readable PNG"));
        assert!(decode(Cursor::new(b"BM not a png")).unwrap_err().contains("not a readable PNG"));
    }

    #[test]
    fn an_error_names_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("icon.png");
        assert!(read(&path).unwrap_err().contains("icon.png"));
        std::fs::write(&path, file([1, 1], png::ColorType::Rgb, png::BitDepth::Eight, &[], &[1, 2, 3])).unwrap();
        assert!(read(&path).is_ok());
        File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
        let error = read(&path).unwrap_err();
        assert!(error.contains("icon.png") && error.contains("larger than 8 MiB"), "{error}");
    }
}
