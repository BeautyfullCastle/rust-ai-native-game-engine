//! Levels: the scenes of a game, kept in the frame so that the rules can go from one to another.
//!
//! A [`Level`] holds the entities of one scene as raw bytes. It is baked before the simulation starts (see
//! `orr_reflect::Scene::bake_level`), and [`install`] copies all levels into the frame. They are then part of every
//! snapshot, checksum and join snapshot, so a rollback, a save, a replay and a player who joins late enter the same
//! levels. [`enter`] reads only the frame: no file and no clock.
//!
//! ```ignore
//! level::register(builder);                       // in `Game::register`
//!
//! let next = level::current(ctx.frame) + 1;       // in a system
//! if !level::enter(ctx.frame, next) {
//!     // that was the last level
//! }
//! ```
//!
//! `orr_app::App` installs the levels: number 0 is the file of `App::scene`, the others are those of `App::levels`.

use bytemuck::{Pod, Zeroable};

use crate::{ComponentId, ComponentRegistryBuilder, Entity, Frame, FrameList, SingletonId};

/// The name of [`LevelWord`] in the component registry.
pub const LEVEL_WORD_NAME: &str = "orr_ecs::LevelWord";

/// The name of [`LevelLibrary`] in the component registry.
pub const LEVEL_LIBRARY_NAME: &str = "orr_ecs::LevelLibrary";

/// Four bytes of the packed levels.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
pub struct LevelWord(pub u32);

/// All levels of a frame, and the number of the one that is played: a singleton.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
pub struct LevelLibrary {
    /// Where each level starts in this list, then the levels.
    pub words: FrameList<LevelWord>,
    /// The entities that [`enter`] made last, two words each (see [`entered`]).
    pub entered: FrameList<LevelWord>,
    /// How many levels are installed.
    pub count: u32,
    /// The level that [`enter`] made last, 0 before that.
    pub current: u32,
}

/// Raw bytes that refer to entities of the same level.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct LevelBytes {
    /// The value. What stands at the places of `refs` does not matter.
    pub bytes: Vec<u8>,
    /// Byte offset of an [`Entity`] in `bytes`, and the place of that entity in [`Level::entities`].
    pub refs: Vec<(u32, u32)>,
}

/// The entities of one scene, and the singleton values it gives.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Level {
    /// The components of each entity, in the order they are added.
    pub entities: Vec<Vec<(ComponentId, LevelBytes)>>,
    /// A value, and a mask of its size: only the bits set there are written.
    pub singletons: Vec<(SingletonId, LevelBytes, Vec<u8>)>,
}

/// Why [`install`] refused the levels. The frame is as before.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LevelError {
    /// The game did not call [`register`].
    NotRegistered,
    /// The frame already has levels.
    AlreadyInstalled,
    /// A component or singleton does not fit the types of the frame, or a reference is out of range.
    Invalid {
        /// The number of the level.
        level: u32,
    },
}

impl core::fmt::Display for LevelError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotRegistered => f.write_str("the game did not register levels: call `orr_sim::level::register(builder)` in `Game::register`"),
            Self::AlreadyInstalled => f.write_str("levels are already installed in this frame"),
            Self::Invalid { level } => write!(f, "level {level} does not fit the types of this game"),
        }
    }
}

impl std::error::Error for LevelError {}

/// Registers the store of the levels. Call it from `Game::register`.
pub fn register(builder: &mut ComponentRegistryBuilder) {
    builder.register_list::<LevelWord>(LEVEL_WORD_NAME);
    builder.register_singleton::<LevelLibrary>(LEVEL_LIBRARY_NAME);
}

/// Whether the game of this frame called [`register`].
pub fn is_registered(frame: &Frame) -> bool {
    frame.registry().singleton_id::<LevelLibrary>().is_some() && frame.registry().list_id::<LevelWord>().is_some()
}

/// How many levels the game has.
pub fn count(frame: &Frame) -> u32 {
    if is_registered(frame) { frame.singleton::<LevelLibrary>().count } else { 0 }
}

/// The number of the level that is played; the first is 0.
pub fn current(frame: &Frame) -> u32 {
    if is_registered(frame) { frame.singleton::<LevelLibrary>().current } else { 0 }
}

/// The entities that [`enter`] made last, in the order of [`Level::entities`], which is the order of the ids in the
/// scene file. Some may be gone by now. Empty before the first [`enter`].
pub fn entered(frame: &Frame) -> Vec<Entity> {
    if count(frame) == 0 {
        return Vec::new();
    }
    let words = frame.list(frame.singleton::<LevelLibrary>().entered);
    words.chunks_exact(2).map(|pair| Entity { index: pair[0].0, version: pair[1].0 }).collect()
}

/// Copies `levels` into the frame, once, before the first tick. The entities of the first one are not made: the
/// frame is expected to hold them already.
pub fn install(frame: &mut Frame, levels: &[Level]) -> Result<(), LevelError> {
    if !is_registered(frame) {
        return Err(LevelError::NotRegistered);
    }
    if count(frame) != 0 {
        return Err(LevelError::AlreadyInstalled);
    }
    if let Some(level) = levels.iter().position(|level| !fits(level, frame)) {
        return Err(LevelError::Invalid { level: level as u32 });
    }
    let mut words = vec![0; levels.len()];
    for (number, level) in levels.iter().enumerate() {
        words[number] = words.len() as u32;
        pack(level, &mut words);
    }
    let list = frame.alloc_list::<LevelWord>();
    words.into_iter().for_each(|word| frame.list_push(list, LevelWord(word)));
    let entered = frame.alloc_list::<LevelWord>();
    *frame.singleton_mut::<LevelLibrary>() = LevelLibrary { words: list, entered, count: levels.len() as u32, current: 0 };
    Ok(())
}

/// Despawns every entity and makes those of `level`. Returns `false`, and changes nothing, when there is no such level.
///
/// The number of the level that is played starts it again. Singletons keep their values, except for the ones that the
/// scene file of the level gives, so the score of the whole game belongs into a singleton. Random numbers go on.
/// What a system looked up before the call is gone: the handles of old entities find nothing.
pub fn enter(frame: &mut Frame, level: u32) -> bool {
    enter_keeping(frame, level, |_, _| false)
}

/// Like [`enter`], and the entities for which `keep` returns `true` stay as they are, for example the players.
/// The level is made next to them, so its file should not hold another copy.
pub fn enter_keeping(frame: &mut Frame, level: u32, keep: impl Fn(&Frame, Entity) -> bool) -> bool {
    if level >= count(frame) {
        return false;
    }
    let list = frame.singleton::<LevelLibrary>().words;
    let words = frame.list(list);
    let start = words[level as usize].0 as usize;
    let end = words.get(level as usize + 1).filter(|_| level + 1 < count(frame)).map_or(words.len(), |next| next.0 as usize);
    // A copy, because the frame changes while it is read.
    let words: Vec<LevelWord> = words[start..end].to_vec();
    let mut words = Words(words.into_iter());

    let old: Vec<Entity> = frame.entities().filter(|&entity| !keep(frame, entity)).collect();
    old.into_iter().for_each(|entity| {
        frame.despawn(entity);
    });
    // All entities first, as a bake does: a component may refer to a later one.
    let made: Vec<Entity> = (0..words.next()).map(|_| frame.spawn()).collect();
    for &entity in &made {
        for _ in 0..words.next() {
            let (id, bytes) = words.value(&made);
            let fitted = frame.insert_component_bytes(ComponentId(id), entity, &bytes);
            debug_assert!(fitted, "`install` checked the sizes");
        }
    }
    for _ in 0..words.next() {
        let (id, bytes) = words.value(&made);
        let mask = words.bytes(bytes.len());
        if let Some(old) = frame.singleton_bytes_mut(SingletonId(id)) {
            old.iter_mut().zip(bytes.iter().zip(mask)).for_each(|(old, (new, mask))| *old = (*old & !mask) | (new & mask));
        }
    }
    let library = frame.singleton_mut::<LevelLibrary>();
    library.current = level;
    let entered = library.entered;
    frame.list_clear(entered);
    made.iter().flat_map(|entity| [entity.index, entity.version]).for_each(|word| frame.list_push(entered, LevelWord(word)));
    true
}

fn fits(level: &Level, frame: &Frame) -> bool {
    let registry = frame.registry();
    let refs_fit = |value: &LevelBytes| {
        value.refs.iter().all(|&(at, target)| at as usize + size_of::<Entity>() <= value.bytes.len() && (target as usize) < level.entities.len())
    };
    level.entities.iter().flatten().all(|(id, value)| {
        id.0 < registry.component_count() && registry.component_size(*id) as usize == value.bytes.len() && refs_fit(value)
    }) && level.singletons.iter().all(|(id, value, mask)| {
        id.0 < registry.singleton_count() && registry.singleton_size(*id) as usize == value.bytes.len() && mask.len() == value.bytes.len() && refs_fit(value)
    })
}

fn pack(level: &Level, out: &mut Vec<u32>) {
    out.push(level.entities.len() as u32);
    for components in &level.entities {
        out.push(components.len() as u32);
        components.iter().for_each(|(id, value)| pack_value(id.0, value, out));
    }
    out.push(level.singletons.len() as u32);
    for (id, value, mask) in &level.singletons {
        pack_value(id.0, value, out);
        pack_bytes(mask, out);
    }
}

fn pack_value(id: u16, value: &LevelBytes, out: &mut Vec<u32>) {
    out.extend([u32::from(id), value.bytes.len() as u32, value.refs.len() as u32]);
    value.refs.iter().for_each(|&(at, target)| out.extend([at, target]));
    pack_bytes(&value.bytes, out);
}

fn pack_bytes(bytes: &[u8], out: &mut Vec<u32>) {
    out.extend(bytes.chunks(4).map(|chunk| {
        let mut word = [0; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        u32::from_ne_bytes(word)
    }));
}

/// Reads what [`pack`] wrote.
struct Words(std::vec::IntoIter<LevelWord>);

impl Words {
    fn next(&mut self) -> u32 {
        self.0.next().map_or(0, |word| word.0)
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        let mut bytes: Vec<u8> = (0..len.div_ceil(4)).flat_map(|_| self.next().to_ne_bytes()).collect();
        bytes.truncate(len);
        bytes
    }

    /// The type and the bytes of a value, with the references to the entities in `made`.
    fn value(&mut self, made: &[Entity]) -> (u16, Vec<u8>) {
        let (id, len, refs) = (self.next() as u16, self.next() as usize, self.next());
        let refs: Vec<(usize, Entity)> = (0..refs).map(|_| (self.next() as usize, made[self.next() as usize])).collect();
        let mut bytes = self.bytes(len);
        for (at, entity) in refs {
            bytes[at..at + size_of::<Entity>()].copy_from_slice(bytemuck::bytes_of(&entity));
        }
        (id, bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ComponentRegistry;

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
    struct Link {
        value: u32,
        to: Entity,
    }

    /// A size that is no multiple of a word.
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
    struct Tag([u8; 3]);

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
    struct Rules {
        gravity: u32,
        hidden: u32,
        boss: Entity,
    }

    fn registry(with_levels: bool) -> Arc<ComponentRegistry> {
        let mut builder = ComponentRegistryBuilder::new();
        builder.register_component::<Link>("Link");
        builder.register_component::<Tag>("Tag");
        builder.register_singleton::<Rules>("Rules");
        if with_levels {
            register(&mut builder);
        }
        builder.build()
    }

    fn link(value: u32, to: Option<u32>) -> (ComponentId, LevelBytes) {
        let bytes = bytemuck::bytes_of(&Link { value, to: Entity::NONE }).to_vec();
        (ComponentId(0), LevelBytes { bytes, refs: to.map(|to| (4, to)).into_iter().collect() })
    }

    fn levels() -> Vec<Level> {
        let tag = (ComponentId(1), LevelBytes { bytes: vec![1, 2, 3], refs: Vec::new() });
        let rules = Rules { gravity: 9, hidden: 77, boss: Entity::NONE };
        let mut mask = vec![0xff; 16];
        mask[4..8].fill(0); // `hidden`
        vec![
            Level { entities: vec![vec![link(1, None)]], singletons: Vec::new() },
            Level {
                entities: vec![vec![link(10, Some(1)), tag.clone()], vec![link(20, Some(0))], vec![tag]],
                singletons: vec![(SingletonId(0), LevelBytes { bytes: bytemuck::bytes_of(&rules).to_vec(), refs: vec![(8, 2)] }, mask)],
            },
        ]
    }

    /// As after the start of a game: the entities of level 0 are there, and one that the rules made.
    fn start() -> Frame {
        let mut frame = Frame::new(registry(true));
        for value in [1, 2] {
            let entity = frame.spawn();
            frame.add(entity, Link { value, to: Entity::NONE });
        }
        frame.singleton_mut::<Rules>().hidden = 5;
        install(&mut frame, &levels()).unwrap();
        frame
    }

    #[test]
    fn the_entities_of_a_level_replace_the_old_ones_and_refer_to_each_other() {
        let mut frame = start();
        assert_eq!((count(&frame), current(&frame)), (2, 0));
        let old: Vec<Entity> = frame.entities().collect();
        assert_eq!(entered(&frame), []);

        assert!(enter(&mut frame, 1));

        assert_eq!((current(&frame), frame.alive_count()), (1, 3));
        assert!(old.iter().all(|&entity| !frame.exists(entity)));
        let (entities, links) = frame.dense::<Link>();
        assert_eq!(links, [Link { value: 10, to: entities[1] }, Link { value: 20, to: entities[0] }]);
        assert_eq!(frame.dense::<Tag>().1, [Tag([1, 2, 3]); 2]);
        let made = entered(&frame);
        assert_eq!((made.len(), &made[..2]), (3, entities), "in the order of the level");
        let rules = *frame.singleton::<Rules>();
        assert_eq!((rules.gravity, rules.hidden), (9, 5), "a field outside of the mask keeps its value");
        assert_eq!(frame.get::<Tag>(rules.boss), Some(&Tag([1, 2, 3])));

        assert!(enter(&mut frame, 0), "and back to the first");
        assert_eq!((current(&frame), frame.dense::<Link>().1.to_vec()), (0, vec![Link { value: 1, to: Entity::NONE }]));
        assert_eq!(entered(&frame), frame.entities().collect::<Vec<_>>(), "only those of the last call");
        assert_eq!(frame.singleton::<Rules>().gravity, 9, "level 0 says nothing about the singleton");
    }

    #[test]
    fn a_level_that_is_not_there_changes_nothing() {
        let mut frame = start();
        let before = frame.checksum();
        assert!(!enter(&mut frame, 2));
        assert!(!enter(&mut frame, u32::MAX));
        assert_eq!(frame.checksum(), before);

        let mut bare = Frame::new(registry(false));
        assert!(!enter(&mut bare, 0));
        assert_eq!((count(&bare), current(&bare)), (0, 0));
        assert_eq!(entered(&bare), []);
    }

    #[test]
    fn kept_entities_stay_as_they_are() {
        let mut frame = start();
        let player = frame.entities().nth(1).unwrap();
        assert!(enter_keeping(&mut frame, 1, |frame, entity| frame.get::<Link>(entity).is_some_and(|link| link.value == 2)));
        assert_eq!(frame.alive_count(), 4);
        assert_eq!(frame.get::<Link>(player), Some(&Link { value: 2, to: Entity::NONE }));
    }

    #[test]
    fn a_frame_from_bytes_enters_the_same_level() {
        let mut one = start();
        let mut two = Frame::from_bytes(one.registry().clone(), &one.to_bytes()).unwrap();
        assert!(enter(&mut one, 1) && enter(&mut two, 1));
        assert_eq!(one.checksum(), two.checksum());
    }

    #[test]
    fn levels_that_do_not_fit_are_refused_and_leave_the_frame() {
        assert_eq!(install(&mut Frame::new(registry(false)), &levels()), Err(LevelError::NotRegistered));
        assert_eq!(install(&mut start(), &levels()), Err(LevelError::AlreadyInstalled));
        type Spoil = fn(&mut Level);
        let spoils: [Spoil; 5] = [
            |level| level.entities[0][0].1.bytes.truncate(4),
            |level| level.entities[0][0].0 = ComponentId(9),
            |level| level.entities[0][0].1.refs[0].1 = 3,
            |level| level.entities[0][0].1.refs[0].0 = 5,
            |level| level.singletons[0].2.truncate(3),
        ];
        for spoil in spoils {
            let mut levels = levels();
            spoil(&mut levels[1]);
            let mut frame = Frame::new(registry(true));
            let before = frame.checksum();
            assert_eq!(install(&mut frame, &levels), Err(LevelError::Invalid { level: 1 }));
            assert_eq!(frame.checksum(), before);
        }
    }
}
