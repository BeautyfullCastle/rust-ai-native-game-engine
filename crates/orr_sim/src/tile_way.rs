//! The way around the walls of a [`TileMap`], for enemies that follow somebody.

use orr_fp::FP;

use crate::TileMap;

/// The ways from everywhere on a [`TileMap`] to one place, from [`TileMap::way_to`].
///
/// Making one looks at every tile once, so make it once per tick for a target and ask it for all that go there.
/// It is not part of the game state: a system makes it, uses it and drops it.
///
/// ```
/// use orr_sim::{fp, TileMap, FP};
///
/// const MAP: TileMap = TileMap::new(&[
///     "#######",
///     "#e.#.p#",
///     "#..#..#",
///     "#.....#",
///     "#######",
/// ], FP::ONE);
///
/// fn solid(tile: char) -> bool {
///     tile == '#'
/// }
///
/// let player = MAP.find('p').next().unwrap();
/// let mut enemy = MAP.find('e').next().unwrap();
/// assert!(!MAP.sees(enemy, player, solid));
///
/// let way = MAP.way_to(player, solid);
/// assert_eq!(way.tiles(enemy), Some(8));
/// let mut ticks = 0;
/// while enemy != player {
///     enemy = way.step(enemy, (fp!(0.4), fp!(0.4)), fp!(0.1)).unwrap();
///     ticks += 1;
/// }
/// assert!(ticks < 80, "it cuts the corners");
/// ```
pub struct TileWay<F> {
    map: TileMap,
    to: (FP, FP),
    solid: F,
    /// How many tiles each tile is away, line by line. [`NO_WAY`] for solid tiles and those without a way.
    tiles: Vec<u32>,
}

const NO_WAY: u32 = u32::MAX;
/// How many tiles ahead a step looks for a place that it can go to in a straight line.
const AHEAD: usize = 16;
/// Most turns in one step. A box that goes through more in one tick stops early.
const MOST_TURNS: usize = 64;

impl TileMap {
    /// The ways to the place `to` that lead around the solid tiles. There is none when `to` is in a solid tile or outside the map.
    pub fn way_to<F: Fn(char) -> bool>(&self, to: (FP, FP), solid: F) -> TileWay<F> {
        let mut way = TileWay { map: *self, to, solid, tiles: vec![NO_WAY; self.columns() as usize * self.rows() as usize] };
        let Some(last) = self.index_at(to).filter(|tile| way.is_free(*tile)) else { return way };
        let index = way.index(last);
        way.tiles[index] = 0;
        let mut queue = std::collections::VecDeque::from([last]);
        while let Some(tile) = queue.pop_front() {
            let away = way.tiles[way.index(tile)] + 1;
            for next in way.beside(tile) {
                let index = way.index(next);
                if way.tiles[index] == NO_WAY && way.is_free(next) {
                    way.tiles[index] = away;
                    queue.push_back(next);
                }
            }
        }
        way
    }

    /// Whether no solid tile lies on the straight line between two places. Also not between two solid tiles that touch
    /// only with their corners. Outside the map nothing is solid.
    pub fn sees(&self, from: (FP, FP), to: (FP, FP), solid: impl Fn(char) -> bool) -> bool {
        self.fits_along(from, to, (FP::ZERO, FP::ZERO), &solid)
    }

    /// Whether a box with half the size `half` can go in a straight line and overlaps no solid tile on the way.
    fn fits_along(&self, from: (FP, FP), to: (FP, FP), half: (FP, FP), solid: &impl Fn(char) -> bool) -> bool {
        // Far enough away for every game, and small enough that the products below fit.
        let near = |place: i64| place.clamp(-(1 << 60), 1 << 60);
        // A line has the least thickness, so that it does not slip through between two tiles.
        let thick = |half: i64| half.clamp(1, 1 << 60);
        let (x, y, half_x, half_y) = self.in_map(from, half);
        let (to_x, to_y, ..) = self.in_map(to, half);
        let (x, y, to_x, to_y, half_x, half_y) = (near(x), near(y), near(to_x), near(to_y), thick(half_x), thick(half_y));
        let (by_x, by_y) = (i128::from(to_x - x), i128::from(to_y - y));
        let size = self.tile_size().raw();

        let covered = |a: i64, b: i64, half: i64, count: u32| {
            self.under(a.min(b), half, count).start..self.under(a.max(b), half, count).end
        };
        covered(y, to_y, half_y, self.rows()).all(|row| {
            // The box overlaps this row only while its middle is between these two.
            let top = i64::from(row) * size - half_y;
            let bottom = (i64::from(row) + 1) * size + half_y;
            let x_at = |at_y: i64| match by_y {
                0 => None,
                _ => Some(x + (by_x * i128::from(at_y - y) / by_y) as i64),
            };
            let (low, high) = (y.min(to_y), y.max(to_y));
            let a = x_at(top.clamp(low, high)).unwrap_or(x);
            let b = x_at(bottom.clamp(low, high)).unwrap_or(to_x);
            // The division rounds, so look a little further and decide exactly for every tile.
            covered(a, b, half_x + 1, self.columns()).all(|column| {
                let left = i64::from(column) * size - half_x;
                let right = (i64::from(column) + 1) * size + half_x;
                let apart = x.max(to_x) <= left || x.min(to_x) >= right || high <= top || low >= bottom;
                // On which side of the line the corners of the tile lie, made larger by the box.
                let side = |cx: i64, cy: i64| by_x * i128::from(cy - y) - by_y * i128::from(cx - x);
                let corners = [side(left, top), side(right, top), side(left, bottom), side(right, bottom)];
                let beside = (by_x, by_y) != (0, 0) && (corners.iter().all(|side| *side >= 0) || corners.iter().all(|side| *side <= 0));
                apart || beside || !self.tile(column, row).is_some_and(solid)
            })
        })
    }

    /// The column and row of a place.
    fn index_at(&self, (x, y): (FP, FP)) -> Option<(u32, u32)> {
        let (x, y, ..) = self.in_map((x, y), (FP::ZERO, FP::ZERO));
        let index = |place: i64, count: u32| u32::try_from(place.div_euclid(self.tile_size().raw())).ok().filter(|index| *index < count);
        Some((index(x, self.columns())?, index(y, self.rows())?))
    }
}

impl<F: Fn(char) -> bool> TileWay<F> {
    /// How many tiles the way from `from` is long, counted to the side, up and down. 0 in the tile of the target.
    /// `None` when there is no way, and outside the map.
    pub fn tiles(&self, from: (FP, FP)) -> Option<u32> {
        let tile = self.map.index_at(from)?;
        let away = self.tiles[self.index(tile)];
        // A middle that was pushed into a solid tile finds out again.
        let away = if away == NO_WAY { self.beside(tile).map(|next| self.tiles[self.index(next)]).min()?.saturating_add(1) } else { away };
        (away != NO_WAY).then_some(away)
    }

    /// Where a box with the middle `at` and half the size `half` is after it went `speed` further on its way.
    /// It goes straight where it can, around the corners, and never into a solid tile. At the target it stays.
    /// `None` when there is no way.
    ///
    /// The box must not be larger than a tile. A larger one gets stuck where only a tile is free.
    pub fn step(&self, at: (FP, FP), half: (FP, FP), speed: FP) -> Option<(FP, FP)> {
        let straight = self.map.fits_along(at, self.to, half, &self.solid);
        if !straight && self.tiles(at).is_none() {
            return None;
        }
        let (mut at, mut left) = (at, speed.max(FP::ZERO));
        for _ in 0..MOST_TURNS {
            if left == FP::ZERO || at == self.to {
                break;
            }
            let Some((next, used)) = self.leg(at, half, left) else { break };
            if next == at {
                break;
            }
            (at, left) = (next, left.saturating_sub(used).max(FP::ZERO));
        }
        Some(at)
    }

    /// Goes at most `left` in one direction. The new place, and how much of `left` that took.
    fn leg(&self, at: (FP, FP), half: (FP, FP), left: FP) -> Option<((FP, FP), FP)> {
        if let Some(leg) = self.straight(at, self.to, half, left) {
            return Some(leg);
        }
        let tile = self.map.index_at(at)?;
        // The tiles ahead. A box that can go straight to one can still do so after the step, and the tiles on a straight
        // line to one are on a shortest way too. So a box never turns back while the target stays.
        let mut ahead = [tile; AHEAD];
        let mut count = 0;
        let mut last = tile;
        while let Some(next) = self.next(last).filter(|_| count < AHEAD) {
            (ahead[count], last) = (next, next);
            count += 1;
        }
        let middle = |tile: (u32, u32)| self.map.center(tile.0, tile.1);
        if let Some(leg) = ahead[..count].iter().rev().find_map(|tile| self.straight(at, middle(*tile), half, left)) {
            return Some(leg);
        }
        // A corner is in the way: first to the middle line of the tile, then along it.
        let (to, side_first) = match ahead[..count].first() {
            Some(next) if next.0 != tile.0 => ((middle(*next).0, middle(tile).1), false),
            Some(next) => ((middle(tile).0, middle(*next).1), true),
            None => (self.to, true),
        };
        let toward = |from: FP, to: FP| to.saturating_sub(from).clamp(-left, left);
        let side = (toward(at.0, to.0), FP::ZERO);
        let up = (FP::ZERO, toward(at.1, to.1));
        let order = if side_first { [side, up] } else { [up, side] };
        order.into_iter().find_map(|by| {
            let slide = self.map.slide(at, half, by, &self.solid);
            let next = (slide.x, slide.y);
            (next != at).then(|| (next, (next.0 - at.0).abs() + (next.1 - at.1).abs()))
        })
    }

    /// Goes at most `left` straight to `to`, when the box fits all the way there, also after this step.
    fn straight(&self, at: (FP, FP), to: (FP, FP), half: (FP, FP), left: FP) -> Option<((FP, FP), FP)> {
        if !self.map.fits_along(at, to, half, &self.solid) {
            return None;
        }
        // Small enough that the squares fit.
        let way = |from: FP, to: FP| (i128::from(to.raw()) - i128::from(from.raw())).clamp(-(1 << 62), 1 << 62);
        let by = (way(at.0, to.0), way(at.1, to.1));
        let long = (by.0 * by.0 + by.1 * by.1).unsigned_abs().isqrt() as i128;
        let most = i128::from(left.raw());
        if long <= most {
            return Some((to, FP::from_raw(long as i64)));
        }
        let part = |by: i128| FP::from_raw((by * most / long) as i64);
        let next = (at.0 + part(by.0), at.1 + part(by.1));
        (next != at && self.map.fits_along(next, to, half, &self.solid)).then_some((next, left))
    }

    /// The tile after this one on the way.
    fn next(&self, tile: (u32, u32)) -> Option<(u32, u32)> {
        let away = self.tiles[self.index(tile)];
        self.beside(tile).filter(|next| self.tiles[self.index(*next)] < away).min_by_key(|next| self.tiles[self.index(*next)])
    }

    /// The tiles to the right, left, below and above that are on the map.
    fn beside(&self, (column, row): (u32, u32)) -> impl Iterator<Item = (u32, u32)> {
        let (columns, rows) = (self.map.columns(), self.map.rows());
        let all = [(column.wrapping_add(1), row), (column.wrapping_sub(1), row), (column, row.wrapping_add(1)), (column, row.wrapping_sub(1))];
        all.into_iter().filter(move |(column, row)| *column < columns && *row < rows)
    }

    fn index(&self, (column, row): (u32, u32)) -> usize {
        row as usize * self.map.columns() as usize + column as usize
    }

    fn is_free(&self, (column, row): (u32, u32)) -> bool {
        self.map.tile(column, row).is_some_and(|tile| !(self.solid)(tile))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orr_fp::{fp, FrameRng};

    const HALF: (FP, FP) = (fp!(0.4), fp!(0.4));
    const MAZE: TileMap = TileMap::new(
        &[
            "############",
            "#....#.....#",
            "#.##.#.###.#",
            "#.#..#...#.#",
            "#.#.###.##.#",
            "#.#.....#..#",
            "#.#####.#.##",
            "#.......#..#",
            "####.###.#.#",
            "#..........#",
            "############",
        ],
        FP::ONE,
    );

    fn solid(tile: char) -> bool {
        tile == '#'
    }

    /// A place where the box overlaps no wall.
    fn free_place(map: &TileMap, half: (FP, FP), rng: &mut FrameRng) -> (FP, FP) {
        loop {
            let ((left, top), (right, bottom)) = (map.top_left(), map.bottom_right());
            let at = (rng.range_fp(left, right), rng.range_fp(bottom, top));
            if !map.overlaps(at, half, solid) {
                return at;
            }
        }
    }

    #[test]
    fn everyone_arrives_without_touching_a_wall_or_turning_back() {
        let mut rng = FrameRng::new(3);
        let third = TileMap::new(MAZE_LINES, FP::from_raw(21845)).with_top_left(fp!(7.3), fp!(-2.1));
        for (map, half) in [(MAZE, HALF), (MAZE, (fp!(0.5), fp!(0.5))), (MAZE, (FP::ZERO, FP::ZERO)), (MAZE, (fp!(0.1), fp!(0.45))), (third, (fp!(0.16), fp!(0.12)))] {
            for speed in [fp!(0.03), fp!(0.11), fp!(0.7), fp!(40)] {
                for _ in 0..150 {
                    // A box that exactly fits has hardly a free place by chance, so it begins with a smaller one's tile.
                    let tight = half.0 == fp!(0.5);
                    let mut place = || {
                        let at = free_place(&map, if tight { HALF } else { half }, &mut rng);
                        if tight { map.index_at(at).map(|tile| map.center(tile.0, tile.1)).unwrap() } else { at }
                    };
                    let (mut at, to) = (place(), place());
                    let way = map.way_to(to, solid);
                    let mut away = way.tiles(at).expect("the maze is connected");
                    // Around the corners it goes at most along the sides of the tiles.
                    let mut ticks = (map.tile_size().mul_int(away as i32 + 3).raw() / speed.raw()) * 3 / 2 + 3;
                    while at != to {
                        let next = way.step(at, half, speed).unwrap();
                        assert!(!map.overlaps(next, half, solid), "{at:?} to {next:?}");
                        let now = way.tiles(next).unwrap();
                        assert!(now <= away, "back from {at:?} to {next:?} on the way to {to:?}");
                        let (x, y) = ((next.0 - at.0).abs(), (next.1 - at.1).abs());
                        assert!(x * x + y * y <= speed * speed + fp!(0.001), "too fast: {at:?} to {next:?}");
                        (at, away, ticks) = (next, now, ticks - 1);
                        assert!(ticks >= 0, "stuck at {at:?} on the way to {to:?}, speed {speed:?}, half {half:?}");
                    }
                    assert_eq!(way.step(at, half, speed), Some(to), "it stays there");
                }
            }
        }
    }

    const MAZE_LINES: &[&str] = &["#######", "#..#..#", "#.##.##", "#.....#", "#.#.#.#", "#######"];

    #[test]
    fn a_line_sees_what_many_small_boxes_on_it_do_not_touch() {
        let mut rng = FrameRng::new(11);
        let mut clear = 0;
        for round in 0..4000 {
            let half = if round % 2 == 0 { HALF } else { (fp!(0.05), fp!(0.3)) };
            let (from, to) = (free_place(&MAZE, half, &mut rng), free_place(&MAZE, half, &mut rng));
            let fits = MAZE.fits_along(from, to, half, &solid);
            assert_eq!(fits, MAZE.fits_along(to, from, half, &solid), "the same from both ends");
            let touches = |half: (FP, FP)| {
                (0..=512).any(|part| {
                    let on = |a: FP, b: FP| a + FP::from_raw((b - a).raw() * part / 512);
                    MAZE.overlaps((on(from.0, to.0), on(from.1, to.1)), half, solid)
                })
            };
            let bit = fp!(0.001);
            if fits {
                clear += 1;
                assert!(!touches((half.0 - bit, half.1 - bit)), "{from:?} to {to:?}");
            } else {
                // The samples are at most 12/512 apart.
                assert!(touches((half.0 + fp!(0.03), half.1 + fp!(0.03))), "{from:?} to {to:?}");
            }
        }
        assert!(clear > 200, "{clear}");
    }

    #[test]
    fn nobody_sees_through_walls_edges_or_corners() {
        const MAP: TileMap = TileMap::new(&["..#", ".#.", "..."], FP::ONE);
        let at = |x: FP, y: FP| (x, y);
        assert!(MAP.sees(at(fp!(-1), fp!(1)), at(fp!(-1), fp!(-1)), solid));
        assert!(MAP.sees(at(fp!(-1), fp!(-1)), at(fp!(1), fp!(-1)), solid));
        assert!(!MAP.sees(at(fp!(-1), fp!(0)), at(fp!(1), fp!(0)), solid));
        assert!(!MAP.sees(at(fp!(0), fp!(1)), at(fp!(1), fp!(0)), solid), "between two corners that touch");
        const WALL: TileMap = TileMap::new(&["...", "###", "###", "..."], FP::ONE);
        assert!(!WALL.sees(at(fp!(0.5), fp!(1.5)), at(fp!(0.5), fp!(-1.5)), solid), "along the line between two tiles");
        assert!(!WALL.sees(at(fp!(-2), FP::ZERO), at(fp!(2), FP::ZERO), solid), "along the line between two rows");
        assert!(WALL.sees(at(fp!(0), fp!(1.5)), at(fp!(0), fp!(1.5)), solid), "itself");
        assert!(WALL.sees(at(fp!(-5), fp!(9)), at(fp!(5), fp!(9)), solid), "outside nothing is solid");
    }

    #[test]
    fn without_a_way_there_is_no_step() {
        const MAP: TileMap = TileMap::new(&["#####", "#a#b#", "#####"], FP::ONE);
        let (a, b) = (MAP.find('a').next().unwrap(), MAP.find('b').next().unwrap());
        let wall = (FP::ZERO, FP::ZERO);
        for (from, to) in [(a, b), (b, a), (a, wall), (a, (fp!(9), FP::ZERO)), ((fp!(9), FP::ZERO), a)] {
            let way = MAP.way_to(to, solid);
            assert_eq!((way.tiles(from), way.step(from, HALF, FP::ONE)), (None, None), "{from:?} to {to:?}");
        }
        let way = MAP.way_to(a, solid);
        assert_eq!((way.tiles(a), way.step(a, HALF, FP::ONE)), (Some(0), Some(a)));
        assert_eq!(way.step((a.0 + fp!(0.1), a.1), HALF, fp!(-1)), Some((a.0 + fp!(0.1), a.1)), "no speed, no step");
    }

    #[test]
    fn a_wide_box_stops_where_it_touches_the_wall_beside_the_target() {
        // The small target hugs the wall, where the middle of the wide box cannot be.
        let to = (fp!(-4.95), fp!(4.45));
        let way = MAZE.way_to(to, solid);
        let mut at = (fp!(-4.5), fp!(1.5));
        for _ in 0..200 {
            at = way.step(at, HALF, fp!(0.1)).unwrap();
        }
        assert!(!MAZE.overlaps(at, HALF, solid));
        assert!((at.0 - fp!(-4.6)).abs() < fp!(0.001) && (at.1 - fp!(4.1)).abs() < fp!(0.001), "{at:?}");
        assert_eq!(way.step(at, HALF, fp!(0.1)), Some(at), "it rests");
    }

    #[test]
    fn far_places_and_strange_sizes_do_no_harm() {
        let places = [(FP::MAX, FP::MIN), (FP::MIN, FP::MAX), (FP::ZERO, FP::ZERO), (fp!(-4.5), fp!(4.5))];
        for to in places {
            let way = MAZE.way_to(to, solid);
            for at in places {
                for half in [HALF, (FP::ZERO, FP::ZERO), (fp!(-1), fp!(-1)), (fp!(3), fp!(3)), (FP::MAX, FP::MAX)] {
                    for speed in [FP::MIN, FP::from_raw(1), fp!(0.1), FP::MAX] {
                        way.step(at, half, speed);
                    }
                }
                MAZE.sees(at, to, solid);
            }
        }
    }
}
