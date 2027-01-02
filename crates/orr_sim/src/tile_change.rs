//! Tiles of a [`TileMap`] that change while the game runs: walls that break and doors that open.

use bytemuck::{Pod, Zeroable};
use orr_ecs::{ComponentRegistryBuilder, Entity, Frame};
use orr_reflect::{Reflect, TypeRegistry};

use crate::TileMap;

mod sealed {
    pub trait Sealed {}
}

/// Where a [`TileMap`] has its letters: in the program, or in a copy with the changes of a frame ([`TileMap::now`]).
/// Write a function for both as `fn f<L: TileLetters>(map: &TileMap<L>)`.
pub trait TileLetters: sealed::Sealed + Clone {
    #[doc(hidden)]
    fn letter(&self, column: u32, row: u32) -> Option<u8>;
}

/// The letters as they are drawn in the source.
#[derive(Clone, Copy, Debug)]
pub struct DrawnTiles(pub(crate) &'static [&'static str]);

impl sealed::Sealed for DrawnTiles {}
impl TileLetters for DrawnTiles {
    fn letter(&self, column: u32, row: u32) -> Option<u8> {
        self.0.get(row as usize)?.as_bytes().get(column as usize).copied()
    }
}

/// The letters with the changes of a frame, line by line.
#[derive(Clone, Debug)]
pub struct ChangedTiles {
    letters: Vec<u8>,
    columns: u32,
}

impl sealed::Sealed for ChangedTiles {}
impl TileLetters for ChangedTiles {
    fn letter(&self, column: u32, row: u32) -> Option<u8> {
        if column >= self.columns {
            return None;
        }
        self.letters.get(row as usize * self.columns as usize + column as usize).copied()
    }
}

/// One tile that is not as the [`TileMap`] draws it. [`TileMap::set`] keeps one entity with this component for each.
///
/// They are entities, so a level that is entered ([`crate::level::enter`]) begins without them, and despawning all of
/// them repairs the map.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable, Reflect)]
pub struct TileChange {
    /// From the left, starting at 0.
    pub column: u16,
    /// From the top, starting at 0.
    pub row: u16,
    /// The ASCII code of the letter that is there now.
    pub letter: u32,
}

/// The component name of [`TileChange`] in the component registry and in scene files.
pub const TILE_CHANGE_NAME: &str = "orr_sim::TileChange";

/// Lets the rules change tiles with [`TileMap::set`]. Call it from `Game::register`.
pub fn register_tile_changes(builder: &mut ComponentRegistryBuilder) {
    builder.register_component::<TileChange>(TILE_CHANGE_NAME);
}

/// Registers [`TileChange`] for reflection under the same name, so that tools show the changed tiles.
pub fn register_tile_changes_reflect(types: &mut TypeRegistry) {
    types.register_component::<TileChange>(TILE_CHANGE_NAME);
}

impl TileMap {
    /// Changes the letter of one tile in the game state: a wall that breaks, a door that opens. Returns the letter that
    /// was there, and `None` outside the map, where nothing changes.
    ///
    /// The map itself stays as it is drawn. Ask [`TileMap::now`] for the one with the changes; the view of `orr_app`
    /// draws that one by itself. A frame has the changes of one map: a game with several levels plays one at a time.
    ///
    /// # Panics
    /// When the game did not call [`register_tile_changes`], or `letter` is not an ASCII character.
    ///
    /// ```
    /// use orr_sim::{fp, register_tile_changes, ComponentRegistryBuilder, Frame, TileMap, FP};
    ///
    /// const MAP: TileMap = TileMap::new(&["#####", "#@D.#", "#####"], FP::ONE);
    ///
    /// fn solid(tile: char) -> bool {
    ///     tile == '#' || tile == 'D'
    /// }
    ///
    /// let mut builder = ComponentRegistryBuilder::new();
    /// register_tile_changes(&mut builder); // in `Game::register`
    /// let mut frame = Frame::new(builder.build());
    ///
    /// let (hero, half, step) = (MAP.find('@').next().unwrap(), (fp!(0.4), fp!(0.4)), (FP::ONE, FP::ZERO));
    /// assert!(MAP.now(&frame).slide(hero, half, step, solid).hit_x);
    ///
    /// for (x, y) in MAP.find('D') {
    ///     MAP.set_at(&mut frame, x, y, '.'); // the door opens
    /// }
    /// assert!(!MAP.now(&frame).slide(hero, half, step, solid).hit_x);
    /// ```
    pub fn set(&self, frame: &mut Frame, column: u32, row: u32, letter: char) -> Option<char> {
        assert!(letter.is_ascii(), "the letters of a tile map are ASCII characters");
        assert!(is_registered(frame), "the game did not register tile changes: call `orr_sim::register_tile_changes(builder)` in `Game::register`");
        let drawn = self.tile(column, row)?;
        let change = TileChange { column: column as u16, row: row as u16, letter: letter.into() };
        let (entities, changes) = frame.dense::<TileChange>();
        let old = changes.iter().position(|old| (old.column, old.row) == (change.column, change.row)).map(|i| (entities[i], changes[i]));
        match old {
            Some((entity, _)) if letter == drawn => {
                frame.despawn(entity);
            }
            Some((entity, _)) => {
                frame.add(entity, change);
            }
            None if letter == drawn => {}
            None => {
                let entity: Entity = frame.spawn();
                frame.add(entity, change);
            }
        }
        Some(old.and_then(|(_, old)| old.ascii()).map_or(drawn, char::from))
    }

    /// [`TileMap::set`] for the tile at a place in the world.
    pub fn set_at(&self, frame: &mut Frame, x: orr_fp::FP, y: orr_fp::FP, letter: char) -> Option<char> {
        let (column, row) = self.index_at(x, y)?;
        self.set(frame, column, row, letter)
    }

    /// The map as it is in `frame`, with the tiles that [`TileMap::set`] changed. It answers everything that the drawn map
    /// does, and does not follow later changes. Making it copies all letters, so make it once in a system and not for
    /// every entity.
    pub fn now(&self, frame: &Frame) -> TileMap<ChangedTiles> {
        let changes = if is_registered(frame) { frame.dense::<TileChange>().1 } else { &[] };
        let columns = self.columns();
        let mut letters: Vec<u8> = self.letters.0.concat().into_bytes();
        for change in changes {
            // A tool or a scene file may have written anything.
            let (column, row) = (u32::from(change.column), u32::from(change.row));
            if let Some(letter) = change.ascii().filter(|_| column < columns && row < self.rows()) {
                letters[row as usize * columns as usize + column as usize] = letter;
            }
        }
        self.with_letters(ChangedTiles { letters, columns })
    }
}

impl TileChange {
    fn ascii(&self) -> Option<u8> {
        u8::try_from(self.letter).ok().filter(u8::is_ascii)
    }
}

fn is_registered(frame: &Frame) -> bool {
    frame.registry().component_id::<TileChange>().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level;
    use orr_fp::{fp, FrameRng, FP};

    const ROOM: TileMap = TileMap::new(&["#####", "#..##", "#.#.#", "#####"], FP::ONE);
    const HALF: (FP, FP) = (fp!(0.4), fp!(0.4));

    fn solid(tile: char) -> bool {
        tile == '#'
    }

    fn new_frame() -> Frame {
        let mut builder = ComponentRegistryBuilder::new();
        level::register(&mut builder);
        register_tile_changes(&mut builder);
        Frame::new(builder.build())
    }

    fn lines<L: TileLetters>(map: &TileMap<L>) -> Vec<String> {
        (0..map.rows()).map(|row| (0..map.columns()).map(|column| map.tile(column, row).unwrap()).collect()).collect()
    }

    #[test]
    fn a_changed_tile_is_there_until_it_is_changed_back() {
        let mut frame = new_frame();
        assert_eq!(lines(&ROOM.now(&frame)), lines(&ROOM));
        assert_eq!(ROOM.set(&mut frame, 2, 2, '.'), Some('#'));
        assert_eq!(ROOM.set(&mut frame, 2, 2, 'x'), Some('.'));
        assert_eq!(ROOM.set(&mut frame, 1, 1, '.'), Some('.'), "as drawn");
        assert_eq!(frame.count::<TileChange>(), 1);
        assert_eq!(lines(&ROOM.now(&frame)), ["#####", "#..##", "#.x.#", "#####"]);
        assert_eq!(lines(&ROOM), ["#####", "#..##", "#.#.#", "#####"]);
        assert_eq!(ROOM.set(&mut frame, 2, 2, '#'), Some('x'));
        assert_eq!((frame.count::<TileChange>(), frame.alive_count()), (0, 0));
    }

    #[test]
    fn outside_the_map_nothing_changes() {
        let mut frame = new_frame();
        for (column, row) in [(5, 0), (0, 4), (u32::MAX, 0), (65_536, 0)] {
            assert_eq!(ROOM.set(&mut frame, column, row, '.'), None);
            assert_eq!(ROOM.now(&frame).tile(column, row), None, "{column}, {row}");
        }
        assert_eq!(ROOM.set_at(&mut frame, fp!(-2.6), FP::ZERO, '.'), None);
        assert_eq!(frame.alive_count(), 0);
        assert_eq!(ROOM.set_at(&mut frame, fp!(0.2), fp!(-0.3), '.'), Some('#'));
        assert_eq!(ROOM.now(&frame).tile(2, 2), Some('.'));
    }

    #[test]
    fn boxes_ways_and_lines_follow_the_changes() {
        let mut frame = new_frame();
        let (left, right) = (ROOM.center(1, 2), ROOM.center(3, 2));
        let closed = ROOM.now(&frame);
        assert!(closed.slide(left, HALF, (fp!(2), FP::ZERO), solid).hit_x);
        assert!(!closed.sees(left, right, solid));
        assert_eq!(closed.way_to(right, solid).tiles(left), None);

        ROOM.set(&mut frame, 2, 2, '.');
        let open = ROOM.now(&frame);
        assert_eq!(open.slide(left, HALF, (fp!(2), FP::ZERO), solid).x, right.0);
        assert!(!open.overlaps(ROOM.center(2, 2), HALF, solid) && open.sees(left, right, solid));
        assert_eq!(open.way_to(right, solid).tiles(left), Some(2));
        assert_eq!(open.way_to(right, solid).step(left, HALF, FP::ONE), Some(ROOM.center(2, 2)));
        assert_eq!(open.find('.').count(), 5);
        assert!(!closed.sees(left, right, solid), "the older one stays");
    }

    #[test]
    fn a_changed_map_answers_like_one_that_is_drawn_so() {
        let mut rng = FrameRng::new(5);
        for _ in 0..40 {
            let mut draw = || (0..9).map(|_| (0..12).map(|_| if rng.next_u32() % 3 == 0 { '#' } else { '.' }).collect::<String>()).collect::<Vec<_>>();
            let (before, after) = (draw(), draw());
            let map = |lines: Vec<String>| {
                let lines: Vec<&'static str> = lines.into_iter().map(|line| &*line.leak()).collect();
                TileMap::new(lines.leak(), fp!(0.7)).with_top_left(fp!(1.3), fp!(-2))
            };
            let (before, after) = (map(before), map(after));
            let mut frame = new_frame();
            for (column, row) in (0..9).flat_map(|row| (0..12).map(move |column| (column, row))) {
                before.set(&mut frame, column, row, after.tile(column, row).unwrap());
            }
            let now = before.now(&frame);
            assert_eq!(lines(&now), lines(&after));
            for _ in 0..100 {
                let mut place = || (rng.range_fp(fp!(0), fp!(11)), rng.range_fp(fp!(-10), fp!(-1)));
                let (at, to) = (place(), place());
                let (half, by) = ((fp!(0.3), fp!(0.2)), (to.0 - at.0, to.1 - at.1));
                assert_eq!(now.slide(at, half, by, solid), after.slide(at, half, by, solid));
                assert_eq!(now.sees(at, to, solid), after.sees(at, to, solid));
                assert_eq!(now.way_to(to, solid).step(at, half, FP::ONE), after.way_to(to, solid).step(at, half, FP::ONE));
            }
        }
    }

    #[test]
    fn a_level_that_is_entered_begins_as_it_is_drawn() {
        let mut frame = new_frame();
        level::install(&mut frame, &[level::Level::default(), level::Level::default()]).unwrap();
        ROOM.set(&mut frame, 2, 2, '.');
        assert!(level::enter(&mut frame, 1));
        assert_eq!(lines(&ROOM.now(&frame)), lines(&ROOM));
    }

    #[test]
    fn a_rollback_brings_the_tile_back() {
        let mut frame = new_frame();
        ROOM.set(&mut frame, 1, 1, 'a');
        let mut saved = Frame::new(frame.registry().clone());
        saved.copy_from(&frame);
        ROOM.set(&mut frame, 2, 2, '.');
        assert_ne!(frame.checksum(), saved.checksum());
        frame.copy_from(&saved);
        assert_eq!(lines(&ROOM.now(&frame)), ["#####", "#a.##", "#.#.#", "#####"]);
        ROOM.set(&mut frame, 2, 2, '.');
        ROOM.set(&mut saved, 2, 2, '.');
        assert_eq!(frame.checksum(), saved.checksum());
    }

    #[test]
    fn strange_values_from_a_tool_are_left_out() {
        let mut frame = new_frame();
        for change in [
            TileChange { column: 9, row: 0, letter: 46 },
            TileChange { column: 0, row: 9, letter: 46 },
            TileChange { column: 1, row: 1, letter: 300 },
            TileChange { column: 1, row: 1, letter: 200 },
        ] {
            let entity = frame.spawn();
            frame.add(entity, change);
        }
        assert_eq!(lines(&ROOM.now(&frame)), lines(&ROOM));
    }

    #[test]
    fn without_registration_the_map_is_as_drawn_and_a_change_says_what_is_missing() {
        let mut frame = Frame::new(ComponentRegistryBuilder::new().build());
        assert_eq!(lines(&ROOM.now(&frame)), lines(&ROOM));
        let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ROOM.set(&mut frame, 1, 1, '#'))).unwrap_err();
        assert!(error.downcast_ref::<&str>().unwrap().contains("register_tile_changes"));
    }
}
