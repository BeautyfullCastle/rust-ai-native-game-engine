//! Draws a [`TileMap`]: only the tiles on the screen, and with one draw call per image.

use orr_render::{Camera, RenderList};
use orr_sim::{TileLetters, TileMap};
use orr_view::{fp_to_f32, Picture};

/// A tile is drawn larger by this part of its size on every side. Two neighbors compute their common edge each on its
/// own, and a rounding error between them would let the background shine through.
const OVERLAP: f32 = 1.0 / 4096.0;

/// One tile that [`crate::View2D::tile`] chooses the look of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Tile {
    /// Its letter in the [`TileMap`], or the one it was changed to with [`TileMap::set`].
    pub letter: char,
    /// From the left, starting at 0. With [`TileMap::tile`] it finds the neighbors, for example to draw grass where no rock lies above.
    /// In a game that changes tiles, ask [`FrameView::tiles`](crate::FrameView::tiles) for the neighbors. That copies the map.
    pub column: u32,
    /// From the top, starting at 0.
    pub row: u32,
}

/// How a tile looks.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TileLook {
    picture: Option<Picture>,
    color: [f32; 4],
}

impl TileLook {
    /// An image over the whole tile, for example one cell of a sheet: `Picture::new("tileset").cell(8, 4, 5)`.
    pub const fn picture(picture: Picture) -> Self {
        Self { picture: Some(picture), color: [1.0; 4] }
    }

    /// One color: red, green, blue and opacity.
    pub const fn color(color: [f32; 4]) -> Self {
        Self { picture: None, color }
    }

    /// Multiplies the colors of the image with red, green, blue and opacity. It replaces the color of a tile without one.
    pub const fn tint(mut self, color: [f32; 4]) -> Self {
        self.color = color;
        self
    }
}

/// The tiles of `count` between the distances `from` and `to` from the first edge. NaN shows none.
fn shown(from: f32, to: f32, size: f32, count: u32) -> std::ops::Range<u32> {
    let end = ((to / size).ceil().max(0.0) as u32).min(count); // `as` stops at the limits of u32
    ((from / size).floor().max(0.0) as u32).min(end)..end
}

/// Adds the tiles that a picture of `screen` pixels shows. Tiles do not overlap, so they are added in the order that draws
/// fastest: the plain colors, then image after image.
pub(crate) fn add_tiles<L: TileLetters>(map: &TileMap<L>, camera: Camera, screen: (u32, u32), look: impl Fn(Tile) -> Option<TileLook>, list: &mut RenderList) {
    let size = fp_to_f32(map.tile_size());
    let (left, top) = map.top_left();
    let (left, top) = (fp_to_f32(left), fp_to_f32(top));
    let [from_x, from_y] = camera.screen_to_world([0.0; 2], screen);
    let [to_x, to_y] = camera.screen_to_world([screen.0 as f32, screen.1 as f32], screen);
    let columns = shown(from_x - left, to_x - left, size, map.columns());
    let half = size * (0.5 + OVERLAP);
    let mut pictures = Vec::new();
    for row in shown(top - from_y, top - to_y, size, map.rows()) {
        for column in columns.clone() {
            let Some(letter) = map.tile(column, row) else { continue };
            let Some(TileLook { picture, color }) = look(Tile { letter, column, row }) else { continue };
            let center = [left + (column as f32 + 0.5) * size, top - (row as f32 + 0.5) * size];
            match picture {
                Some(picture) => pictures.push((picture, center, color)),
                None => list.quad(center, [half; 2], 0.0, color),
            }
        }
    }
    pictures.sort_by_key(|(picture, ..)| picture.image);
    for (picture, center, color) in pictures {
        list.picture(picture, center, [half; 2], 0.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orr_sim::{fp, FP};

    const SCREEN: (u32, u32) = (1000, 500);

    /// 300 x 200 tiles, each 0.5 wide, all of them rock.
    fn large() -> TileMap {
        let line: &'static str = "#".repeat(300).leak();
        TileMap::new(vec![line; 200].leak(), fp!(0.5))
    }

    fn rock(_: Tile) -> Option<TileLook> {
        Some(TileLook::color([0.5, 0.5, 0.5, 1.0]))
    }

    /// The left, bottom, right and top edge of everything in `list`.
    fn edges(list: &RenderList) -> [f32; 4] {
        list.shapes.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |[l, b, r, t], s| {
            [l.min(s.center[0] - s.half_size[0]), b.min(s.center[1] - s.half_size[1]), r.max(s.center[0] + s.half_size[0]), t.max(s.center[1] + s.half_size[1])]
        })
    }

    #[test]
    fn only_the_tiles_on_the_screen_are_drawn_and_they_fill_it() {
        // 20 x 10 units: 40 x 20 tiles, and at most one more on each axis when the camera is between two.
        for center in [[0.0, 0.0], [13.3, -7.1], [-60.1, 40.2]] {
            let mut list = RenderList::new();
            add_tiles(&large(), Camera::new(center, 5.0), SCREEN, rock, &mut list);
            assert!((800..=41 * 21).contains(&list.shapes.len()), "{} at {center:?}", list.shapes.len());
            let [left, bottom, right, top] = edges(&list);
            assert!(left <= center[0] - 10.0 && right >= center[0] + 10.0, "{left} to {right} at {center:?}");
            assert!(bottom <= center[1] - 5.0 && top >= center[1] + 5.0, "{bottom} to {top} at {center:?}");
        }
        for center in [[500.0, 0.0], [0.0, -500.0], [f32::NAN, 0.0], [f32::INFINITY, 0.0]] {
            let mut list = RenderList::new();
            add_tiles(&large(), Camera::new(center, 5.0), SCREEN, rock, &mut list);
            assert!(list.is_empty(), "nothing shows at {center:?}");
        }
    }

    #[test]
    fn a_letter_is_drawn_where_the_rules_find_it() {
        let map = TileMap::new(&["..", ".a", ".."], FP::ONE).with_top_left(fp!(3), fp!(-1));
        let mut list = RenderList::new();
        let mut seen = None;
        let look = |tile: Tile| (tile.letter == 'a').then(|| TileLook::picture(Picture::new("ore")).tint([1.0, 0.5, 0.5, 1.0]));
        add_tiles(&map, Camera::new([4.0, -2.0], 5.0), SCREEN, look, &mut list);
        for item in &list.pictures {
            assert!(seen.replace((item.center, item.color)).is_none());
        }
        let (x, y) = map.find('a').next().unwrap();
        assert_eq!(seen, Some(([fp_to_f32(x), fp_to_f32(y)], [1.0, 0.5, 0.5, 1.0])));
    }

    #[test]
    fn mixed_tiles_are_sorted_into_few_draw_calls() {
        let map = TileMap::new(&["abcabc", "cbacba"], FP::ONE);
        let mut list = RenderList::new();
        let look = |tile: Tile| {
            Some(match tile.letter {
                'a' => TileLook::picture(Picture::new("grass")),
                'b' => TileLook::picture(Picture::new("rock")),
                _ => TileLook::color([1.0; 4]),
            })
        };
        add_tiles(&map, Camera::new([0.0, 0.0], 5.0), SCREEN, look, &mut list);
        assert_eq!(list.shapes.len(), 4);
        assert_eq!(list.pictures.iter().map(|p| (p.above, p.picture.image)).collect::<Vec<_>>(), [[(4, "grass"); 4], [(4, "rock"); 4]].concat());
    }

    #[test]
    fn no_background_shows_between_the_tiles() {
        use orr_render::{orr_rhi::{TextureFormat, Wgpu, WgpuOptions}, PictureImage, Renderer};
        let Ok(rhi) = Wgpu::headless(WgpuOptions::default()) else {
            eprintln!("no GPU adapter: the check of the tile edges is skipped");
            return;
        };
        let format = TextureFormat::Rgba8UnormSrgb;
        let mut renderer = Renderer::new(rhi.clone(), format);
        renderer.set_image("white", &PictureImage::from_rgba8(2, 2, &[255; 16], true).unwrap());
        let mut text = crate::overlay::TextPass::new(rhi, format, Default::default());
        let line: &'static str = "ab".repeat(100).leak();
        for (i, size) in [fp!(1), fp!(0.7), fp!(0.3)].into_iter().enumerate() {
            let map = TileMap::new(vec![line; 200].leak(), size);
            for step in 0..12 {
                let at = step as f32;
                let camera = Camera::new([at * 1.37 - 9.1, 7.7 - at * 1.91], 3.0 + at * 0.77 + i as f32);
                let mut list = RenderList::new();
                let look = |tile: Tile| Some(if tile.letter == 'a' { TileLook::color([1.0; 4]) } else { TileLook::picture(Picture::new("white")) });
                add_tiles(&map, camera, (320, 200), look, &mut list);
                let pixels = crate::shot::render_rgba(&mut renderer, &mut text, &crate::overlay::Overlay::default(), &list, &camera, (320, 200));
                let dark = pixels.chunks_exact(4).filter(|p| p[..3] != [255; 3]).count();
                assert_eq!(dark, 0, "{size:?} with {camera:?}");
            }
        }
    }
}
