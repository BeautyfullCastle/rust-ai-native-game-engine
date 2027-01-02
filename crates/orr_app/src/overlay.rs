//! The per-frame overlay of the views: text and panels on the screen, lines and rectangles in the world.
//!
//! A view fills it through `ViewContext::draw()`. The app clears it before every frame of
//! view calls and draws it after the default renderer, so it is always on top of the picture.
//! The text is drawn with a real font when the run has one (the system Korean font by default,
//! or the one of `App::font`): glyphs are rasterized on demand into an atlas and drawn as
//! textured quads (see `glyphs.rs`). Without a font the text is the 5x7 bitmap font of
//! `orr_render::text` (ASCII only: digits, letters, a few signs; lowercase letters show as
//! capitals). A character the font cannot draw shows as a hollow box and is reported once on
//! stderr, so it never vanishes without a trace; see [`Overlay::missing_glyphs`].

use std::collections::BTreeSet;

use orr_render::orr_rhi::{Rhi, TextureFormat, Wgpu};
use orr_render::text::{draw_text_marked, has_glyph, pixel_camera, text_width, GLYPH_H};
use orr_render::{Material, RenderList, RenderList3D, Renderer};
use orr_view::Picture;

use crate::effects::Dot;
use crate::font::FontHandle;
use crate::glyphs::GlyphPass;
use crate::images::ImageSet;
use crate::mouse::Eye;
use crate::typeset::{wrap, Align, Anchor, Face, ScreenRect};

/// Pixel width of the lines of the overlay.
const LINE_WIDTH: f32 = 2.0;
/// How much the dots of a burst shine by themselves in 3D, so that they show in the shadow too.
const DOT_GLOW: f32 = 0.6;

/// A dot of a burst or a trail in a 3D list: a small sphere that shines.
pub(crate) fn add_dot3(dot: &Dot, list: &mut RenderList3D) {
    let material = Material { emissive: DOT_GLOW, ..Material::new([dot.color[0], dot.color[1], dot.color[2]]) };
    list.sphere(dot.pos, [0.0, 0.0, 0.0, 1.0], dot.radius, &material);
}

/// A piece of text at a screen position.
#[derive(Clone, Debug, PartialEq)]
pub struct TextItem {
    /// Top left corner in pixels from the top left corner of the window.
    pub pos: [f32; 2],
    /// Height of a capital letter in pixels.
    pub size: f32,
    pub color: [f32; 4],
    pub text: String,
}

/// A piece of text over a place in the world (see [`Overlay::label3`]).
#[derive(Clone, Debug, PartialEq)]
pub struct LabelItem {
    /// The place in the world that the text stands on. A 2D run uses `x` and `y`.
    pub at: [f32; 3],
    /// Height of a capital letter in pixels.
    pub size: f32,
    pub color: [f32; 4],
    pub text: String,
}

/// A line in the world. A 2D run draws `x` and `y` and ignores `z`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineItem {
    pub a: [f32; 3],
    pub b: [f32; 3],
    /// Width in pixels.
    pub width: f32,
    pub color: [f32; 4],
}

/// A filled rectangle in the plane `z = 0` of the world. A 3D run draws its outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectItem {
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub color: [f32; 4],
}

/// A PNG image on the screen (see [`Overlay::picture`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PictureBox {
    /// Where it is, in pixels from the top left corner of the window. Without a height it keeps the shape of the image.
    pub rect: ScreenRect,
    pub picture: Picture,
    /// Multiplied with the colors of the image.
    pub color: [f32; 4],
    /// How many panels of the frame are under it.
    above: usize,
}

/// What the views want drawn on top of this frame. See `ViewContext::draw()`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overlay {
    texts: Vec<TextItem>,
    labels: Vec<LabelItem>,
    lines: Vec<LineItem>,
    rects: Vec<RectItem>,
    panels: Vec<(ScreenRect, [f32; 4])>,
    pictures: Vec<PictureBox>,
    dots: Vec<Dot>,
    shake: [f32; 2],
    flash: [f32; 4],
    /// The characters without a glyph that were drawn so far (kept when the frame is cleared).
    missing: BTreeSet<char>,
    /// The font of the run, or `None` for the 5x7 bitmap font. Kept when the frame is cleared.
    font: Option<FontHandle>,
    /// Window size in pixels (0 before the run knows it). Kept when the frame is cleared.
    screen: [f32; 2],
}

/// The characters of `text` that have no glyph (in `font`, or in the bitmap font when there is
/// none), are not in `known` yet, and are not control characters, in order of first use.
/// They are added to `known`.
fn new_missing(text: &str, font: Option<&FontHandle>, known: &mut BTreeSet<char>) -> Vec<char> {
    let mut found = Vec::new();
    let has = |c: char| font.map_or_else(|| has_glyph(c), |font| font.has_glyph(c));
    for c in text.chars().filter(|c| !has(*c) && !c.is_control()) {
        if known.insert(c) {
            found.push(c);
        }
    }
    found
}

/// Width and height in pixels of `text` drawn with capitals `size` pixels high in the 5x7
/// bitmap font. With a font use [`Overlay::measure`].
pub fn text_size(text: &str, size: f32) -> [f32; 2] {
    let scale = size / GLYPH_H as f32;
    [text_width(text, scale), size]
}

impl Overlay {
    /// Text with the top of its capital letters at screen position `pos` (pixels, y down) and its
    /// left edge at `pos[0]`. `size` is the height of a capital letter in pixels (7 pixels is the
    /// bitmap font's own size). One line: use [`Overlay::text_box`] for wrapping.
    pub fn text(&mut self, pos: [f32; 2], size: f32, color: [f32; 4], text: &str) {
        if self.can_write(size, text) {
            self.texts.push(TextItem { pos, size, color, text: text.to_string() });
        }
    }

    /// Whether there is anything to write. Reports the characters that the font lacks.
    fn can_write(&mut self, size: f32, text: &str) -> bool {
        let writes = size > 0.0 && size.is_finite() && !text.is_empty();
        if writes {
            for c in new_missing(text, self.font.as_ref(), &mut self.missing) {
                eprintln!("overlay text: the font has no glyph for {c:?} (U+{:04X}); it is drawn as a box", u32::from(c));
            }
        }
        writes
    }

    /// One line of text over a place in the world: a name over a player, the health of an enemy. It stands on the
    /// point `at`, centered, and follows the camera. `size` is the height of a capital letter in pixels, so the text
    /// is equally large near and far; multiply it with [`Overlay::ui_scale`]. In an entity view take the place from
    /// the `pose`, which moves smoothly between two ticks:
    ///
    /// ```
    /// # use orr_app::{Overlay, Transform2};
    /// # fn on_update(draw: &mut Overlay, pose: Transform2) {
    /// draw.label([pose.pos.x, pose.pos.y + 0.6], 16.0, [1.0; 4], "P1");
    /// # }
    /// ```
    ///
    /// Labels lie over the shapes of the world and under all panels and texts, so a menu with a
    /// panel behind it covers them.
    pub fn label(&mut self, at: [f32; 2], size: f32, color: [f32; 4], text: &str) {
        self.label3([at[0], at[1], 0.0], size, color, text);
    }

    /// The same for a point in space. Nothing hides the text, not even a wall in front of the point. A point behind
    /// the camera has no label.
    pub fn label3(&mut self, at: [f32; 3], size: f32, color: [f32; 4], text: &str) {
        if at.iter().all(|n| n.is_finite()) && self.can_write(size, text) {
            self.labels.push(LabelItem { at, size, color, text: text.to_string() });
        }
    }

    /// Text in `rect`, broken into lines that fit its width (at spaces, and between two
    /// characters inside a word that is wider than the box, as Korean without spaces needs).
    /// A newline character starts a new line. Each line is placed by `align` between the left
    /// and right edge of `rect`; the first line starts at the top edge, and lines below the
    /// bottom edge are still drawn. A `rect` without width does not wrap. Returns the width of
    /// the widest line and the height of all lines, to place something below the text.
    pub fn text_box(&mut self, rect: ScreenRect, size: f32, color: [f32; 4], text: &str, align: Align) -> [f32; 2] {
        if !(size > 0.0 && size.is_finite()) || text.is_empty() {
            return [0.0, 0.0];
        }
        let font = self.font.clone();
        let face = Face::new(font.as_deref(), size);
        let lines = wrap(text, Some(rect.w), &mut |c| face.advance(c));
        let line_height = face.line_height();
        let mut widest = 0.0f32;
        for (i, line) in lines.iter().enumerate() {
            widest = widest.max(line.width);
            let top = rect.y + i as f32 * line_height;
            let x = rect.x + align.offset(rect.w, line.width);
            // `text` places the top of the capitals; the baseline is `ascent` below the top of the line.
            self.text([x, top + face.ascent() - size], size, color, &line.text);
        }
        [widest, lines.len() as f32 * line_height]
    }

    /// One line of text placed at `anchor` of the window, moved by `shift` pixels (x to the right,
    /// y down; use a negative shift to keep a margin from the right or bottom edge). Needs the
    /// window size: without it (a window-free run) the text starts at the top left corner.
    pub fn text_anchored(&mut self, anchor: Anchor, shift: [f32; 2], size: f32, color: [f32; 4], text: &str) {
        let [w, h] = self.measure(text, size);
        let placed = self.screen_rect().anchored(anchor, w, h, shift);
        self.text([placed.x.max(0.0), placed.y.max(0.0)], size, color, text);
    }

    /// Width and height in pixels of one line of `text` with capitals `size` pixels high, drawn
    /// with the font of this run. The height is `size`: the capital letters, without descenders.
    pub fn measure(&self, text: &str, size: f32) -> [f32; 2] {
        [Face::new(self.font.as_deref(), size).width(text), size]
    }

    /// The window size in pixels, `[0, 0]` while the run does not know it (a window-free run
    /// until [`Overlay::set_screen_size`]). With `--screenshot` it is the size of the picture.
    pub fn screen_size(&self) -> [f32; 2] {
        self.screen
    }

    /// The whole window as a rectangle, to place text and boxes relative to its edges.
    pub fn screen_rect(&self) -> ScreenRect {
        ScreenRect::new(0.0, 0.0, self.screen[0], self.screen[1])
    }

    /// How much larger than in a small window text and boxes should be: 1 up to a window of 900x900 or
    /// 1280x720, 1.5 at 1920x1080 and 3 at 3840x2160. [`crate::Screens`] is drawn this much larger. A game
    /// multiplies the sizes and the margins of its own text with it. Only the window size counts, not the
    /// scale factor of the display, so a `--screenshot` depends on `--size` alone. 1 without a window size.
    pub fn ui_scale(&self) -> f32 {
        const FULL: [f32; 2] = [900.0, 720.0];
        (self.screen[0] / FULL[0]).min(self.screen[1] / FULL[1]).max(1.0)
    }

    pub fn set_screen_size(&mut self, size: [f32; 2]) {
        self.screen = size;
    }

    /// The font of this run, `None` for the 5x7 bitmap font.
    pub fn font(&self) -> Option<&FontHandle> {
        self.font.as_ref()
    }

    pub fn set_font(&mut self, font: Option<FontHandle>) {
        self.font = font;
    }

    /// A line between two world points, 2 pixels wide.
    pub fn line(&mut self, a: [f32; 2], b: [f32; 2], color: [f32; 4]) {
        self.line3([a[0], a[1], 0.0], [b[0], b[1], 0.0], color);
    }

    /// The same for a point in space. A 2D run draws `x` and `y` only.
    pub fn line3(&mut self, a: [f32; 3], b: [f32; 3], color: [f32; 4]) {
        self.lines.push(LineItem { a, b, width: LINE_WIDTH, color });
    }

    /// A filled rectangle in the world, from corner `min` to corner `max`.
    /// A 3D run draws only its outline, in the plane `z = 0`.
    pub fn rect(&mut self, min: [f32; 2], max: [f32; 2], color: [f32; 4]) {
        self.rects.push(RectItem { min, max, color });
    }

    /// A filled rectangle on the screen, in pixels from the top left corner of the window, under all text.
    /// Later panels cover earlier ones. For the bars and the backgrounds of menus, in 2D and 3D runs.
    pub fn panel(&mut self, rect: ScreenRect, color: [f32; 4]) {
        if rect.w > 0.0 && rect.h > 0.0 {
            self.panels.push((rect, color));
        }
    }

    /// A PNG image on the screen, in 2D and 3D runs: a heart, the icon of an item, the title of the game. `picture`
    /// names an image of [`crate::App::image_file`] and can choose one cell of a sheet. It fills `rect`, in pixels from
    /// the top left corner of the window; a `rect` with the height `0.0` keeps the shape of the image. `color` is
    /// multiplied with the image: `[1.0; 4]` shows it as it is.
    ///
    /// ```
    /// # use orr_app::{Overlay, Picture, ScreenRect};
    /// # fn on_update(draw: &mut Overlay, lives: u32) {
    /// let side = 32.0 * draw.ui_scale();
    /// for i in 0..3 {
    ///     // The sheet has two cells: a full heart and an empty one.
    ///     let heart = Picture::new("heart").cell(2, 1, u64::from(i >= lives));
    ///     draw.picture(ScreenRect::new(side * (0.5 + 1.25 * i as f32), side * 0.5, side, side), heart, [1.0; 4]);
    /// }
    /// # }
    /// ```
    ///
    /// Panels and pictures cover each other in the order of the calls. They are over the labels and under all texts.
    /// A name without an image is a magenta rectangle and is reported once on stderr.
    pub fn picture(&mut self, rect: ScreenRect, picture: Picture, color: [f32; 4]) {
        if [rect.x, rect.y, rect.w, rect.h].iter().all(|n| n.is_finite()) && rect.w > 0.0 && rect.h >= 0.0 {
            self.pictures.push(PictureBox { rect, picture, color, above: self.panels.len() });
        }
    }

    /// The twelve edges of an axis aligned box in space (a 2D run draws its flat outline).
    pub fn aabb3(&mut self, min: [f32; 3], max: [f32; 3], color: [f32; 4]) {
        let corner = |i: usize| [if i & 1 == 0 { min[0] } else { max[0] }, if i & 2 == 0 { min[1] } else { max[1] }, if i & 4 == 0 { min[2] } else { max[2] }];
        for i in 0..8usize {
            for bit in [1usize, 2, 4] {
                if i & bit == 0 {
                    self.line3(corner(i), corner(i | bit), color);
                }
            }
        }
    }

    /// The characters drawn so far that the font has no glyph for. Each one was reported once
    /// on stderr and is drawn as a box.
    pub fn missing_glyphs(&self) -> &BTreeSet<char> {
        &self.missing
    }

    pub fn texts(&self) -> &[TextItem] {
        &self.texts
    }

    pub fn labels(&self) -> &[LabelItem] {
        &self.labels
    }

    /// The labels as texts of a picture of `size` pixels that `eye` sees.
    fn placed_labels(&self, eye: &Eye, size: (u32, u32)) -> Vec<TextItem> {
        let place = |label: &LabelItem| {
            let [x, y] = eye.screen_of(label.at, size)?;
            let [width, height] = self.measure(&label.text, label.size);
            Some(TextItem { pos: [x - width * 0.5, y - height], size: label.size, color: label.color, text: label.text.clone() })
        };
        self.labels.iter().filter_map(place).collect()
    }

    pub fn lines(&self) -> &[LineItem] {
        &self.lines
    }

    pub fn rects(&self) -> &[RectItem] {
        &self.rects
    }

    pub fn panels(&self) -> &[(ScreenRect, [f32; 4])] {
        &self.panels
    }

    pub fn pictures(&self) -> &[PictureBox] {
        &self.pictures
    }

    /// The names of the images that this frame shows on the screen.
    pub(crate) fn image_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.pictures.iter().map(|p| p.picture.image)
    }

    /// The dots of the bursts (see [`crate::Burst`]) that this frame shows, the oldest burst first.
    pub fn dots(&self) -> &[Dot] {
        &self.dots
    }

    pub(crate) fn show_dots(&mut self, dots: impl Iterator<Item = Dot>) {
        self.dots.extend(dots);
    }

    /// How far this frame shows the picture beside its place (see [`crate::Shake`]): to the right and up, in units of the
    /// world. `[0.0, 0.0]` when nothing shakes.
    pub fn shake(&self) -> [f32; 2] {
        self.shake
    }

    pub(crate) fn set_shake(&mut self, shake: [f32; 2]) {
        self.shake = shake;
    }

    /// The color that lies over the world in this frame (see [`crate::Flash`]), under the panels. The last number is its
    /// opacity: 0 when nothing flashes.
    pub fn flash(&self) -> [f32; 4] {
        self.flash
    }

    pub(crate) fn set_flash(&mut self, flash: [f32; 4]) {
        self.flash = flash;
    }

    pub fn is_empty(&self) -> bool {
        self.flash[3] == 0.0 && self.dots.is_empty() && self.texts.is_empty() && self.labels.is_empty() && self.panels.is_empty() && self.pictures.is_empty() && self.lines.is_empty() && self.rects.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.texts.clear();
        self.labels.clear();
        self.lines.clear();
        self.rects.clear();
        self.panels.clear();
        self.pictures.clear();
        self.dots.clear();
        self.shake = [0.0; 2];
        self.flash = [0.0; 4];
    }

    /// Adds the world items to the 2D draw list of the scene (after its own items).
    pub(crate) fn add_to_list(&self, list: &mut RenderList) {
        for dot in &self.dots {
            list.circle([dot.pos[0], dot.pos[1]], dot.radius, dot.color);
        }
        for rect in &self.rects {
            let half = [(rect.max[0] - rect.min[0]) * 0.5, (rect.max[1] - rect.min[1]) * 0.5];
            list.quad([rect.min[0] + half[0], rect.min[1] + half[1]], [half[0].abs(), half[1].abs()], 0.0, rect.color);
        }
        for line in &self.lines {
            list.line([line.a[0], line.a[1]], [line.b[0], line.b[1]], line.width, line.color);
        }
    }

    /// Adds the world items to the 3D draw list of the scene.
    pub(crate) fn add_to_list3(&self, list: &mut RenderList3D) {
        for dot in &self.dots {
            add_dot3(dot, list);
        }
        for rect in &self.rects {
            let corners = [[rect.min[0], rect.min[1]], [rect.max[0], rect.min[1]], [rect.max[0], rect.max[1]], [rect.min[0], rect.max[1]]];
            for i in 0..4 {
                let (a, b) = (corners[i], corners[(i + 1) % 4]);
                list.line([a[0], a[1], 0.0], [b[0], b[1], 0.0], LINE_WIDTH, rect.color);
            }
        }
        for line in &self.lines {
            list.line(line.a, line.b, line.width, line.color);
        }
    }

    /// Adds the flash, then the panels and the pictures to a draw list in the order of the calls, with the camera of [`fill_text_list`].
    /// `images` gives a picture without a height the one of its image.
    fn fill_panel_list(&self, list: &mut RenderList, size: (u32, u32), images: &ImageSet) {
        let place = |rect: &ScreenRect, height: f32| {
            let half = [rect.w * 0.5, height * 0.5];
            ([rect.x + half[0], size.1 as f32 - rect.y - half[1]], half)
        };
        if self.flash[3] > 0.0 {
            let (center, half) = place(&ScreenRect::new(0.0, 0.0, size.0 as f32, size.1 as f32), size.1 as f32);
            list.quad(center, half, 0.0, self.flash);
        }
        let mut pictures = self.pictures.iter().peekable();
        for under in 0..=self.panels.len() {
            while let Some(item) = pictures.next_if(|item| item.above == under) {
                let height = if item.rect.h > 0.0 { item.rect.h } else { item.rect.w * height_per_width(&item.picture, images) };
                let (center, half) = place(&item.rect, height);
                list.picture(item.picture, center, half, 0.0, item.color);
            }
            if let Some((rect, color)) = self.panels.get(under) {
                let (center, half) = place(rect, rect.h);
                list.quad(center, half, 0.0, *color);
            }
        }
    }
}

/// The height of the shown cell of `picture` for the width 1. An image that is not there is a square.
fn height_per_width(picture: &Picture, images: &ImageSet) -> f32 {
    images.get(picture.image).map_or(1.0, |image| {
        let (width, height) = image.size();
        let [columns, rows] = picture.grid.map(f32::from);
        (height as f32 / rows) / (width as f32 / columns)
    })
}

/// Adds `texts` as quads of the bitmap font to a draw list for a picture of `size` pixels, to be drawn with
/// `orr_render::text::pixel_camera(size)`.
fn fill_text_list(texts: &[TextItem], list: &mut RenderList, size: (u32, u32)) {
    for item in texts {
        draw_text_marked(list, size.1 as f32, item.pos[0], item.pos[1], item.size / GLYPH_H as f32, &item.text, item.color);
    }
}

/// Draws the labels, the flash, the panels, the pictures and the text of an [`Overlay`] over a picture that is already drawn.
pub(crate) struct TextPass {
    renderer: Renderer<Wgpu>,
    list: RenderList,
    glyphs: GlyphPass,
    images: ImageSet,
    /// The images that the renderer has. Each one goes there when a frame first shows it, so that the images of the
    /// world of a 2D game are not on the GPU twice.
    uploaded: BTreeSet<&'static str>,
}

impl TextPass {
    pub(crate) fn new(rhi: Wgpu, format: TextureFormat, images: ImageSet) -> Self {
        Self { glyphs: GlyphPass::new(rhi.clone(), format), renderer: Renderer::new(rhi, format), list: RenderList::new(), images, uploaded: BTreeSet::new() }
    }

    fn upload_images(&mut self, overlay: &Overlay) {
        for name in overlay.image_names() {
            if let Some(image) = self.images.get(name).filter(|_| self.uploaded.insert(name)) {
                self.renderer.set_image(name, image);
            }
        }
    }

    /// Draws the labels of the world that `eye` sees, then the flash, the panels and the pictures, then the text of
    /// `overlay` into `view` (`size` pixels) and keeps what is there.
    pub(crate) fn draw(&mut self, view: &<Wgpu as Rhi>::TextureView, size: (u32, u32), overlay: &Overlay, eye: &Eye) {
        self.list.clear();
        let labels = overlay.placed_labels(eye, size);
        if !labels.is_empty() {
            self.write(view, size, &labels, overlay.font());
        }
        self.upload_images(overlay);
        overlay.fill_panel_list(&mut self.list, size, &self.images);
        self.write(view, size, &overlay.texts, overlay.font());
    }

    /// Draws what is in the list and `texts` over it: textured glyphs with a font, else the quads of the 5x7 bitmap font.
    fn write(&mut self, view: &<Wgpu as Rhi>::TextureView, size: (u32, u32), texts: &[TextItem], font: Option<&FontHandle>) {
        if font.is_none() {
            fill_text_list(texts, &mut self.list, size);
        }
        if !self.list.is_empty() {
            let clear = self.renderer.clear.take();
            self.renderer.draw(view, size, &self.list, &pixel_camera(size));
            self.renderer.clear = clear;
            self.list.clear();
        }
        if let Some(font) = font {
            self.glyphs.draw(view, size, texts, font);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [f32; 4] = [1.0; 4];

    #[test]
    fn the_dots_lie_over_the_shapes_of_a_2d_list_and_are_spheres_that_shine_in_a_3d_list() {
        let mut overlay = Overlay::default();
        overlay.show_dots([Dot { pos: [1.0, 2.0, 3.0], radius: 0.5, color: [1.0, 0.5, 0.0, 0.25] }].into_iter());
        assert!(!overlay.is_empty());

        let mut flat = RenderList::new();
        flat.quad([0.0; 2], [9.0; 2], 0.0, WHITE);
        overlay.add_to_list(&mut flat);
        assert_eq!((flat.shapes[1].center, flat.shapes[1].half_size, flat.shapes[1].color), ([1.0, 2.0], [0.5; 2], [1.0, 0.5, 0.0, 0.25]));

        let mut space = RenderList3D::new();
        overlay.add_to_list3(&mut space);
        let mut expected = RenderList3D::new();
        expected.sphere([1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 1.0], 0.5, &Material { emissive: DOT_GLOW, ..Material::new([1.0, 0.5, 0.0]) });
        assert_eq!(space.spheres, expected.spheres);

        overlay.clear();
        assert!(overlay.is_empty());
    }

    #[test]
    fn a_label_stands_on_its_point_in_2d_and_in_3d_and_one_behind_the_camera_is_left_out() {
        // The bitmap font at 7 pixels: every character takes 6 pixels, so "ABC" takes 18.
        let mut overlay = Overlay::default();
        overlay.label([1.0, 0.5], 7.0, WHITE, "ABC");
        overlay.label([f32::NAN, 0.0], 7.0, WHITE, "ABC");
        overlay.label([0.0; 2], 0.0, WHITE, "ABC");
        overlay.label([0.0; 2], 7.0, WHITE, "");
        assert!(!overlay.is_empty());
        assert_eq!(overlay.labels().len(), 1, "no label without a place, a size or a text");
        // 100 pixels for 2 units: the point (1, 0.5) is at (150, 25) of a picture 200 pixels wide and 100 high.
        let flat = Eye::D2(orr_render::Camera::new([0.0; 2], 1.0));
        assert_eq!(overlay.placed_labels(&flat, (200, 100))[0].pos, [141.0, 18.0]);
        assert_eq!(overlay.placed_labels(&flat, (400, 200))[0].pos, [291.0, 43.0], "another picture, another place");

        overlay.clear();
        assert!(overlay.is_empty());
        overlay.label3([0.0, 0.0, -5.0], 7.0, WHITE, "ABC");
        overlay.label3([0.0, 0.0, 5.0], 7.0, WHITE, "BACK");
        let space = Eye::D3(orr_render::Camera3D::perspective([0.0; 3], [0.0, 0.0, -1.0], 60.0));
        let placed = overlay.placed_labels(&space, (200, 100));
        assert_eq!(placed.iter().map(|item| item.text.as_str()).collect::<Vec<_>>(), ["ABC"]);
        assert!((placed[0].pos[0] - 91.0).abs() < 0.01 && (placed[0].pos[1] - 43.0).abs() < 0.01, "{:?}", placed[0].pos);
    }

    #[test]
    fn a_label_is_over_the_shapes_and_under_the_panels() {
        let Ok(rhi) = Wgpu::headless(orr_render::orr_rhi::WgpuOptions::default()) else {
            eprintln!("no GPU adapter: the label check is skipped");
            return;
        };
        let format = TextureFormat::Rgba8UnormSrgb;
        for font in [None, crate::font::system_font()] {
            let mut overlay = Overlay::default();
            overlay.set_font(font);
            overlay.label([-0.5, 0.0], 14.0, [0.0, 1.0, 0.0, 1.0], "HH");
            overlay.label([0.5, 0.0], 14.0, [0.0, 1.0, 0.0, 1.0], "HH");
            overlay.panel(ScreenRect::new(50.0, 0.0, 50.0, 100.0), [1.0, 0.0, 0.0, 1.0]);
            overlay.text([60.0, 80.0], 14.0, [0.0, 0.0, 1.0, 1.0], "HH");
            let mut scene = RenderList::new();
            scene.quad([0.0; 2], [1.0; 2], 0.0, WHITE);
            let (mut renderer, mut text) = (Renderer::new(rhi.clone(), format), TextPass::new(rhi.clone(), format, ImageSet::default()));
            let camera = orr_render::Camera::new([0.0; 2], 1.0);
            let pixels = crate::shot::render_rgba(&mut renderer, &mut text, &overlay, &scene, &camera, (100, 100));
            let found = |wanted: [bool; 3]| {
                let hit = |i: &usize| (0..3).all(|c| if wanted[c] { pixels[i * 4 + c] > 200 } else { pixels[i * 4 + c] < 60 });
                (0..100 * 100).filter(hit).map(|i| (i % 100, i / 100)).collect::<Vec<_>>()
            };
            let green = found([false, true, false]);
            assert!(!green.is_empty(), "the label is over the white square");
            assert!(green.iter().all(|&(x, y)| (10..40).contains(&x) && (35..=50).contains(&y)), "it stands on (25, 50), and the panel hides the other one: {green:?}");
            assert!(!found([false, false, true]).is_empty(), "the text is over the panel");
        }
    }

    /// An image 4 pixels wide and 2 high: the left half is green, the right half blue.
    fn flag() -> ImageSet {
        let row: [[u8; 4]; 4] = [[0, 255, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [0, 0, 255, 255]];
        let image = orr_render::PictureImage::from_rgba8(4, 2, [row, row].concat().as_flattened(), false).unwrap();
        ImageSet::new([("flag".to_string(), image)].into())
    }

    #[test]
    fn pictures_and_panels_keep_the_order_of_the_calls_and_a_picture_without_a_height_the_shape_of_its_image() {
        let mut overlay = Overlay::default();
        let flag_at = |x: f32, w: f32, h: f32| ScreenRect::new(x, 10.0, w, h);
        overlay.picture(flag_at(0.0, 40.0, 0.0), Picture::new("flag"), WHITE);
        overlay.panel(ScreenRect::new(0.0, 0.0, 10.0, 10.0), WHITE);
        overlay.panel(ScreenRect::new(0.0, 0.0, 10.0, 10.0), WHITE);
        overlay.picture(flag_at(1.0, 40.0, 0.0), Picture::new("flag").cell(2, 1, 1), WHITE);
        overlay.picture(flag_at(2.0, 40.0, 30.0), Picture::new("flag"), WHITE);
        overlay.picture(flag_at(3.0, 40.0, 0.0), Picture::new("gone"), WHITE);
        overlay.picture(flag_at(4.0, 0.0, 30.0), Picture::new("flag"), WHITE);
        overlay.picture(flag_at(f32::NAN, 40.0, 30.0), Picture::new("flag"), WHITE);
        assert_eq!(overlay.pictures().len(), 4, "no picture without a place or a width");

        let mut list = RenderList::new();
        overlay.fill_panel_list(&mut list, (100, 100), &flag());
        assert_eq!(list.shapes.len(), 2);
        assert_eq!(list.pictures.iter().map(|p| p.above).collect::<Vec<_>>(), [0, 2, 2, 2]);
        assert_eq!(list.pictures.iter().map(|p| p.half_size).collect::<Vec<_>>(), [[20.0, 10.0], [20.0, 20.0], [20.0, 15.0], [20.0, 20.0]]);
        // The top edge is 10 pixels below the top of the window, which is y = 100 of the pixel camera.
        assert!(list.pictures.iter().all(|p| p.center[1] + p.half_size[1] == 90.0));

        overlay.clear();
        assert!(overlay.is_empty());
    }

    #[test]
    fn a_picture_is_on_the_screen_of_a_2d_and_a_3d_run_under_the_text() {
        let Ok(rhi) = Wgpu::headless(orr_render::orr_rhi::WgpuOptions::default()) else {
            eprintln!("no GPU adapter: the picture check is skipped");
            return;
        };
        let format = TextureFormat::Rgba8UnormSrgb;
        let mut overlay = Overlay::default();
        overlay.panel(ScreenRect::new(0.0, 0.0, 100.0, 100.0), [1.0, 0.0, 0.0, 1.0]);
        overlay.picture(ScreenRect::new(20.0, 10.0, 40.0, 0.0), Picture::new("flag"), WHITE);
        overlay.picture(ScreenRect::new(20.0, 60.0, 40.0, 20.0), Picture::new("flag").flip_x(true), WHITE);
        overlay.panel(ScreenRect::new(50.0, 60.0, 50.0, 40.0), [1.0, 0.0, 0.0, 1.0]);
        overlay.text([22.0, 12.0], 14.0, WHITE, "H");
        let mut text = TextPass::new(rhi.clone(), format, flag());
        let mut flat = Renderer::new(rhi.clone(), format);
        let flat = crate::shot::render_rgba(&mut flat, &mut text, &overlay, &RenderList::new(), &orr_render::Camera::new([0.0; 2], 1.0), (100, 100));
        let mut space = orr_render::Renderer3D::with_settings(rhi, format, crate::Quality::Low.settings());
        let camera = orr_render::Camera3D::perspective([0.0, 0.0, 5.0], [0.0; 3], 60.0);
        let space = crate::shot::render_rgba3(&mut space, &mut text, &overlay, &RenderList3D::new(), &camera, (100, 100));
        for pixels in [flat, space] {
            let at = |x: usize, y: usize| <[u8; 3]>::try_from(&pixels[(y * 100 + x) * 4..][..3]).unwrap();
            let (red, green, blue) = ([255, 0, 0], [0, 255, 0], [0, 0, 255]);
            assert_eq!([at(18, 20), at(38, 28), at(42, 28), at(62, 20), at(38, 8), at(38, 32)], [red, green, blue, red, red, red]);
            assert_eq!([at(22, 70), at(45, 70), at(55, 70)], [blue, green, red], "mirrored, and the later panel covers it");
            assert_eq!(at(23, 20), [255; 3], "the text is over the picture");
        }
        assert_eq!(text.uploaded.len(), 1);
    }

    #[test]
    fn a_flash_covers_the_whole_world_of_a_2d_and_a_3d_run_and_nothing_of_the_window() {
        let Ok(rhi) = Wgpu::headless(orr_render::orr_rhi::WgpuOptions::default()) else {
            eprintln!("no GPU adapter: the flash check is skipped");
            return;
        };
        let format = TextureFormat::Rgba8UnormSrgb;
        let size = (120, 80);
        let mut overlay = Overlay::default();
        overlay.set_flash([0.0, 0.0, 1.0, 1.0]);
        assert!(!overlay.is_empty());
        overlay.label([0.0; 2], 14.0, WHITE, "HH");
        overlay.panel(ScreenRect::new(0.0, 0.0, 30.0, 30.0), [1.0, 0.0, 0.0, 1.0]);
        overlay.text([2.0, 2.0], 14.0, WHITE, "H");
        let mut text = TextPass::new(rhi.clone(), format, ImageSet::default());
        let mut flat = Renderer::new(rhi.clone(), format);
        let mut space = orr_render::Renderer3D::with_settings(rhi, format, crate::Quality::Low.settings());
        let (eye, eye3) = (orr_render::Camera::new([0.0; 2], 1.0), orr_render::Camera3D::perspective([0.0, 0.0, 5.0], [0.0; 3], 60.0));
        let mut world = RenderList::new();
        world.quad([0.0; 2], [9.0; 2], 0.0, [0.0, 1.0, 0.0, 1.0]);
        let mut both = |overlay: &Overlay| {
            let flat = crate::shot::render_rgba(&mut flat, &mut text, overlay, &world, &eye, size);
            [flat, crate::shot::render_rgba3(&mut space, &mut text, overlay, &RenderList3D::new(), &eye3, size)]
        };
        for pixels in both(&overlay) {
            let at = |x: usize, y: usize| <[u8; 3]>::try_from(&pixels[(y * 120 + x) * 4..][..3]).unwrap();
            assert!((0..80).flat_map(|y| (0..120).map(move |x| (x, y))).filter(|(x, y)| *x >= 30 || *y >= 30).all(|(x, y)| at(x, y) == [0, 0, 255]), "the world and its label");
            assert_eq!((at(25, 25), at(3, 10)), ([255, 0, 0], [255; 3]), "the panel and the text are over it");
        }
        overlay.clear();
        assert!(overlay.is_empty());
        overlay.set_flash([0.0, 0.0, 1.0, 0.5]);
        let [flat, _] = both(&overlay);
        assert!(flat.chunks(4).all(|p| p[1] > 100 && p[2] > 100), "the world is seen through half of it");
    }

    #[test]
    fn a_character_without_a_glyph_is_recorded_once_and_the_text_is_kept() {
        let mut known = BTreeSet::new();
        assert_eq!(new_missing("SCORE 가가 ~", None, &mut known), vec!['가', '~']);
        assert!(new_missing("가 ~ A", None, &mut known).is_empty(), "reported once");
        let mut overlay = Overlay::default();
        overlay.text([0.0, 0.0], 14.0, WHITE, "OK 가");
        overlay.text([0.0, 20.0], 14.0, WHITE, "가가");
        assert_eq!(overlay.missing_glyphs().iter().collect::<Vec<_>>(), vec![&'가']);
        assert_eq!(overlay.texts().len(), 2, "the text is still drawn");
        overlay.clear();
        assert_eq!(overlay.missing_glyphs().len(), 1, "a new frame keeps what was reported");
    }

    #[test]
    fn missing_glyphs_become_boxes_in_the_text_quads() {
        let mut overlay = Overlay::default();
        overlay.text([0.0, 0.0], 7.0, WHITE, "가");
        let mut list = RenderList::new();
        fill_text_list(overlay.texts(), &mut list, (100, 100));
        assert!(!list.is_empty(), "the box is visible");
    }

    #[test]
    fn text_size_follows_the_advance_of_the_font() {
        // 5x7 font, advance 6: n letters are 6n - 1 font pixels wide.
        assert_eq!(text_size("ABC", 7.0), [17.0, 7.0]);
        assert_eq!(text_size("ABC", 14.0), [34.0, 14.0]);
        assert_eq!(text_size("", 7.0), [0.0, 7.0]);
    }

    #[test]
    fn text_becomes_quads_inside_its_box_and_blanks_make_none() {
        let mut overlay = Overlay::default();
        overlay.text([10.0, 20.0], 14.0, WHITE, "SCORE 12");
        overlay.text([0.0, 0.0], 14.0, WHITE, "   ");
        let mut list = RenderList::new();
        fill_text_list(overlay.texts(), &mut list, (200, 100));
        assert!(!list.shapes.is_empty());
        let [w, h] = text_size("SCORE 12", 14.0);
        for quad in &list.shapes {
            assert!(quad.center[0] >= 10.0 && quad.center[0] <= 10.0 + w);
            // y is flipped to world (up) in a picture 100 pixels high: the box is rows 20..20+h.
            assert!(quad.center[1] >= 100.0 - 20.0 - h && quad.center[1] <= 80.0);
        }
        // "SCORE 12" has 7 inked glyphs and a gap: more quads than letters, and the blank text adds none.
        assert!(list.shapes.len() > 7);
    }

    #[test]
    fn a_box_has_twelve_edges_and_empty_or_bad_text_is_ignored() {
        let mut overlay = Overlay::default();
        overlay.aabb3([0.0; 3], [1.0; 3], WHITE);
        assert_eq!(overlay.lines().len(), 12);
        overlay.text([0.0; 2], 0.0, WHITE, "A");
        overlay.text([0.0; 2], f32::NAN, WHITE, "A");
        overlay.text([0.0; 2], 7.0, WHITE, "");
        assert!(overlay.texts().is_empty());
    }

    #[test]
    fn the_world_items_go_to_the_2d_list_and_a_rect_is_an_outline_in_3d() {
        let mut overlay = Overlay::default();
        overlay.rect([-1.0, -2.0], [3.0, 2.0], WHITE);
        overlay.line([0.0, 0.0], [1.0, 1.0], WHITE);
        let mut list = RenderList::new();
        overlay.add_to_list(&mut list);
        assert_eq!((list.shapes.len(), list.lines.len()), (1, 1));
        assert_eq!((list.shapes[0].center, list.shapes[0].half_size), ([1.0, 0.0], [2.0, 2.0]));
        let mut list3 = RenderList3D::new();
        overlay.add_to_list3(&mut list3);
        assert_eq!(list3.lines.len(), 5);
    }

    #[test]
    fn a_panel_covers_its_pixels_of_the_picture_under_the_text() {
        let Ok(rhi) = Wgpu::headless(orr_render::orr_rhi::WgpuOptions::default()) else {
            eprintln!("no GPU adapter: the panel check is skipped");
            return;
        };
        let format = TextureFormat::Rgba8UnormSrgb;
        for font in [None, crate::font::system_font()] {
            let mut overlay = Overlay::default();
            overlay.set_font(font);
            overlay.text([24.0, 14.0], 14.0, [0.0, 1.0, 0.0, 1.0], "HH");
            overlay.panel(ScreenRect::new(20.0, 10.0, 36.0, 24.0), [1.0, 0.0, 0.0, 1.0]);
            overlay.panel(ScreenRect::new(0.0, 0.0, 0.0, 9.0), WHITE);
            assert_eq!(overlay.panels().len(), 1, "a panel without an area is not kept");
            let (mut scene, mut text) = (Renderer::new(rhi.clone(), format), TextPass::new(rhi.clone(), format, ImageSet::default()));
            let pixels = crate::shot::render_rgba(&mut scene, &mut text, &overlay, &RenderList::new(), &pixel_camera((64, 48)), (64, 48));
            let red = |x: usize, y: usize| pixels[(y * 64 + x) * 4] > 200 && pixels[(y * 64 + x) * 4 + 1] < 60;
            assert!([(20, 10), (55, 10), (20, 33), (55, 33)].iter().all(|&(x, y)| red(x, y)), "the corners are filled");
            assert!([(19, 10), (56, 10), (20, 9), (20, 34)].iter().all(|&(x, y)| !red(x, y)), "nothing outside");
            let green = |p: &[u8]| p[1] > 200 && p[0] < 60;
            assert!(pixels.chunks(4).any(green), "the text is on top");
            overlay.clear();
            assert!(overlay.is_empty());
        }
    }

    fn lines_of(overlay: &Overlay) -> Vec<&str> {
        overlay.texts().iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn a_korean_text_box_wraps_at_its_width_and_keeps_every_glyph() {
        // The bitmap metrics: capitals 14 pixels high, 12 pixels per character, 21 per line.
        let mut overlay = Overlay::default();
        let used = overlay.text_box(ScreenRect::new(10.0, 20.0, 60.0, 0.0), 14.0, WHITE, "가나다라마바사", Align::Left);

        assert_eq!(lines_of(&overlay), ["가나다라마", "바사"], "five syllables fit 60 pixels, with no space to break at");
        assert_eq!(overlay.texts().iter().map(|t| t.text.chars().count()).sum::<usize>(), 7);
        assert_eq!(overlay.texts()[0].pos, [10.0, 20.0]);
        assert_eq!(overlay.texts()[1].pos, [10.0, 41.0]);
        assert_eq!(used, [60.0, 42.0], "the widest line and the height of two lines");
    }

    #[test]
    fn a_text_box_breaks_a_korean_sentence_at_its_spaces() {
        let mut overlay = Overlay::default();
        overlay.text_box(ScreenRect::new(0.0, 0.0, 84.0, 0.0), 14.0, WHITE, "별 5개를 모으세요", Align::Left);
        assert_eq!(lines_of(&overlay), ["별 5개를", "모으세요"]);
    }

    #[test]
    fn text_box_lines_are_aligned_inside_the_box() {
        let place = |align| {
            let mut overlay = Overlay::default();
            overlay.text_box(ScreenRect::new(10.0, 0.0, 60.0, 0.0), 14.0, WHITE, "가나다라마바사", align);
            overlay.texts().iter().map(|t| t.pos[0]).collect::<Vec<_>>()
        };
        // The second line is two characters (24 pixels) in a box 60 pixels wide.
        assert_eq!(place(Align::Left), [10.0, 10.0]);
        assert_eq!(place(Align::Center), [10.0, 28.0]);
        assert_eq!(place(Align::Right), [10.0, 46.0]);
    }

    #[test]
    fn text_anchored_uses_the_window_size_and_keeps_to_the_corner_without_one() {
        let mut overlay = Overlay::default();
        overlay.text_anchored(Anchor::Center, [0.0, 0.0], 14.0, WHITE, "ABCD");
        assert_eq!(overlay.texts()[0].pos, [0.0, 0.0], "no window size: the corner");

        overlay.clear();
        overlay.set_screen_size([800.0, 600.0]);
        assert_eq!(overlay.screen_size(), [800.0, 600.0]);
        overlay.text_anchored(Anchor::Center, [0.0, 0.0], 14.0, WHITE, "ABCD");
        overlay.text_anchored(Anchor::BottomRight, [-10.0, -10.0], 14.0, WHITE, "ABCD");
        // "ABCD" is 4 * 12 = 48 pixels wide and 14 high.
        assert_eq!(overlay.texts()[0].pos, [376.0, 293.0]);
        assert_eq!(overlay.texts()[1].pos, [742.0, 576.0]);
        assert_eq!(overlay.screen_rect(), ScreenRect::new(0.0, 0.0, 800.0, 600.0));
    }

    #[test]
    fn the_scale_grows_with_the_shorter_side_and_never_shrinks() {
        let mut overlay = Overlay::default();
        assert_eq!(overlay.ui_scale(), 1.0, "no window size");
        for (size, scale) in [([640.0, 480.0], 1.0), ([900.0, 900.0], 1.0), ([1280.0, 720.0], 1.0), ([1920.0, 1080.0], 1.5), ([3840.0, 2160.0], 3.0), ([900.0, 4000.0], 1.0), ([9000.0, 720.0], 1.0)] {
            overlay.set_screen_size(size);
            assert_eq!(overlay.ui_scale(), scale, "{size:?}");
        }
    }

    #[test]
    fn the_window_size_survives_a_new_frame() {
        let mut overlay = Overlay::default();
        overlay.set_screen_size([320.0, 200.0]);
        overlay.text([0.0; 2], 14.0, WHITE, "A");
        overlay.clear();
        assert_eq!(overlay.screen_size(), [320.0, 200.0]);
    }

    #[test]
    fn with_a_font_korean_is_drawable_and_only_a_character_the_font_lacks_is_reported() {
        let Some(font) = crate::font::system_font() else {
            eprintln!("no system font with Hangul on this machine: the font checks are skipped");
            return;
        };
        let mut overlay = Overlay::default();
        overlay.set_font(Some(font));

        overlay.text([0.0; 2], 14.0, WHITE, "별 5개를 모으세요 일시정지 승리!");
        assert!(overlay.missing_glyphs().is_empty(), "{:?}", overlay.missing_glyphs());
        overlay.text([0.0; 2], 14.0, WHITE, "\u{FFFF}");
        assert_eq!(overlay.missing_glyphs().iter().collect::<Vec<_>>(), vec![&'\u{FFFF}']);

        let [syllable, letter] = ["가", "i"].map(|t| overlay.measure(t, 14.0)[0]);
        assert!(syllable > letter, "a proportional font: a Hangul syllable is wider than an i");
        let mut boxed = Overlay::default();
        boxed.set_font(overlay.font().cloned());
        let rect = ScreenRect::new(0.0, 0.0, 100.0, 0.0);
        boxed.text_box(rect, 14.0, WHITE, "별 5개를 모으세요 별 5개를 모으세요", Align::Left);
        assert!(boxed.texts().len() >= 2, "the sentence is wider than the box");
        assert!(boxed.texts().iter().all(|t| boxed.measure(&t.text, 14.0)[0] <= 100.0));
    }
}
