//! PNG images on the shapes of a 3D game ([`crate::View3D::picture`]).

use std::sync::LazyLock;

use orr_render::orr_rhi::Rhi;
use orr_render::{Renderer3D, SurfaceId, SurfaceShader, MAX_SURFACE_FLOATS, MAX_SURFACE_TEXTURES};
use orr_view::{Picture, Shape3};

use crate::images::Images;

/// The only surface shader of the renderers of a run.
pub(crate) const SURFACE: SurfaceId = SurfaceId(0);

static SHADER: LazyLock<SurfaceShader> = LazyLock::new(|| SurfaceShader::compile("picture3", include_str!("picture3.wgsl")).expect("tested"));

/// An image of [`crate::App::image_file`] on a 3D shape. [`crate::View3D::picture`] gives it.
///
/// ```
/// use orr_app::Picture3;
///
/// let crate_box = Picture3::new("crate"); // the whole image on each side
/// let floor = Picture3::new("tiles").tile(2.0); // again and again, each 2 units wide
/// let grass = Picture3::new("blocks").cell(8, 4, 5); // one drawing of a sheet
/// # let _ = (crate_box, floor, grass);
/// ```
///
/// A box shows it on all six sides, and a plane from above. On the sides of a box the image stands upright, and on its top
/// the upper edge of the image is at the back (-z). Around a sphere or a capsule it goes once, with its middle at the front
/// (+z). A convex hull and an entity that is drawn as a model do not show it.
///
/// Where the image is clear, the color of the shape is seen. Light, shadow, roughness and metal are those of the shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture3 {
    /// The image, its cell and the width of a tile.
    pub(crate) picture: Picture,
    tint: [f32; 3],
}

impl Picture3 {
    pub const fn new(image: &'static str) -> Self {
        Self { picture: Picture::new(image), tint: [1.0; 3] }
    }

    /// One cell of a sheet of equal cells, counted from left to right, then from top to bottom. It starts again after the
    /// last one, so a number that grows with the tick plays the sheet in a loop: `cell(4, 1, frame.tick() / 8)`.
    /// [`Picture3::tile`] repeats the cell. The neighbors on the sheet do not show; from far away this needs cells whose
    /// sides are powers of two (16, 32, 64 pixels).
    pub const fn cell(mut self, columns: u16, rows: u16, index: u64) -> Self {
        self.picture = self.picture.cell(columns, rows, index);
        self
    }

    /// Repeats the image (or its cell): one is `width` units of the world wide and keeps its proportions. It begins at the top left
    /// corner of each side. Around a sphere or a capsule `width` is rounded so that whole images fit.
    pub const fn tile(mut self, width: f32) -> Self {
        self.picture = self.picture.tile(width);
        self
    }

    /// Multiplies the image by this color (linear red, green and blue).
    pub const fn tint(mut self, color: [f32; 3]) -> Self {
        self.tint = color;
        self
    }

    /// The numbers that the shader reads, in its order. `None` for a shape that cannot show an image.
    pub(crate) fn params(&self, shape: &Shape3, (width, height): (u32, u32), smooth: bool) -> Option<[f32; MAX_SURFACE_FLOATS]> {
        let (kind, half) = match *shape {
            Shape3::Box { half } => (0.0, half),
            Shape3::Plane { half_x, half_z } => (1.0, [half_x, 1.0, half_z]),
            Shape3::Sphere { radius } => (2.0, [radius, 0.0, radius]),
            Shape3::Capsule { half_length, radius } => (2.0, [radius, half_length, radius]),
            Shape3::Hull { .. } => return None,
        };
        let (width, height) = (width as f32, height as f32);
        // A tile smaller than this is a mistake, and the numbers of the shader must stay finite.
        let tile = self.picture.tile;
        let tile = if tile.is_finite() && tile >= 1e-3 { tile.min(1e5) } else { 0.0 };
        let [columns, rows] = self.picture.grid.map(f32::from);
        let [left, top, ..] = self.picture.uv();
        let [red, green, blue] = self.tint.map(|c| if c.is_finite() { c.clamp(0.0, 1e4) } else { 1.0 });
        let tile_height = tile * (height / rows) / (width / columns);
        let sharp = f32::from(u8::from(!smooth));
        Some([kind, half[0], half[1], half[2], tile, tile_height, width, height, sharp, red, green, blue, left, top, 1.0 / columns, 1.0 / rows])
    }
}

/// What one renderer has of the images on shapes. Nothing until the first one is shown.
#[derive(Default)]
pub(crate) struct ShapeImages {
    has_shader: bool,
    uploaded: usize,
}

impl ShapeImages {
    /// Gives `renderer` the images that the draw list names and that it does not have yet.
    pub(crate) fn prepare<B: Rhi>(&mut self, renderer: &mut Renderer3D<B>, images: &Images, list: &orr_render::RenderList3D) {
        if list.surfaces.is_empty() {
            return;
        }
        if !self.has_shader {
            self.has_shader = true;
            let id = renderer.add_surface(&SHADER);
            debug_assert_eq!(id, SURFACE);
        }
        for image in images.on_shapes(self.uploaded) {
            let id = renderer.add_texture(image.surface_texture());
            debug_assert_eq!(id.0 as usize, self.uploaded);
            self.uploaded += 1;
        }
    }
}

/// The texture slots of a shape with image `id`; `None` shows the magenta of a missing image.
pub(crate) fn slots(id: Option<orr_render::TextureId>) -> [Option<orr_render::TextureId>; MAX_SURFACE_TEXTURES] {
    let mut slots = [None; MAX_SURFACE_TEXTURES];
    slots[0] = id;
    slots
}

#[cfg(test)]
mod tests {
    use orr_gfx_view::ViewAssets;
    use orr_render::orr_rhi::{TextureFormat, Wgpu, WgpuOptions};
    use orr_render::{Camera3D, Lighting, Material, OffscreenTarget, RenderList3D, IDENTITY_ROT};

    use super::*;
    use crate::images::ImageSource;
    use crate::models::ModelScene;
    use crate::Quality;

    const SIDE: u32 = 200;
    const BOX: Shape3 = Shape3::Box { half: [1.0; 3] };
    const GROUND: Shape3 = Shape3::Plane { half_x: 1.0, half_z: 1.0 };
    const BALL: Shape3 = Shape3::Sphere { radius: 1.0 };

    /// A PNG of `side` x `side` pixels.
    fn png(side: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, side, side);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let pixels: Vec<u8> = (0..side * side).flat_map(|i| pixel(i % side, i / side)).collect();
        encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
        out
    }

    /// `corners`: red and green over blue and white. `hole`: clear on the left, red on the right.
    fn images(smooth: bool) -> Images {
        let corners = png(64, |x, y| [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]][(x / 32 + y / 32 * 2) as usize]);
        let hole = png(64, |x, _| if x < 32 { [0, 255, 0, 0] } else { [255, 0, 0, 255] });
        let two = png(2, |x, _| if x == 0 { [255, 0, 0, 255] } else { [0, 0, 255, 255] });
        let sources = [("corners", corners), ("hole", hole), ("two", two)].map(|(name, bytes)| (name.to_string(), ImageSource::Bytes(bytes)));
        Images::read(sources.into(), smooth).unwrap()
    }

    /// Draws with both renderers of a 3D run.
    struct Bench {
        plain: Renderer3D<Wgpu>,
        plain_images: ShapeImages,
        composed: ModelScene,
        images: Images,
    }

    impl Bench {
        fn new(smooth: bool) -> Option<Self> {
            let Ok(rhi) = Wgpu::headless(WgpuOptions::default()) else {
                eprintln!("no GPU adapter: the check of the images on shapes is skipped");
                return None;
            };
            let (format, settings) = (TextureFormat::Rgba8UnormSrgb, Quality::High.settings());
            Some(Self {
                plain: Renderer3D::with_settings(rhi.clone(), format, settings),
                plain_images: ShapeImages::default(),
                composed: ModelScene::new(rhi, format, settings).unwrap(),
                images: images(smooth),
            })
        }

        /// The names of the colors at `points` (-1 to 1, y up) of a gray shape at the origin, seen from `eye`.
        fn colors(&mut self, shape: Shape3, picture: Picture3, eye: [f32; 3], points: &[[f32; 2]]) -> Vec<&'static str> {
            let mut list = RenderList3D::new();
            list.lighting = Lighting { intensity: 0.0, sky: [1.0; 3], ground: [1.0; 3], ambient: 0.9, shadows: false, tonemap: false, ..Lighting::default() };
            let (id, image) = self.images.for_shape(picture.picture.image).unzip();
            let (size, smooth) = image.map_or(((1, 1), true), |image| (image.size(), image.is_smooth()));
            let params = picture.params(&shape, size, smooth).unwrap();
            let gray = Material::new([0.2; 3]);
            list.with_textured_surface(SURFACE, params, slots(id), |list| match shape {
                Shape3::Box { half } => list.cuboid([0.0; 3], IDENTITY_ROT, half, &gray),
                Shape3::Plane { half_x, half_z } => list.plane([0.0; 3], half_x, half_z, &gray),
                Shape3::Sphere { radius } => list.sphere([0.0; 3], IDENTITY_ROT, radius, &gray),
                Shape3::Capsule { half_length, radius } => list.capsule([0.0; 3], IDENTITY_ROT, half_length, radius, &gray),
                Shape3::Hull { .. } => unreachable!(),
            });
            let camera = Camera3D::perspective(eye, [0.0; 3], 30.0);
            self.plain_images.prepare(&mut self.plain, &self.images, &list);
            let target = OffscreenTarget::new(&self.plain.rhi().clone(), SIDE, SIDE, self.plain.format());
            target.render_into(|_, view, size| self.plain.draw(view, size, &list, &camera));
            let assets = ViewAssets::from_assets("", []).unwrap();
            let composed = self.composed.capture((SIDE, SIDE), &list, &camera, &[], &assets, &self.images, |_, _| ());
            let [plain, composed] = [target.read_rgba8(), composed].map(|pixels| {
                let at = |[x, y]: [f32; 2]| {
                    let [x, y] = [(x + 1.0) * 0.5, (1.0 - y) * 0.5].map(|v| (v * SIDE as f32) as usize);
                    name(&pixels[(y * SIDE as usize + x) * 4..][..3])
                };
                points.iter().map(|p| at(*p)).collect::<Vec<_>>()
            });
            assert_eq!(plain, composed, "a run with models looks the same");
            plain
        }
    }

    fn name(rgb: &[u8]) -> &'static str {
        let [r, g, b] = [rgb[0], rgb[1], rgb[2]].map(|c| c > 190);
        match (r, g, b) {
            (true, false, false) => "red",
            (false, true, false) => "green",
            (false, false, true) => "blue",
            (true, true, true) => "white",
            (true, false, true) => "magenta",
            (false, false, false) => "gray",
            _ => "other",
        }
    }

    /// Top left, top right, bottom left, bottom right.
    const QUARTERS: [[f32; 2]; 4] = [[-0.3, 0.3], [0.3, 0.3], [-0.3, -0.3], [0.3, -0.3]];
    const UPRIGHT: [&str; 4] = ["red", "green", "blue", "white"];

    #[test]
    fn the_image_stands_upright_on_every_side_of_a_box_and_lies_on_the_ground() {
        let Some(mut bench) = Bench::new(true) else { return };
        for eye in [[0.0, 0.0, 7.0], [7.0, 0.0, 0.0], [0.0, 0.0, -7.0], [-7.0, 0.0, 0.0], [0.0, 7.0, 0.05]] {
            assert_eq!(bench.colors(BOX, Picture3::new("corners"), eye, &QUARTERS), UPRIGHT, "{eye:?}");
        }
        let below = bench.colors(BOX, Picture3::new("corners"), [0.0, -7.0, 0.05], &QUARTERS);
        assert_eq!(below, UPRIGHT, "from below its front edge (+z) is up");
        assert_eq!(bench.colors(GROUND, Picture3::new("corners"), [0.0, 7.0, 0.05], &QUARTERS), UPRIGHT);
    }

    #[test]
    fn the_image_goes_once_around_a_ball_without_a_seam() {
        let Some(mut bench) = Bench::new(true) else { return };
        let ball = Picture3::new("corners");
        assert_eq!(bench.colors(BALL, ball, [0.0, 0.0, 7.0], &QUARTERS), UPRIGHT);
        // From behind, the right edge of the image meets the left one.
        assert_eq!(bench.colors(BALL, ball, [0.0, 0.0, -7.0], &QUARTERS), ["green", "red", "white", "blue"]);
        // The ends of the image meet at the back: a picture of one color must have no line there.
        let back: Vec<[f32; 2]> = (-10..=10).map(|x| [x as f32 * 0.01, 0.3]).collect();
        let colors = bench.colors(BALL, ball, [0.0, 0.0, -7.0], &back);
        assert!(colors.iter().filter(|c| !["red", "green"].contains(c)).count() <= 2, "only the edge itself is mixed: {colors:?}");
        let pill = Shape3::Capsule { half_length: 0.5, radius: 0.5 };
        assert_eq!(bench.colors(pill, ball, [0.0, 0.0, 7.0], &[[-0.1, 0.3], [0.1, 0.3], [-0.1, -0.3], [0.1, -0.3]]), UPRIGHT);
    }

    #[test]
    fn a_tile_repeats_the_image_and_a_clear_or_missing_image_shows() {
        let Some(mut bench) = Bench::new(true) else { return };
        // Two images beside each other on a side of 2 units: the left one ends in the middle.
        let tiled = bench.colors(BOX, Picture3::new("corners").tile(1.0), [0.0, 0.0, 7.0], &[[-0.45, 0.45], [-0.15, 0.45], [0.15, 0.45], [0.45, 0.45], [-0.45, 0.15]]);
        assert_eq!(tiled, ["red", "green", "red", "green", "blue"]);
        let hole = [[-0.3, 0.0], [0.3, 0.0]];
        assert_eq!(bench.colors(BOX, Picture3::new("hole"), [0.0, 0.0, 7.0], &hole), ["gray", "red"]);
        assert_eq!(bench.colors(BOX, Picture3::new("hole").tint([0.0; 3]), [0.0, 0.0, 7.0], &hole), ["gray", "gray"]);
        assert_eq!(bench.colors(BOX, Picture3::new("no such image"), [0.0, 0.0, 7.0], &hole), ["magenta", "magenta"]);
        assert_eq!(bench.images.on_shapes(0).count(), 2, "only what was shown is uploaded");
        assert_eq!((bench.plain_images.uploaded, bench.images.on_shapes(1).count()), (2, 1));
    }

    #[test]
    fn a_cell_of_a_sheet_is_shown_alone_on_every_shape() {
        // 4 x 4 cells of 16 pixels: red and green over blue and white in cell 6, green in cell 9, the others magenta.
        let sheet = |x: u32, y: u32| match y / 16 * 4 + x / 16 {
            6 => [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]][(x % 16 / 8 + y % 16 / 8 * 2) as usize],
            9 => [0, 255, 0, 255],
            _ => [255, 0, 255, 255],
        };
        let sources = || vec![("sheet".to_string(), ImageSource::Bytes(png(64, sheet)))];
        let [magenta, cell, green] = [5, 6, 16 + 9].map(|index| Picture3::new("sheet").cell(4, 4, index));
        for smooth in [true, false] {
            let Some(mut bench) = Bench::new(smooth) else { return };
            bench.images = Images::read(sources(), smooth).unwrap();
            assert_eq!(bench.colors(BOX, magenta, [0.0, 0.0, 7.0], &QUARTERS), ["magenta"; 4]);
            for eye in [[0.0, 0.0, 7.0], [7.0, 0.0, 0.0], [0.0, 7.0, 0.05]] {
                assert_eq!(bench.colors(BOX, cell, eye, &QUARTERS), UPRIGHT, "{eye:?}");
            }
            assert_eq!(bench.colors(GROUND, cell, [0.0, 7.0, 0.05], &QUARTERS), UPRIGHT);
            assert_eq!(bench.colors(BALL, cell, [0.0, 0.0, 7.0], &QUARTERS), UPRIGHT);
            assert_eq!(bench.colors(BALL, cell, [0.0, 0.0, -7.0], &QUARTERS), ["green", "red", "white", "blue"]);
            // Nothing of the neighbors: at the edges, between tiles, and when a tile is smaller than a pixel.
            let field = Shape3::Plane { half_x: 40.0, half_z: 40.0 };
            for (shape, picture, eye, across) in [
                (BOX, green, [0.0, 0.0, 5.0], 0.91),
                (BOX, green.tile(0.5), [0.0, 0.0, 5.0], 0.91),
                (BOX, green.tile(0.04), [0.0, 0.0, 5.0], 0.91),
                (BOX, green.tile(0.004), [0.0, 0.0, 5.0], 0.91),
                (BALL, green, [0.0, 0.0, -5.0], 0.6),
                (BALL, green.tile(0.5), [0.0, 0.0, -5.0], 0.6),
                (field, green.tile(1.0), [0.0, 2.0, 12.0], 0.4),
            ] {
                let line = (-91..=91).map(|i| i as f32 * 0.01).filter(|at| at.abs() <= across);
                let points: Vec<[f32; 2]> = line.flat_map(|at| [[at, 0.17], [0.13, at]]).collect();
                let colors = bench.colors(shape, picture, eye, &points);
                assert!(colors.iter().all(|c| *c == "green"), "{smooth} {shape:?} {picture:?}: {colors:?}");
            }
            let tiled = bench.colors(BOX, cell.tile(1.0), [0.0, 0.0, 7.0], &[[-0.45, 0.45], [-0.15, 0.45], [0.15, 0.45], [0.45, 0.45], [-0.45, 0.15]]);
            assert_eq!(tiled, ["red", "green", "red", "green", "blue"]);
        }
    }

    #[test]
    fn pixel_art_has_sharp_squares() {
        let middle: Vec<[f32; 2]> = (-20..=20).map(|x| [x as f32 * 0.01, 0.0]).collect();
        let mixed = |smooth| Some(Bench::new(smooth)?.colors(BOX, Picture3::new("two"), [0.0, 0.0, 7.0], &middle).iter().filter(|c| !["red", "blue"].contains(c)).count());
        let (Some(smooth), Some(sharp)) = (mixed(true), mixed(false)) else { return };
        assert!(smooth >= 6 && sharp <= 2, "{smooth} {sharp}");
    }

    #[test]
    fn broken_numbers_never_reach_the_shader_and_a_hull_keeps_its_color() {
        let broken = Picture3::new("x").tile(f32::NAN).tint([f32::NAN, -1.0, f32::INFINITY]);
        let params = broken.params(&BOX, (4, 2), true).unwrap();
        assert!(params.iter().all(|n| n.is_finite()));
        assert_eq!(params[4..6], [0.0, 0.0]);
        assert_eq!(Picture3::new("x").tile(3.0).params(&BALL, (4, 2), true).unwrap()[4..6], [3.0, 1.5], "the proportions stay");
        let wide = Picture3::new("x").cell(4, 2, 6).tile(3.0).params(&BALL, (8, 8), true).unwrap();
        assert_eq!((wide[5], &wide[12..]), (6.0, &[0.5, 0.5, 0.25, 0.5][..]), "a cell keeps its own proportions");
        assert!(Picture3::new("x").params(&Shape3::Hull { hull: 0, half: [1.0; 3] }, (1, 1), true).is_none());
    }
}
