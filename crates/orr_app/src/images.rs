//! The PNG images of a game (see [`crate::App::image_file`]).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Cursor, Read, Seek};
use std::path::PathBuf;
use std::rc::Rc;

use orr_render::orr_rhi::Wgpu;
use orr_render::{PictureImage, Renderer, TextureId, MAX_PICTURE_SIZE};

/// What a file may hold: the pixels of the largest picture with 16 bits per channel, and some text chunks.
const MAX_BYTES: u64 = 40 << 20;

/// Where the bytes of an image come from.
pub(crate) enum ImageSource {
    File(PathBuf),
    Bytes(Vec<u8>),
}

/// Reads a PNG as straight-alpha RGBA8. `check` sees the width and height before the pixels are read.
pub(crate) fn decode_png(png: impl BufRead + Seek, check: impl Fn(u32, u32) -> Result<(), String>) -> Result<([u32; 2], Vec<u8>), String> {
    let mut decoder = png::Decoder::new(png);
    // Every kind of PNG becomes 8 bits per channel without a palette.
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("not a readable PNG: {e}"))?;
    let (width, height) = reader.info().size();
    check(width, height)?;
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
    Ok(([width, height], rgba))
}

/// The images of a run by their name.
pub(crate) type ImageSet = Rc<BTreeMap<String, PictureImage>>;

/// The images of a run, ready for the renderer.
#[derive(Default)]
pub(crate) struct Images {
    images: ImageSet,
    /// Names that a picture asked for and that were reported.
    missing: BTreeSet<&'static str>,
    /// Those that a 3D shape showed, in the order of their [`TextureId`]s in every renderer of the run.
    on_shapes: Vec<&'static str>,
}

impl Images {
    /// Reads every image. The error names the image and its file.
    pub(crate) fn read(sources: Vec<(String, ImageSource)>, smooth: bool) -> Result<Self, String> {
        let mut images = BTreeMap::new();
        for (name, source) in sources {
            let (bytes, origin) = match source {
                ImageSource::Bytes(bytes) => (bytes, "embedded bytes".to_string()),
                ImageSource::File(path) => {
                    let origin = path.display().to_string();
                    let file = std::fs::File::open(&path).map_err(|e| format!("image {name:?}: cannot open {origin}: {e}"))?;
                    let mut bytes = Vec::new();
                    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("image {name:?}: cannot read {origin}: {e}"))?;
                    (bytes, origin)
                }
            };
            let image = prepare(bytes, smooth).map_err(|e| format!("image {name:?} ({origin}): {e}"))?;
            images.insert(name, image);
        }
        Ok(Self { images: Rc::new(images), ..Self::default() })
    }

    /// The same images for another renderer.
    pub(crate) fn set(&self) -> ImageSet {
        self.images.clone()
    }

    pub(crate) fn upload(&self, renderer: &mut Renderer<Wgpu>) {
        for (name, image) in self.images.iter() {
            renderer.set_image(name, image);
        }
    }

    /// The image that a 3D shape shows, and its id. From now on [`Images::on_shapes`] has it.
    pub(crate) fn for_shape(&mut self, name: &'static str) -> Option<(TextureId, &PictureImage)> {
        let image = self.images.get(name)?;
        let at = self.on_shapes.iter().position(|known| *known == name).unwrap_or_else(|| {
            self.on_shapes.push(name);
            self.on_shapes.len() - 1
        });
        Some((TextureId(at as u32), image))
    }

    /// The images of the 3D shapes after the first `skip`.
    pub(crate) fn on_shapes(&self, skip: usize) -> impl Iterator<Item = &PictureImage> {
        self.on_shapes[skip..].iter().map(|name| &self.images[*name])
    }

    /// Those of `names` that are not there and that were not returned before.
    fn new_missing(&mut self, names: impl Iterator<Item = &'static str>) -> Vec<&'static str> {
        names.filter(|name| !self.images.contains_key(*name)).filter(|name| self.missing.insert(name)).collect()
    }

    /// Says once on stderr which of the shown `names` have no image.
    pub(crate) fn report_missing(&mut self, names: impl Iterator<Item = &'static str>) {
        for name in self.new_missing(names) {
            eprintln!("no image {name:?}: register it with App::image_file or App::image_bytes. Magenta is drawn in its place");
        }
    }
}

fn prepare(bytes: Vec<u8>, smooth: bool) -> Result<PictureImage, String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("the file is larger than {} MiB", MAX_BYTES >> 20));
    }
    let ([width, height], rgba) = decode_png(Cursor::new(bytes), |width, height| {
        if width > MAX_PICTURE_SIZE || height > MAX_PICTURE_SIZE {
            return Err(format!("the picture is {width}x{height}; a side has at most {MAX_PICTURE_SIZE} pixels"));
        }
        Ok(())
    })?;
    PictureImage::from_rgba8(width, height, &rgba, smooth)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&vec![200; (width * height) as usize]).unwrap();
        writer.finish().unwrap();
        out
    }

    fn read(name: &str, source: ImageSource) -> Result<Images, String> {
        Images::read(vec![(name.to_string(), source)], true)
    }

    #[test]
    fn files_and_bytes_are_read_and_a_bad_one_is_refused_with_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hero.png");
        std::fs::write(&path, file(3, 2)).unwrap();
        let images = read("hero", ImageSource::File(path.clone())).unwrap();
        assert_eq!(images.images["hero"].size(), (3, 2));
        assert!(read("coin", ImageSource::Bytes(file(1, 1))).is_ok());

        let gone = read("gone", ImageSource::File(dir.path().join("missing.png"))).err().unwrap();
        assert!(gone.contains("gone") && gone.contains("missing.png"), "{gone}");
        std::fs::write(&path, b"RIFF").unwrap();
        let bad = read("hero", ImageSource::File(path)).err().unwrap();
        assert!(bad.contains("hero.png") && bad.contains("not a readable PNG"), "{bad}");
        let large = read("map", ImageSource::Bytes(file(MAX_PICTURE_SIZE + 1, 1))).err().unwrap();
        assert!(large.contains("map") && large.contains("2049x1"), "{large}");
    }

    #[test]
    fn a_name_without_an_image_is_reported_once() {
        let mut images = read("hero", ImageSource::Bytes(file(1, 1))).unwrap();
        assert_eq!(images.new_missing(["hero", "her0", "her0"].into_iter()), ["her0"]);
        assert!(images.new_missing(["her0"].into_iter()).is_empty());
    }
}
