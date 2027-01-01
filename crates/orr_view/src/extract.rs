use orr_bridge::FrameView;
use orr_ecs::Entity;
use orr_fp::{FPVec2, FP};

use crate::math::{Transform2, Vec2};

/// The one place `FP` becomes `f32` (design doc 4.1). Lossy by design.
pub fn fp_to_f32(v: FP) -> f32 {
    v.to_f32()
}

pub fn fp_to_vec2(v: FPVec2) -> Vec2 {
    Vec2::new(v.x.to_f32(), v.y.to_f32())
}

/// How an entity is shown between ticks (design doc 4.1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InterpMode {
    /// Interpolate the last two predicted ticks; smooth rollback corrections.
    /// For entities the local player controls.
    Prediction,
    /// Play the confirmed (verified) frames slightly late, so a wrong guess
    /// is never shown. For remote entities and spectators.
    Snapshot,
    /// Show the newest predicted tick as it is.
    None,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Circle,
    Quad,
    /// A segment along the local x axis grown by a radius. `Style::size` is
    /// the half length of the segment, `Style::half_y` the radius.
    Capsule,
    /// An image in a rectangle turned with the entity. `Style::size` is half the width and `Style::half_y` half the
    /// height (`0.0` keeps the proportions of the image). `Style::color` is multiplied in: white shows the image as it is.
    Picture(Picture),
}

/// Which image a [`Shape::Picture`] shows: all of it, or one cell of a sheet with several drawings.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Picture {
    /// The name the image was registered under.
    pub image: &'static str,
    /// Columns and rows of the sheet, each at least 1.
    pub grid: [u16; 2],
    /// The shown cell, below `columns * rows`: from left to right, then from top to bottom.
    pub cell: u32,
    /// Mirrored left to right.
    pub flip_x: bool,
    /// Mirrored top to bottom.
    pub flip_y: bool,
    /// The width of one image when it repeats; `0.0` stretches one over the whole rectangle.
    pub tile: f32,
}

impl Picture {
    /// The whole image registered under `image`.
    pub const fn new(image: &'static str) -> Self {
        Self { image, grid: [1, 1], cell: 0, flip_x: false, flip_y: false, tile: 0.0 }
    }

    /// One cell of a sheet of equal cells, counted from left to right, then from top to bottom. It starts again after the
    /// last one, so a number that grows with the tick plays the sheet in a loop: `cell(4, 1, frame.tick() / 8)`.
    pub const fn cell(mut self, columns: u16, rows: u16, index: u64) -> Self {
        self.grid = [if columns == 0 { 1 } else { columns }, if rows == 0 { 1 } else { rows }];
        self.cell = (index % (self.grid[0] as u64 * self.grid[1] as u64)) as u32;
        self
    }

    /// Mirrors the picture left to right, for a character that walks the other way.
    pub const fn flip_x(mut self, flip: bool) -> Self {
        self.flip_x = flip;
        self
    }

    /// Mirrors the picture top to bottom.
    pub const fn flip_y(mut self, flip: bool) -> Self {
        self.flip_y = flip;
        self
    }

    /// Repeats the image (or its cell) over the rectangle, for a floor or a wall: one is `width` wide, in the units of
    /// the rectangle, and keeps its proportions. The first one begins at the top left corner, and the last ones are cut
    /// off. Give the rectangle a height too: without one it has the proportions of a single image.
    pub const fn tile(mut self, width: f32) -> Self {
        self.tile = width;
        self
    }

    /// The shown part of the image as `[left, top, right, bottom]`, 0 to 1 with the top at 0. A mirrored side is swapped.
    pub fn uv(&self) -> [f32; 4] {
        let [columns, rows] = self.grid.map(|n| u32::from(n.max(1)));
        let (column, row) = (self.cell % columns, self.cell / columns % rows);
        let (columns, rows) = (columns as f32, rows as f32);
        let mut uv = [column as f32 / columns, row as f32 / rows, (column + 1) as f32 / columns, (row + 1) as f32 / rows];
        if self.flip_x {
            uv.swap(0, 2);
        }
        if self.flip_y {
            uv.swap(1, 3);
        }
        uv
    }
}

/// How an entity looks. Not interpolated: the newest value is used.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Style {
    pub shape: Shape,
    /// Radius (circle), half width (quad, picture) or half segment length (capsule), in world units.
    pub size: f32,
    /// Quad: half height (`0.0` means a square, `size` is used). Capsule: the radius.
    pub half_y: f32,
    pub color: [f32; 4],
}

/// One drawable entity as read from one sim frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Extracted {
    pub entity: Entity,
    pub transform: Transform2,
    pub mode: InterpMode,
    pub style: Style,
}

/// Game-specific code that reads drawable entities out of a sim frame.
/// Called on the view side with a read-only [`FrameView`], once per new
/// predicted frame (twice with the previous tick) and once per new verified
/// frame. Must append to `out` and must be a pure function of the frame.
pub trait Extractor {
    fn extract(&self, frame: FrameView<'_>, out: &mut Vec<Extracted>);
}

#[cfg(test)]
mod tests {
    use super::Picture;

    #[test]
    fn a_cell_is_counted_in_reading_order_and_starts_again_after_the_last() {
        let at = |index| Picture::new("sheet").cell(4, 2, index);
        assert_eq!(at(0).uv(), [0.0, 0.0, 0.25, 0.5]);
        assert_eq!(at(5).uv(), [0.25, 0.5, 0.5, 1.0]);
        assert_eq!(at(8), at(0));
        assert_eq!(at(u64::MAX), at(7));
        assert_eq!(Picture::new("one").uv(), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(Picture::new("one").cell(0, 0, 3), Picture::new("one"), "a sheet has at least one cell");
    }

    #[test]
    fn a_mirrored_picture_swaps_its_sides() {
        let cell = Picture::new("sheet").cell(4, 2, 0);
        assert_eq!(cell.flip_x(true).uv(), [0.25, 0.0, 0.0, 0.5]);
        assert_eq!(cell.flip_y(true).uv(), [0.0, 0.5, 0.25, 0.0]);
        assert_eq!(cell.flip_x(false), cell);
    }
}
