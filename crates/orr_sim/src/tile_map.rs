//! Levels drawn with letters: one tile of the level per letter.

use orr_fp::FP;

use crate::tile_change::{DrawnTiles, TileLetters};

/// A level made of square tiles, drawn in the source with one letter per tile. The rules ask it where the walls are and
/// the view draws it, so that both always agree. It is part of the program and not of the game state. A tile that breaks or
/// opens while the game runs is changed in the frame with [`TileMap::set`], and [`TileMap::now`] is the map with these
/// changes.
///
/// The letters mean what the game says they mean. Every one is a single ASCII character, and all lines are equally long.
/// A `const` map is checked while the game compiles. [`TileMap::way_to`] leads enemies around the walls.
///
/// ```
/// use orr_sim::{fp, TileMap, FP};
///
/// const CAVE: TileMap = TileMap::new(&[
///     "#######",
///     "#..#..#",
///     "#@....#",
///     "#######",
/// ], FP::ONE);
///
/// fn solid(tile: char) -> bool {
///     tile == '#'
/// }
///
/// // The middle of the map is at (0, 0), and y points up.
/// let (x, y) = CAVE.find('@').next().unwrap();
/// assert_eq!((x, y), (fp!(-2), fp!(-0.5)));
///
/// // A box with half the size 0.4 wants to go 5 to the left, and stops at the wall.
/// let step = CAVE.slide((x, y), (fp!(0.4), fp!(0.4)), (fp!(-5), FP::ZERO), solid);
/// assert!(step.hit_x && !step.hit_y);
/// assert_eq!(step.x - fp!(0.4), fp!(-2.5));
/// ```
#[derive(Clone, Copy, Debug)]
pub struct TileMap<L = DrawnTiles> {
    pub(crate) letters: L,
    columns: u32,
    rows: u32,
    size: FP,
    left: FP,
    top: FP,
}

/// Where [`TileMap::slide`] brought a box.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Slide {
    pub x: FP,
    pub y: FP,
    /// A solid tile stopped it on the way left or right.
    pub hit_x: bool,
    /// A solid tile stopped it on the way up or down. After a step down it stands on a tile.
    pub hit_y: bool,
}

impl TileMap {
    /// Most columns, and most rows, of a map.
    pub const MAX_SIDE: usize = 1024;

    /// The map of `lines` from top to bottom, with tiles `size` wide and high. Its middle is at (0, 0).
    ///
    /// # Panics
    /// When the lines are not equally long, a letter is not ASCII, a side has no or more than [`TileMap::MAX_SIDE`]
    /// tiles, or `size` is not between 1/256 and 1024. For a `const` map these are compile errors.
    pub const fn new(lines: &'static [&'static str], size: FP) -> Self {
        assert!(!lines.is_empty() && lines.len() <= Self::MAX_SIDE, "a tile map has 1 to 1024 lines");
        let columns = lines[0].len();
        assert!(columns > 0 && columns <= Self::MAX_SIDE, "a line of a tile map has 1 to 1024 tiles");
        let mut row = 0;
        while row < lines.len() {
            assert!(lines[row].is_ascii(), "the letters of a tile map are ASCII characters");
            assert!(lines[row].len() == columns, "the lines of a tile map are equally long");
            row += 1;
        }
        assert!(size.raw() >= FP::ONE.raw() / 256 && size.raw() <= FP::ONE.raw() * 1024, "a tile is 1/256 to 1024 wide");
        let (left, top) = (FP::from_raw(-(size.raw() * columns as i64 / 2)), FP::from_raw(size.raw() * lines.len() as i64 / 2));
        Self { letters: DrawnTiles(lines), columns: columns as u32, rows: lines.len() as u32, size, left, top }
    }

    /// The same map with its top left corner at (`left`, `top`).
    pub const fn with_top_left(mut self, left: FP, top: FP) -> Self {
        self.left = left;
        self.top = top;
        self
    }
}

impl<L> TileMap<L> {
    /// The same map with other letters, as many as before.
    pub(crate) fn with_letters<M>(&self, letters: M) -> TileMap<M> {
        TileMap { letters, columns: self.columns, rows: self.rows, size: self.size, left: self.left, top: self.top }
    }

    /// How many tiles lie beside each other.
    pub const fn columns(&self) -> u32 {
        self.columns
    }

    /// How many tiles lie above each other.
    pub const fn rows(&self) -> u32 {
        self.rows
    }

    /// The width and height of one tile.
    pub const fn tile_size(&self) -> FP {
        self.size
    }

    /// The top left corner.
    pub const fn top_left(&self) -> (FP, FP) {
        (self.left, self.top)
    }

    /// The bottom right corner.
    pub const fn bottom_right(&self) -> (FP, FP) {
        (self.left.saturating_add(self.size.mul_int(self.columns() as i32)), self.top.saturating_sub(self.size.mul_int(self.rows() as i32)))
    }

    /// The middle of the tile in `column` and `row`.
    pub fn center(&self, column: u32, row: u32) -> (FP, FP) {
        let middle = |index: u32| FP::from_raw(self.size.raw().saturating_mul(i64::from(index)).saturating_add(self.size.raw() / 2));
        (self.left.saturating_add(middle(column)), self.top.saturating_sub(middle(row)))
    }

    /// The column and row of the tile at a place in the world. `None` outside the map. A place on the edge belongs to the
    /// tile to the right, or below.
    pub fn index_at(&self, x: FP, y: FP) -> Option<(u32, u32)> {
        let index = |from_corner: FP, count: u32| u32::try_from(from_corner.raw().div_euclid(self.size.raw())).ok().filter(|index| *index < count);
        Some((index(x.saturating_sub(self.left), self.columns)?, index(self.top.saturating_sub(y), self.rows)?))
    }
}

impl<L: TileLetters> TileMap<L> {
    /// The letter in `column` (from the left) and `row` (from the top), both from 0. `None` outside the map.
    pub fn tile(&self, column: u32, row: u32) -> Option<char> {
        self.letters.letter(column, row).map(char::from)
    }

    /// The letter at a place in the world. `None` outside the map. A place on the edge belongs to the tile to the right, or below.
    pub fn tile_at(&self, x: FP, y: FP) -> Option<char> {
        let (column, row) = self.index_at(x, y)?;
        self.tile(column, row)
    }

    /// The middles of all tiles with this letter, line by line: where `Game::setup` spawns the coins, for example.
    pub fn find(&self, letter: char) -> impl Iterator<Item = (FP, FP)> + '_ {
        let tiles = (0..self.rows()).flat_map(move |row| (0..self.columns()).map(move |column| (column, row)));
        tiles.filter(move |&(column, row)| self.tile(column, row) == Some(letter)).map(|(column, row)| self.center(column, row))
    }

    /// Whether the box with the middle `at` and half the size `half` overlaps a solid tile. To touch one is not to overlap it.
    /// Outside the map nothing is solid.
    pub fn overlaps(&self, at: (FP, FP), half: (FP, FP), solid: impl Fn(char) -> bool) -> bool {
        let (x, down, half_x, half_y) = self.in_map(at, half);
        let columns = self.under(x, half_x, self.columns());
        self.under(down, half_y, self.rows()).any(|row| self.any_solid(columns.clone(), row..row + 1, &solid))
    }

    /// Moves the box with the middle `at` and half the size `half` by `by`, first to the side and then up or down.
    /// It stops where it touches a solid tile, and slides along it. However long the step is, it never jumps over a tile.
    /// A box that already overlaps a solid tile can leave it. Outside the map nothing is solid, so close the map with walls.
    pub fn slide(&self, at: (FP, FP), half: (FP, FP), by: (FP, FP), solid: impl Fn(char) -> bool) -> Slide {
        let (x, down, half_x, half_y) = self.in_map(at, half);
        let rows = self.under(down, half_y, self.rows());
        let stop_x = self.stop(x, half_x, by.0.raw(), self.columns(), |column| self.any_solid(column..column + 1, rows.clone(), &solid));
        // A box that nothing stops keeps its exact place, also very far away.
        let new_x = stop_x.map_or(at.0.saturating_add(by.0), |x| self.left.saturating_add(FP::from_raw(x)));
        let columns = self.under(new_x.saturating_sub(self.left).raw(), half_x, self.columns());
        let stop_y = self.stop(down, half_y, by.1.raw().saturating_neg(), self.rows(), |row| self.any_solid(columns.clone(), row..row + 1, &solid));
        let new_y = stop_y.map_or(at.1.saturating_add(by.1), |down| self.top.saturating_sub(FP::from_raw(down)));
        Slide { x: new_x, y: new_y, hit_x: stop_x.is_some(), hit_y: stop_y.is_some() }
    }

    /// The box in raw numbers from the top left corner, to the right and down.
    pub(crate) fn in_map(&self, at: (FP, FP), half: (FP, FP)) -> (i64, i64, i64, i64) {
        (at.0.saturating_sub(self.left).raw(), self.top.saturating_sub(at.1).raw(), half.0.raw().max(0), half.1.raw().max(0))
    }

    /// The columns (or rows) of `count` that a box of half the size `half` lies over.
    pub(crate) fn under(&self, at: i64, half: i64, count: u32) -> std::ops::Range<u32> {
        let first = self.index_below(at.saturating_sub(half)).clamp(0, i64::from(count));
        let end = self.index_above(at.saturating_add(half)).clamp(first, i64::from(count));
        first as u32..end as u32
    }

    /// Where the box comes to rest on one axis, when a column (or row) in its way is `blocked`.
    fn stop(&self, at: i64, half: i64, by: i64, count: u32, blocked: impl Fn(u32) -> bool) -> Option<i64> {
        let count = i64::from(count);
        if by > 0 {
            let edge = at.saturating_add(half);
            let way = self.index_above(edge).max(0)..self.index_above(edge.saturating_add(by)).min(count);
            way.into_iter().find(|index| blocked(*index as u32)).map(|index| index * self.size.raw() - half)
        } else {
            let edge = at.saturating_sub(half);
            let way = self.index_below(edge.saturating_add(by)).max(0)..self.index_below(edge).min(count);
            way.rev().find(|index| blocked(*index as u32)).map(|index| ((index + 1) * self.size.raw()).saturating_add(half))
        }
    }

    /// The tile that holds a place, or begins there.
    fn index_below(&self, place: i64) -> i64 {
        place.div_euclid(self.size.raw())
    }

    /// The first tile that begins at a place or after it.
    fn index_above(&self, place: i64) -> i64 {
        let size = self.size.raw();
        place.div_euclid(size) + i64::from(place.rem_euclid(size) != 0)
    }

    fn any_solid(&self, columns: std::ops::Range<u32>, mut rows: std::ops::Range<u32>, solid: &impl Fn(char) -> bool) -> bool {
        rows.any(|row| columns.clone().any(|column| self.tile(column, row).is_some_and(solid)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orr_fp::{fp, FrameRng};

    const ROOM: TileMap = TileMap::new(&["#####", "#...#", "#.#.#", "#a..#", "#####"], FP::ONE);
    const HALF: (FP, FP) = (fp!(0.4), fp!(0.4));

    fn solid(tile: char) -> bool {
        tile == '#'
    }

    #[test]
    fn places_and_tiles_agree() {
        assert_eq!((ROOM.columns(), ROOM.rows()), (5, 5));
        assert_eq!((ROOM.top_left(), ROOM.bottom_right()), ((fp!(-2.5), fp!(2.5)), (fp!(2.5), fp!(-2.5))));
        assert_eq!(ROOM.find('a').collect::<Vec<_>>(), [(fp!(-1), fp!(-1))]);
        assert_eq!(ROOM.tile_at(fp!(-1), fp!(-1)), Some('a'));
        assert_eq!(ROOM.tile_at(fp!(-1.5), fp!(-0.5)), Some('a'), "the top left corner of a tile is its own");
        assert_eq!([ROOM.tile_at(fp!(2.5), FP::ZERO), ROOM.tile_at(fp!(-2.6), FP::ZERO), ROOM.tile_at(FP::ZERO, fp!(2.6)), ROOM.tile_at(FP::ZERO, fp!(-2.5))], [None; 4]);
        let moved = ROOM.with_top_left(fp!(10), fp!(0));
        assert_eq!(moved.find('a').collect::<Vec<_>>(), [(fp!(11.5), fp!(-3.5))]);
        assert_eq!(moved.tile_at(fp!(11.5), fp!(-3.5)), Some('a'));
    }

    #[test]
    fn a_box_stops_at_the_wall_on_every_side_and_slides_along_it() {
        let from = (fp!(-1), fp!(1)); // the free corner at the top left
        for (by, to, hit) in [
            ((fp!(-9), fp!(0)), (fp!(-1.1), fp!(1)), (true, false)),
            ((fp!(9), fp!(0)), (fp!(1.1), fp!(1)), (true, false)),
            ((fp!(0), fp!(9)), (fp!(-1), fp!(1.1)), (false, true)),
            ((fp!(0), fp!(-9)), (fp!(-1), fp!(-1.1)), (false, true)),
            ((fp!(-9), fp!(-1)), (fp!(-1.1), fp!(0)), (true, false)), // along the left wall
            ((fp!(0.5), fp!(-9)), (fp!(-0.5), fp!(0.9)), (false, true)), // onto the block in the middle
        ] {
            let step = ROOM.slide(from, HALF, by, solid);
            assert_eq!((step.hit_x, step.hit_y), hit, "{by:?}: {step:?}");
            // 0.4 has no exact FP, so the wall decides to the last bit.
            assert!((step.x - to.0).abs().raw() <= 1 && (step.y - to.1).abs().raw() <= 1, "{by:?}: {step:?}");
            assert!(!ROOM.overlaps((step.x, step.y), HALF, solid));
        }
    }

    #[test]
    fn a_box_at_rest_on_the_floor_stays_there_and_walks() {
        let mut at = ROOM.slide((fp!(-1), fp!(-1)), HALF, (FP::ZERO, fp!(-1)), solid);
        let floor = at.y;
        for _ in 0..100 {
            at = ROOM.slide((at.x, at.y), HALF, (fp!(0.01), fp!(-0.3)), solid);
            assert_eq!((at.y, at.hit_y, at.hit_x), (floor, true, false));
        }
        assert!(!ROOM.slide((at.x, at.y), HALF, (FP::ZERO, fp!(0.1)), solid).hit_y, "it can jump");
    }

    #[test]
    fn a_box_as_wide_as_the_gap_fits_and_one_in_a_wall_can_leave() {
        const SHAFT: TileMap = TileMap::new(&["#.#", "#.#", "###"], fp!(0.5));
        let half = (fp!(0.25), fp!(0.25));
        let step = SHAFT.slide((FP::ZERO, fp!(3)), half, (FP::ZERO, fp!(-9)), solid);
        assert_eq!(step, Slide { x: FP::ZERO, y: FP::ZERO, hit_x: false, hit_y: true });
        let stuck = (fp!(-0.5), FP::ZERO);
        assert!(SHAFT.overlaps(stuck, half, solid));
        assert_eq!(SHAFT.slide(stuck, half, (fp!(0.5), FP::ZERO), solid), Slide { x: FP::ZERO, y: FP::ZERO, hit_x: false, hit_y: false });
    }

    #[test]
    fn no_step_ends_in_a_wall_or_behind_one() {
        let mut rng = FrameRng::new(7);
        let mut at = (fp!(-1), fp!(1));
        for _ in 0..20_000 {
            let by = (rng.range_fp(fp!(-4), fp!(4)), rng.range_fp(fp!(-4), fp!(4)));
            let step = ROOM.slide(at, HALF, by, solid);
            assert!(!ROOM.overlaps((step.x, step.y), HALF, solid), "{at:?} by {by:?} to {step:?}");
            assert!(step.x.abs() < fp!(1.5) && step.y.abs() < fp!(1.5), "outside the walls: {step:?}");
            assert!(step.hit_x || step.x == at.0 + by.0);
            assert!(step.hit_y || step.y == at.1 + by.1);
            at = (step.x, step.y);
        }
    }

    #[test]
    fn far_places_and_strange_sizes_do_no_harm() {
        let far = (FP::MAX, FP::MIN);
        for at in [far, (FP::MIN, FP::MAX), (FP::ZERO, FP::ZERO)] {
            for by in [far, (FP::MIN, FP::MAX)] {
                for half in [HALF, (FP::ZERO, FP::ZERO), (fp!(-1), fp!(-1)), (FP::MAX, FP::MAX)] {
                    ROOM.slide(at, half, by, solid);
                    ROOM.overlaps(at, half, solid);
                    ROOM.tile_at(at.0, at.1);
                }
            }
        }
        assert!(ROOM.overlaps((FP::ZERO, FP::ZERO), (FP::MAX, FP::MAX), solid));
        assert!(!ROOM.overlaps(far, HALF, solid), "nothing is solid outside");
    }

    #[test]
    fn a_broken_map_is_refused() {
        for lines in [&[][..], &[""], &["##", "#"], &["é"]] {
            assert!(std::panic::catch_unwind(|| TileMap::new(lines, FP::ONE)).is_err(), "{lines:?}");
        }
        for size in [FP::ZERO, fp!(-1), fp!(2000)] {
            assert!(std::panic::catch_unwind(|| TileMap::new(&["#"], size)).is_err(), "{size:?}");
        }
    }
}
