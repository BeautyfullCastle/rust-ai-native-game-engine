//! Save slots: the verified state of an offline run in a file, and back.
//!
//! A save is the deterministic frame snapshot of the simulation (`Frame::to_bytes`: the tick,
//! every component, singleton and list, the random generator state) plus a small header: the game
//! id and version, the player count and tick rate, the checksum of the frame, a label and the time.
//! Loading starts a new offline session from that frame. The checksum of the new session is the
//! checksum that was saved. Nothing of the file touches the running session until it was read,
//! checked and decoded completely.
//!
//! The files live in one folder per game (see [`SaveStore::default_dir`]), one file per slot:
//! `slot-<name>.orrsave`. A write goes to a temporary file in the same folder, is synced and then
//! renamed over the slot, so a slot holds either the old save or the new one.
//!
//! File format, version 1 (little endian, lengths are `u32` unless noted):
//!
//! ```text
//! "ORSV"  version u32 (= 1)
//! game id (len, utf-8)   game version u32   saved_at u64 (unix seconds)   label (len, utf-8)
//! players u8   tick_rate u32   tick u64   frame checksum u64   frame bytes (len u64, bytes)
//! xxh3 u64 of every byte before it
//! ```
//!
//! There is one current *format* version. A file of another one is refused with a message that names
//! both versions; the engine is in development and does not convert its own file format.
//!
//! The *game* version is the game's own. A save of an older game version loads when the game gave a
//! [`SaveMigration`] for every version from there to the current one, and is refused otherwise. The file
//! is not touched: the conversion happens in memory, and the next save is written in the new version.

use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orr_ecs::Frame;
use orr_session::{PlayConfig, PlaySession};
use orr_sim::{build_registry_with, ComponentRegistryBuilder, Game, Simulation};
use xxhash_rust::xxh3::xxh3_64;

/// The save format this build writes and reads.
pub const SAVE_VERSION: u32 = 1;
const MAGIC: [u8; 4] = *b"ORSV";
const EXTENSION: &str = "orrsave";
const PREFIX: &str = "slot-";
/// The most bytes of one save file that is read.
pub const MAX_SAVE_BYTES: u64 = 64 << 20;
const MAX_NAME: usize = 64;
const MAX_LABEL_BYTES: usize = 120;
const MAX_SLOT: usize = 32;
/// How old a temporary file must be to count as left behind by a run that was killed. A younger one may belong
/// to a second window of the game that is writing now.
const LEFTOVER_AGE: Duration = Duration::from_secs(60 * 60);

/// Why a save could not be written, read or used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveError {
    /// This run has no save slots: the game did not call `App::saves`, or the run is networked.
    Unavailable(String),
    /// A slot name must be 1 to 32 letters, digits, `-` or `_`.
    BadSlot(String),
    /// There is no save in the slot.
    NotFound(String),
    /// The file is damaged: wrong magic, cut off, a bad length or checksum, or a frame that does not decode.
    Corrupt(String),
    /// The file was written by another save format version.
    UnsupportedVersion { found: u32, supported: u32 },
    /// The save belongs to another game.
    ForeignGame { found: String, expected: String },
    /// The save was written by another version of this game, and no [`SaveMigration`] leads from there
    /// to this version.
    GameVersion { found: u32, expected: u32 },
    /// The [`SaveMigration`] from game version `from` refused the save.
    Migration { from: u32, why: String },
    /// The save does not fit this run (player count, tick rate).
    Mismatch(String),
    /// A file system error.
    Io(String),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Unavailable(why) => write!(f, "saving is not available: {why}"),
            SaveError::BadSlot(name) => write!(f, "bad slot name {name:?}: use 1 to {MAX_SLOT} letters, digits, '-' or '_'"),
            SaveError::NotFound(slot) => write!(f, "no save in slot {slot:?}"),
            SaveError::Corrupt(why) => write!(f, "the save is damaged: {why}"),
            SaveError::UnsupportedVersion { found, supported } => {
                write!(f, "the save has format version {found}, this build reads only version {supported}; saves are not migrated")
            }
            SaveError::ForeignGame { found, expected } => write!(f, "the save belongs to the game {found:?}, not to {expected:?}"),
            SaveError::GameVersion { found, expected } => {
                write!(f, "the save was made by game version {found}, this is version {expected}, and this build cannot convert it")
            }
            SaveError::Migration { from, why } => write!(f, "the save could not be converted from game version {from}: {why}"),
            SaveError::Mismatch(why) => write!(f, "the save does not fit this run: {why}"),
            SaveError::Io(why) => write!(f, "file error: {why}"),
        }
    }
}

impl std::error::Error for SaveError {}

fn io(context: &str, error: std::io::Error) -> SaveError {
    SaveError::Io(format!("{context}: {error}"))
}

/// What the header of a save says, without the frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveInfo {
    pub slot: String,
    /// The text the game gave when it saved (a level name, "Checkpoint 2"). Shown in a slot list.
    pub label: String,
    /// When the save was written: seconds since 1970-01-01 UTC.
    pub saved_at: u64,
    pub tick: u64,
    /// The checksum of the saved frame (`Frame::checksum`). After [`SaveStore::load`] converted an older
    /// save it is the one of the converted frame.
    pub checksum: u64,
    /// The game version that wrote the save (older than the current one for a save that is converted).
    pub game_version: u32,
    pub players: u8,
    pub tick_rate: u32,
}

/// One file of the save folder, as [`SaveStore::list`] sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveEntry {
    pub slot: String,
    /// The header, or why the file cannot be used.
    pub info: Result<SaveInfo, SaveError>,
}

/// One step that turns the frame of a save of game version `from` into one of version `from + 1`.
///
/// ```ignore
/// fn register_v1(b: &mut ComponentRegistryBuilder) {
///     b.register_component::<Pos>("Pos");       // unchanged: today's type
///     b.register_component::<ScoreV1>("Score"); // the old struct, under the name it had
/// }
/// fn v1_to_v2(old: &Frame, new: &mut Frame) -> Result<(), String> {
///     let (entities, scores) = old.dense::<ScoreV1>();
///     for (&entity, score) in entities.iter().zip(scores) {
///         new.add(entity, Score { points: score.points, lives: 3 });
///     }
///     Ok(())
/// }
/// App::<StarPick>::new().saves("star_pick", 2).migrate_saves(SaveMigration::new(1, register_v1, v1_to_v2))
/// ```
#[derive(Clone, Copy, Debug)]
pub struct SaveMigration {
    from: u32,
    register: fn(&mut ComponentRegistryBuilder),
    convert: fn(&Frame, &mut Frame) -> Result<(), String>,
}

impl SaveMigration {
    /// `register` is `Game::register` as it was in version `from`: the same names, sizes and order.
    ///
    /// `convert` gets the old frame and the new one. The new frame already has the tick, all entities,
    /// the random generator and everything whose name and size did not change ([`Frame::carried_to`]);
    /// `convert` fills in the rest. What it does not fill in stays empty or zero: the save still loads, but
    /// a value whose size changed and that came out empty is named on stderr and in [`LoadedSave::lost`].
    /// An `Err` refuses the save with that text.
    pub fn new(from: u32, register: fn(&mut ComponentRegistryBuilder), convert: fn(&Frame, &mut Frame) -> Result<(), String>) -> Self {
        Self { from, register, convert }
    }
}

/// A save that was read and checked: the frame is decoded and its checksum is the saved one (for a save
/// of an older game version: decoded, checked, and then converted).
pub struct LoadedSave {
    pub info: SaveInfo,
    frame: Frame,
    lost: Vec<String>,
}

impl LoadedSave {
    /// The saved frame.
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// What the [`SaveMigration`]s probably forgot to convert ([`Frame::lost_in`]), in words like
    /// `component "Score" (version 1 to 2)`. Empty for a save of this game version. Check in a test with
    /// a real old save that it is empty, or holds only what you mean to drop.
    pub fn lost(&self) -> &[String] {
        &self.lost
    }

    /// A new play session that starts at the saved tick with the saved state. `seed` only labels
    /// the recording of the session (the random generator state is part of the frame). Fails
    /// when the checksum of the new session is not the saved one.
    pub fn into_session<G: Game>(&self, seed: u64) -> Result<PlaySession<G>, SaveError> {
        let cfg = PlayConfig::new(self.info.players, seed, self.info.tick_rate);
        let session = PlaySession::<G>::from_frame(cfg, &self.frame).map_err(|e| SaveError::Corrupt(e.to_string()))?;
        let checksum = session.simulation().checksum();
        if checksum != self.info.checksum || session.simulation().tick() != self.info.tick {
            return Err(SaveError::Corrupt(format!("the new session has checksum {checksum:#x}, the save has {:#x}", self.info.checksum)));
        }
        Ok(session)
    }
}

/// The save folder of one game.
#[derive(Clone, Debug)]
pub struct SaveStore {
    dir: PathBuf,
    game: String,
    game_version: u32,
    /// In order: one step for every version from the oldest that loads up to the one before `game_version`.
    migrations: Vec<SaveMigration>,
}

pub(crate) fn valid_game(game: &str) -> bool {
    !game.is_empty() && game.len() <= MAX_NAME && game.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_slot(slot: &str) -> bool {
    !slot.is_empty() && slot.len() <= MAX_SLOT && slot.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn absolute_var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

impl SaveStore {
    /// The saves of `game` in the per-user data folder: [`SaveStore::default_dir`]. `game` is a
    /// stable id of 1 to 64 letters, digits, `-` or `_`. `game_version` is yours: raise it when an
    /// old save would no longer fit the game; a save of another version is refused unless
    /// [`SaveStore::with_migrations`] leads from it to this one.
    pub fn new(game: &str, game_version: u32) -> Result<Self, SaveError> {
        Self::at(Self::default_dir(game)?, game, game_version)
    }

    /// The same with an explicit folder (created at the first write).
    pub fn at(dir: impl Into<PathBuf>, game: &str, game_version: u32) -> Result<Self, SaveError> {
        if !valid_game(game) {
            return Err(SaveError::Unavailable(format!("bad game id {game:?}: use 1 to {MAX_NAME} letters, digits, '-' or '_'")));
        }
        Ok(Self { dir: dir.into(), game: game.to_string(), game_version, migrations: Vec::new() })
    }

    /// Lets saves of older game versions load. The steps (in any order) must lead without a gap to the
    /// version of this store, for example from 1 and from 2 for version 3; anything else is an error, because
    /// a step that can never run is a mistake in the game.
    pub fn with_migrations(mut self, mut steps: Vec<SaveMigration>) -> Result<Self, SaveError> {
        steps.sort_by_key(|step| step.from);
        for (wanted, step) in (0..self.game_version).rev().zip(steps.iter().rev()) {
            if step.from != wanted {
                return Err(SaveError::Unavailable(format!(
                    "the save migrations do not lead to game version {}: expected a step from version {wanted}, found one from version {}",
                    self.game_version, step.from
                )));
            }
        }
        if steps.len() as u64 > u64::from(self.game_version) {
            return Err(SaveError::Unavailable(format!("there are more save migrations than versions before game version {}", self.game_version)));
        }
        self.migrations = steps;
        Ok(self)
    }

    /// The steps that turn a save of game version `found` into one of this version: none for the
    /// same version, `None` when it cannot be done.
    fn path_from(&self, found: u32) -> Option<&[SaveMigration]> {
        let behind = self.game_version.checked_sub(found)? as usize;
        self.migrations.len().checked_sub(behind).map(|start| &self.migrations[start..])
    }

    /// Checks the file and that a save of its game version can be used here.
    fn decode<'a>(&self, bytes: &'a [u8], slot: &str) -> Result<(SaveInfo, &'a [u8]), SaveError> {
        let (info, frame) = decode(bytes, slot, &self.game)?;
        if self.path_from(info.game_version).is_none() {
            return Err(SaveError::GameVersion { found: info.game_version, expected: self.game_version });
        }
        Ok((info, frame))
    }

    /// `%LOCALAPPDATA%\orrery\games\<game>\saves` on Windows, `$XDG_DATA_HOME/orrery/games/<game>/saves`
    /// (else `~/.local/share/...`) on Linux, `~/Library/Application Support/orrery/games/<game>/saves` on macOS.
    pub fn default_dir(game: &str) -> Result<PathBuf, SaveError> {
        if !valid_game(game) {
            return Err(SaveError::Unavailable(format!("bad game id {game:?}")));
        }
        #[cfg(windows)]
        let base = absolute_var("LOCALAPPDATA").or_else(|| absolute_var("USERPROFILE").map(|p| p.join("AppData").join("Local")));
        #[cfg(target_os = "macos")]
        let base = absolute_var("HOME").map(|p| p.join("Library").join("Application Support"));
        #[cfg(all(unix, not(target_os = "macos")))]
        let base = absolute_var("XDG_DATA_HOME").or_else(|| absolute_var("HOME").map(|p| p.join(".local").join("share")));
        #[cfg(not(any(windows, unix)))]
        let base: Option<PathBuf> = None;
        let base = base.ok_or_else(|| SaveError::Unavailable("there is no per-user data folder on this system".to_string()))?;
        Ok(base.join("orrery").join("games").join(game).join("saves"))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn game(&self) -> &str {
        &self.game
    }

    pub fn game_version(&self) -> u32 {
        self.game_version
    }

    fn path(&self, slot: &str) -> Result<PathBuf, SaveError> {
        if !valid_slot(slot) {
            return Err(SaveError::BadSlot(slot.to_string()));
        }
        Ok(self.dir.join(format!("{PREFIX}{slot}.{EXTENSION}")))
    }

    /// Writes `frame` (the verified frame of a run with `players` players at `tick_rate`) into `slot`.
    pub fn write(&self, slot: &str, label: &str, frame: &Frame, players: u8, tick_rate: u32) -> Result<SaveInfo, SaveError> {
        self.write_bytes(slot, label, &frame.to_bytes(), frame.tick(), frame.checksum(), players, tick_rate)
    }

    /// Like [`SaveStore::write`] with the bytes of `Frame::to_bytes`.
    #[allow(clippy::too_many_arguments)]
    pub fn write_bytes(&self, slot: &str, label: &str, frame: &[u8], tick: u64, checksum: u64, players: u8, tick_rate: u32) -> Result<SaveInfo, SaveError> {
        self.write_keeping(&[slot.to_string()], label, frame, tick, checksum, players, tick_rate)
    }

    /// Like [`SaveStore::write_bytes`] into the first of `slots`. What was there moves on to the second, that
    /// to the third, and so on up to the first free slot, or else the last one is dropped. Nothing moves
    /// before the new save is on the disk. A run that is killed in between leaves a free slot, and only the
    /// save that was to be dropped is gone.
    #[allow(clippy::too_many_arguments)]
    fn write_keeping(&self, slots: &[String], label: &str, frame: &[u8], tick: u64, checksum: u64, players: u8, tick_rate: u32) -> Result<SaveInfo, SaveError> {
        let paths = slots.iter().map(|slot| self.path(slot)).collect::<Result<Vec<_>, _>>()?;
        let (Some(slot), Some(path)) = (slots.first(), paths.first()) else { return Err(SaveError::BadSlot(String::new())) };
        let label = clip_label(label);
        let saved_at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let info = SaveInfo { slot: slot.to_string(), label, saved_at, tick, checksum, game_version: self.game_version, players, tick_rate };
        let bytes = encode(&self.game, &info, frame);
        if bytes.len() as u64 > MAX_SAVE_BYTES {
            return Err(SaveError::Io(format!("the save is {} bytes, more than the {MAX_SAVE_BYTES} bytes allowed", bytes.len())));
        }
        self.make_dir()?;
        write_atomic_after(path, &bytes, || {
            let used = paths.iter().position(|path| is_free(path)).map_or(&paths[..], |free| &paths[..=free]);
            for pair in used.windows(2).rev() {
                fs::rename(&pair[0], &pair[1]).map_err(|e| io("move the older save", e))?;
            }
            Ok(())
        })?;
        Ok(info)
    }

    /// How many folders of the path belong to the game: `orrery/games/<game>/saves`, or the folder itself
    /// for another path.
    fn own_folders(&self) -> usize {
        if self.dir.ends_with(Path::new("orrery").join("games").join(&self.game).join("saves")) { 4 } else { 1 }
    }

    fn make_dir(&self) -> Result<(), SaveError> {
        make_real_dir(&self.dir, self.own_folders())
    }

    /// Removes the temporary files that runs left which were killed while they wrote a save. Nothing depends
    /// on it, so a file that cannot be removed stays without a word.
    fn remove_leftovers(&self) {
        // Like a write, this does not follow a link out of the save folder.
        if check_real_dir(&self.dir, self.own_folders()).is_err() {
            return;
        }
        let Ok(files) = fs::read_dir(&self.dir) else { return };
        for file in files.flatten().filter(|file| file.file_name().to_str().is_some_and(is_save_temp)) {
            // The metadata of the entry itself, not of what a link points to.
            let old = file.metadata().is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= LEFTOVER_AGE)));
            if old {
                let _ = fs::remove_file(file.path());
            }
        }
    }

    fn read_file(&self, slot: &str) -> Result<Vec<u8>, SaveError> {
        let path = self.path(slot)?;
        let file = match orr_fsid::open_file(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(SaveError::NotFound(slot.to_string())),
            Err(e) => return Err(io("open the save", e)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_SAVE_BYTES + 1).read_to_end(&mut bytes).map_err(|e| io("read the save", e))?;
        if bytes.len() as u64 > MAX_SAVE_BYTES {
            return Err(SaveError::Corrupt(format!("the file is larger than {MAX_SAVE_BYTES} bytes")));
        }
        Ok(bytes)
    }

    /// The header of the save in `slot`: checks the file, its version, its game and that its game version
    /// can be loaded, but does not decode or convert the frame.
    pub fn info(&self, slot: &str) -> Result<SaveInfo, SaveError> {
        let bytes = self.read_file(slot)?;
        self.decode(&bytes, slot).map(|(info, _)| info)
    }

    /// Reads, checks and decodes the save in `slot` for game `G`. `players` and `tick_rate` are those of
    /// the run that loads it: a save of another player count or tick rate is refused. The checksum of
    /// the decoded frame is the saved one. A save of an older game version is then converted step by step
    /// (see [`SaveStore::with_migrations`]); the file stays as it is.
    pub fn load<G: Game>(&self, slot: &str, players: u8, tick_rate: u32) -> Result<LoadedSave, SaveError> {
        let bytes = self.read_file(slot)?;
        let (mut info, frame_bytes) = self.decode(&bytes, slot)?;
        let steps = self.path_from(info.game_version).unwrap_or_default();
        if info.players != players || info.tick_rate != tick_rate {
            return Err(SaveError::Mismatch(format!(
                "the save has {} players at {} ticks per second, this run has {players} players at {tick_rate}",
                info.players, info.tick_rate
            )));
        }
        let registry = steps.first().map_or_else(Simulation::<G>::build_registry, |step| build_registry_with(step.register));
        let mut frame = Frame::from_bytes(registry, frame_bytes).map_err(|e| {
            SaveError::Corrupt(if steps.is_empty() { e.to_string() } else { format!("it does not decode as game version {}: {e}", info.game_version) })
        })?;
        if frame.checksum() != info.checksum || frame.tick() != info.tick {
            return Err(SaveError::Corrupt("the frame is not the one the header describes".to_string()));
        }
        let mut lost = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            let registry = steps.get(i + 1).map_or_else(Simulation::<G>::build_registry, |next| build_registry_with(next.register));
            let mut next = frame.carried_to(registry);
            (step.convert)(&frame, &mut next).map_err(|why| SaveError::Migration { from: step.from, why })?;
            next.set_tick(info.tick);
            lost.extend(frame.lost_in(&next).into_iter().map(|what| format!("{what} (version {} to {})", step.from, step.from + 1)));
            frame = next;
        }
        if !steps.is_empty() {
            info.checksum = frame.checksum();
        }
        if !lost.is_empty() {
            eprintln!("the save in slot {slot:?} was converted, but this came out empty: {}. Does the save migration fill it in?", lost.join(", "));
        }
        Ok(LoadedSave { info, frame, lost })
    }

    /// Every slot of the folder in name order. A file that cannot be used is listed with its error.
    /// A missing folder is an empty list.
    pub fn list(&self) -> Result<Vec<SaveEntry>, SaveError> {
        let read = match fs::read_dir(&self.dir) {
            Ok(read) => read,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io("list the save folder", e)),
        };
        let mut slots = Vec::new();
        for entry in read {
            let entry = entry.map_err(|e| io("list the save folder", e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(slot) = name.strip_prefix(PREFIX).and_then(|rest| rest.strip_suffix(&format!(".{EXTENSION}"))) else { continue };
            if valid_slot(slot) {
                slots.push(slot.to_string());
            }
        }
        slots.sort();
        Ok(slots.into_iter().map(|slot| SaveEntry { info: self.info(&slot), slot }).collect())
    }

    /// Removes the save in `slot`.
    pub fn delete(&self, slot: &str) -> Result<(), SaveError> {
        let path = self.path(slot)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(SaveError::NotFound(slot.to_string())),
            Err(e) => Err(io("delete the save", e)),
        }
    }
}

/// What the last save, load or checkpoint did, for a game to show in its own words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveNotice {
    Saved { slot: String, tick: u64 },
    /// A load was accepted. The new session starts when the frame ends.
    Loaded { slot: String, tick: u64 },
    Failed(String),
}

/// How long a [`SaveNotice`] stays, whatever the frame rate is.
pub const NOTICE_TIME: Duration = Duration::from_millis(2500);

/// The save state of a run, owned by `Views`: the folder, what a load must match, the load that waits
/// for the end of the frame, and the last notice.
#[derive(Default)]
pub(crate) struct SaveDesk {
    store: Option<SaveStore>,
    players: u8,
    tick_rate: u32,
    pending: Option<LoadedSave>,
    /// The notice and how long it still stays.
    notice: Option<(SaveNotice, Duration)>,
    /// The slot of the load that [`SaveDesk::take_pending`] gave out last.
    taken: Option<String>,
    autosave: Option<Autosave>,
    /// The autosave that is being written.
    writer: Option<JoinHandle<Result<SaveInfo, SaveError>>>,
    /// Goes up when an autosave moved older ones, so that a slot name may stand for another save now.
    moved: u64,
}

/// See [`crate::App::autosave`].
struct Autosave {
    /// The slot of the newest autosave, then those of the older ones that are kept.
    slots: Vec<String>,
    every: Duration,
    /// The tick from which the time to the next save counts. `None` while there is nothing to save.
    since: Option<u64>,
    /// The newest slot holds the game that is played now, so a newer state of it may replace it at any time.
    holds_this_game: bool,
}

impl SaveDesk {
    pub(crate) fn enable(&mut self, store: SaveStore, players: u8, tick_rate: u32) {
        store.remove_leftovers();
        self.store = Some(store);
        self.players = players;
        self.tick_rate = tick_rate;
    }

    /// The next session has no save slots, unless [`SaveDesk::enable`] is called again.
    pub(crate) fn disable(&mut self) {
        self.finish_writer();
        (self.store, self.pending, self.taken, self.notice) = (None, None, None, None);
    }

    pub(crate) fn enabled(&self) -> bool {
        self.store.is_some()
    }

    fn store(&self) -> Result<&SaveStore, SaveError> {
        self.store.as_ref().ok_or_else(|| SaveError::Unavailable("this run has no save slots: call App::saves, and note that a networked run has none".to_string()))
    }

    fn record<T>(&mut self, result: Result<T, SaveError>, notice: impl FnOnce(&T) -> SaveNotice) -> Result<T, SaveError> {
        let shown = match &result {
            Ok(value) => notice(value),
            Err(error) => SaveNotice::Failed(error.to_string()),
        };
        self.notice = Some((shown, NOTICE_TIME));
        result
    }

    /// Saves the verified frame `frame` into `slot`.
    pub(crate) fn save(&mut self, frame: Option<orr_bridge::FrameView<'_>>, slot: &str, label: &str) -> Result<SaveInfo, SaveError> {
        self.finish_writer();
        let result = (|| {
            let store = self.store()?;
            let frame = frame.ok_or_else(|| SaveError::Unavailable("there is no verified frame yet".to_string()))?;
            store.write_bytes(slot, label, &frame.to_bytes(), frame.tick(), frame.checksum(), self.players, self.tick_rate)
        })();
        self.record(result, |info| SaveNotice::Saved { slot: info.slot.clone(), tick: info.tick })
    }

    /// Reads and checks the save. When it is good the run replaces its session at the end of the frame.
    pub(crate) fn load<G: Game>(&mut self, slot: &str) -> Result<SaveInfo, SaveError> {
        self.finish_writer();
        let result = self.store().and_then(|store| store.load::<G>(slot, self.players, self.tick_rate));
        let result = self.record(result, |loaded| SaveNotice::Loaded { slot: loaded.info.slot.clone(), tick: loaded.info.tick });
        result.map(|loaded| {
            let info = loaded.info.clone();
            self.pending = Some(loaded);
            info
        })
    }

    pub(crate) fn take_pending(&mut self) -> Option<LoadedSave> {
        let loaded = self.pending.take()?;
        self.taken = Some(loaded.info.slot.clone());
        Some(loaded)
    }

    /// Autosaves into `slot` and keeps the last `keep` of them: the older ones in `slot-2`, `slot-3`, ...
    pub(crate) fn set_autosave(&mut self, slot: &str, every: Duration, keep: usize) {
        let older = (2..=keep).map(|n| format!("{slot}-{n}"));
        self.autosave = Some(Autosave { slots: std::iter::once(slot.to_string()).chain(older).collect(), every, since: None, holds_this_game: false });
    }

    /// See [`SaveDesk::moved`].
    pub(crate) fn moved(&self) -> u64 {
        self.moved
    }

    /// Waits for the autosave that is being written. After it every slot name stands for the same save
    /// until the next [`SaveDesk::autosave`].
    pub(crate) fn settle(&mut self) -> u64 {
        self.finish_writer();
        self.moved
    }

    /// The load that was taken last runs now.
    pub(crate) fn session_replaced(&mut self) {
        let loaded = self.taken.take();
        if let Some(auto) = &mut self.autosave {
            auto.since = None;
            // An older one goes on too: the newer ones move up and stay.
            auto.holds_this_game = loaded.is_some_and(|slot| auto.slots.contains(&slot));
        }
    }

    /// Once per frame, with the verified frame and the label the game gives now (`None`: nothing to save).
    /// Writes the autosave when it is due, on another thread: a disk can take longer than a frame.
    pub(crate) fn autosave(&mut self, frame: Option<orr_bridge::FrameView<'_>>, label: Option<String>) {
        if self.writer.as_ref().is_some_and(JoinHandle::is_finished) {
            self.finish_writer();
        }
        let (Some(store), Some(auto), Some(frame)) = (&self.store, &mut self.autosave, frame) else { return };
        let Some(label) = label else {
            (auto.since, auto.holds_this_game) = (None, false);
            return;
        };
        let (tick, players, tick_rate) = (frame.tick(), self.players, self.tick_rate);
        let period = (auto.every.as_secs_f64() * f64::from(tick_rate)).ceil().max(1.0) as u64;
        // A load that waits ends this game, and a slow disk gets the next save when it is done with the last one.
        if tick.saturating_sub(*auto.since.get_or_insert(tick)) < period || self.pending.is_some() || self.writer.is_some() {
            return;
        }
        auto.since = Some(tick);
        let (store, slots, bytes, checksum) = (store.clone(), auto.slots.clone(), frame.to_bytes(), frame.checksum());
        let write = move || store.write_keeping(&slots, &label, &bytes, tick, checksum, players, tick_rate);
        match std::thread::Builder::new().name("autosave".to_string()).spawn(write) {
            Ok(writer) => self.writer = Some(writer),
            Err(error) => self.fail(&io("start the autosave", error)),
        }
    }

    /// Waits for the autosave that is being written. Only a failure is news: a player who did not ask for a
    /// save is not told about every one.
    fn finish_writer(&mut self) {
        let Some(writer) = self.writer.take() else { return };
        // Also when it failed: some may have moved before that.
        self.moved += u64::from(self.autosave.as_ref().is_some_and(|auto| auto.slots.len() > 1));
        match writer.join() {
            Ok(Ok(_)) => self.autosave.iter_mut().for_each(|auto| auto.holds_this_game = auto.since.is_some()),
            Ok(Err(error)) => self.fail(&error),
            Err(_) => self.fail(&SaveError::Io("the autosave stopped halfway".to_string())),
        }
    }

    /// The run ends: writes what happened since the last autosave. The save of another game in the slot
    /// is not replaced by a game that was just started.
    pub(crate) fn last_autosave(&mut self, frame: Option<orr_bridge::FrameView<'_>>, label: Option<String>) -> Result<(), SaveError> {
        self.finish_writer();
        let (Some(store), Some(auto), Some(frame), Some(label)) = (&self.store, &self.autosave, frame, label) else { return Ok(()) };
        let free = || store.path(&auto.slots[0]).is_ok_and(|path| is_free(&path));
        if auto.since.is_none_or(|since| since == frame.tick()) || !(auto.holds_this_game || free()) {
            return Ok(());
        }
        store.write_keeping(&auto.slots, &label, &frame.to_bytes(), frame.tick(), frame.checksum(), self.players, self.tick_rate).map(drop)
    }

    pub(crate) fn list(&self) -> Result<Vec<SaveEntry>, SaveError> {
        self.store()?.list()
    }

    pub(crate) fn delete(&mut self, slot: &str) -> Result<(), SaveError> {
        self.finish_writer();
        let result = self.store().and_then(|store| store.delete(slot));
        if let Err(error) = &result {
            self.notice = Some((SaveNotice::Failed(error.to_string()), NOTICE_TIME));
        }
        result
    }

    /// A load that was accepted could not start its session.
    pub(crate) fn fail(&mut self, error: &SaveError) {
        self.notice = Some((SaveNotice::Failed(error.to_string()), NOTICE_TIME));
    }

    pub(crate) fn notice(&self) -> Option<&SaveNotice> {
        self.notice.as_ref().map(|(notice, _)| notice)
    }

    /// A frame of the length `frame` passes: a notice that was shown for [`NOTICE_TIME`] goes away.
    pub(crate) fn tick_notice(&mut self, frame: Duration) {
        if let Some((_, left)) = &mut self.notice {
            *left = left.saturating_sub(frame);
            if left.is_zero() {
                self.notice = None;
            }
        }
    }
}

/// At most 120 bytes, cut at a character boundary, without control characters.
fn clip_label(label: &str) -> String {
    let mut out = String::new();
    for c in label.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > MAX_LABEL_BYTES {
            break;
        }
        out.push(c);
    }
    out
}

fn put_str(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn encode(game: &str, info: &SaveInfo, frame: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(frame.len() + 128);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&SAVE_VERSION.to_le_bytes());
    put_str(&mut out, game);
    out.extend_from_slice(&info.game_version.to_le_bytes());
    out.extend_from_slice(&info.saved_at.to_le_bytes());
    put_str(&mut out, &info.label);
    out.push(info.players);
    out.extend_from_slice(&info.tick_rate.to_le_bytes());
    out.extend_from_slice(&info.tick.to_le_bytes());
    out.extend_from_slice(&info.checksum.to_le_bytes());
    out.extend_from_slice(&(frame.len() as u64).to_le_bytes());
    out.extend_from_slice(frame);
    let hash = xxh3_64(&out);
    out.extend_from_slice(&hash.to_le_bytes());
    out
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SaveError> {
        let end = self.at.checked_add(n).filter(|&end| end <= self.bytes.len()).ok_or_else(|| SaveError::Corrupt("the file is cut off".to_string()))?;
        let part = &self.bytes[self.at..end];
        self.at = end;
        Ok(part)
    }

    fn u32(&mut self) -> Result<u32, SaveError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }

    fn u64(&mut self) -> Result<u64, SaveError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().expect("8 bytes")))
    }

    fn text(&mut self, max: usize) -> Result<String, SaveError> {
        let len = self.u32()? as usize;
        if len > max {
            return Err(SaveError::Corrupt("a text field is too long".to_string()));
        }
        String::from_utf8(self.take(len)?.to_vec()).map_err(|_| SaveError::Corrupt("a text field is not utf-8".to_string()))
    }
}

/// Checks the file as a whole (not whether its game version can be used) and returns the header and the bytes of the frame.
fn decode<'a>(bytes: &'a [u8], slot: &str, game: &str) -> Result<(SaveInfo, &'a [u8]), SaveError> {
    let mut cursor = Cursor { bytes, at: 0 };
    if cursor.take(4)? != MAGIC {
        return Err(SaveError::Corrupt("this is not an Orrery save file".to_string()));
    }
    let version = cursor.u32()?;
    if version != SAVE_VERSION {
        return Err(SaveError::UnsupportedVersion { found: version, supported: SAVE_VERSION });
    }
    if bytes.len() < 8 {
        return Err(SaveError::Corrupt("the file is cut off".to_string()));
    }
    let (body, trailer) = bytes.split_at(bytes.len() - 8);
    if xxh3_64(body) != u64::from_le_bytes(trailer.try_into().expect("8 bytes")) {
        return Err(SaveError::Corrupt("the file checksum does not match".to_string()));
    }
    let mut cursor = Cursor { bytes: body, at: 8 };
    let found_game = cursor.text(MAX_NAME)?;
    if found_game != game {
        return Err(SaveError::ForeignGame { found: found_game, expected: game.to_string() });
    }
    let found_version = cursor.u32()?;
    let saved_at = cursor.u64()?;
    let label = cursor.text(MAX_LABEL_BYTES)?;
    let players = cursor.take(1)?[0];
    let tick_rate = cursor.u32()?;
    let tick = cursor.u64()?;
    let checksum = cursor.u64()?;
    let frame_len = usize::try_from(cursor.u64()?).map_err(|_| SaveError::Corrupt("the frame length is too large".to_string()))?;
    let frame = cursor.take(frame_len)?;
    if cursor.at != body.len() {
        return Err(SaveError::Corrupt("bytes follow the frame".to_string()));
    }
    let info = SaveInfo { slot: slot.to_string(), label, saved_at, tick, checksum, game_version: found_version, players, tick_rate };
    Ok((info, frame))
}

/// Whether `name` is one that [`write_atomic`] gives the temporary file of a slot.
fn is_save_temp(name: &str) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let parts = || {
        let (slot, rest) = name.strip_prefix('.')?.strip_prefix(PREFIX)?.split_once('.')?;
        let (process, count) = rest.strip_prefix(EXTENSION)?.strip_prefix('.')?.strip_suffix(".tmp")?.split_once('.')?;
        Some(valid_slot(slot) && number(process) && number(count))
    };
    parts().unwrap_or(false)
}

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Creates `dir`. A link or reparse point in its last `own` folders (`dir` is the first) is refused.
pub(crate) fn make_real_dir(dir: &Path, own: usize) -> Result<(), SaveError> {
    fs::create_dir_all(dir).map_err(|e| io("create the folder", e))?;
    check_real_dir(dir, own)
}

fn check_real_dir(dir: &Path, own: usize) -> Result<(), SaveError> {
    for folder in dir.ancestors().take(own) {
        let metadata = fs::symlink_metadata(folder).map_err(|e| io("check the folder", e))?;
        if !metadata.is_dir() || orr_fsid::is_link(&metadata) {
            return Err(SaveError::Io(format!("{} is not a real folder", folder.display())));
        }
    }
    Ok(())
}

/// Whether there is nothing at `path`.
fn is_free(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Writes `bytes` to a temporary file next to `path`, syncs it, and renames it over `path`.
/// On any failure the temporary file is removed and `path` is as it was.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SaveError> {
    write_atomic_after(path, bytes, || Ok(()))
}

/// Like [`write_atomic`], with `before` between the sync and the rename. When it fails nothing is renamed.
fn write_atomic_after(path: &Path, bytes: &[u8], before: impl FnOnce() -> Result<(), SaveError>) -> Result<(), SaveError> {
    let dir = path.parent().ok_or_else(|| SaveError::Io("the file has no folder".to_string()))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::Relaxed)));
    let result = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| io("create the temporary file", e))?;
        file.write_all(bytes).map_err(|e| io("write the file", e))?;
        file.sync_all().map_err(|e| io("sync the file", e))?;
        drop(file);
        before()?;
        fs::rename(&temp, path).map_err(|e| io("replace the file", e))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
        return result;
    }
    #[cfg(unix)]
    if let Ok(folder) = fs::File::open(dir) {
        let _ = folder.sync_all();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orr_app_save_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn info() -> SaveInfo {
        SaveInfo { slot: "a".to_string(), label: "Level 2".to_string(), saved_at: 99, tick: 7, checksum: 0xABCD, game_version: 3, players: 2, tick_rate: 60 }
    }

    #[test]
    fn older_saves_move_on_to_the_first_free_slot_and_only_the_last_is_dropped() {
        let dir = temp_dir("keeping");
        let store = SaveStore::at(&dir, "demo", 1).unwrap();
        let slots = ["auto", "auto-2", "auto-3"].map(String::from);
        let write = |tick| store.write_keeping(&slots, "", &[1], tick, 0, 1, 60);
        let ticks = || slots.iter().map(|slot| store.info(slot).ok().map(|info| info.tick)).collect::<Vec<_>>();
        for tick in 1..=4 {
            write(tick).unwrap();
        }
        assert_eq!(ticks(), [Some(4), Some(3), Some(2)]);
        // A gap (an erased save, or a run that was killed while they moved) is filled before one is dropped.
        store.delete("auto-2").unwrap();
        write(5).unwrap();
        assert_eq!(ticks(), [Some(5), Some(4), Some(2)]);
        store.delete("auto").unwrap();
        write(6).unwrap();
        assert_eq!(ticks(), [Some(6), Some(4), Some(2)]);
        // A slot that cannot be moved on to: the newest save stays and no temporary file does.
        store.delete("auto-3").unwrap();
        fs::create_dir_all(dir.join("slot-auto-3.orrsave").join("in the way")).unwrap();
        assert!(matches!(write(7), Err(SaveError::Io(_))));
        assert_eq!(ticks(), [Some(6), Some(4), None]);
        assert!(fs::read_dir(&dir).unwrap().flatten().all(|file| !is_save_temp(file.file_name().to_str().unwrap())));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_header_round_trips_and_the_checksum_of_the_file_guards_every_byte() {
        let bytes = encode("demo", &info(), &[1, 2, 3, 4]);
        let (back, frame) = decode(&bytes, "a", "demo").unwrap();
        assert_eq!(back, info());
        assert_eq!(frame, &[1, 2, 3, 4]);
        for at in 0..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0x01;
            assert!(decode(&damaged, "a", "demo").is_err(), "a flipped bit at {at} was not noticed");
        }
        for len in 0..bytes.len() {
            assert!(decode(&bytes[..len], "a", "demo").is_err(), "a file cut at {len} was accepted");
        }
    }

    #[test]
    fn a_foreign_game_a_game_version_and_a_format_version_are_refused_with_their_names() {
        let bytes = encode("demo", &info(), &[1]);
        assert_eq!(decode(&bytes, "a", "other").unwrap_err(), SaveError::ForeignGame { found: "demo".into(), expected: "other".into() });
        let store = |version| SaveStore::at("unused", "demo", version).unwrap();
        assert!(store(3).decode(&bytes, "a").is_ok());
        for expected in [2, 4] {
            assert_eq!(store(expected).decode(&bytes, "a").unwrap_err(), SaveError::GameVersion { found: 3, expected });
        }
        let mut future = bytes.clone();
        future[4..8].copy_from_slice(&2u32.to_le_bytes());
        let error = decode(&future, "a", "demo").unwrap_err();
        assert_eq!(error, SaveError::UnsupportedVersion { found: 2, supported: 1 });
        assert!(error.to_string().contains("version 2") && error.to_string().contains("not migrated"));
    }

    #[test]
    fn slot_and_game_names_are_checked_before_any_path_is_made() {
        let dir = temp_dir("names");
        let store = SaveStore::at(&dir, "demo", 1).unwrap();
        for bad in ["", "../x", "a/b", "a b", "con.", &"x".repeat(33)] {
            assert_eq!(store.path(bad).unwrap_err(), SaveError::BadSlot(bad.to_string()));
        }
        assert!(SaveStore::at(&dir, "../demo", 1).is_err());
        assert!(SaveStore::at(&dir, "", 1).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_label_is_cut_at_a_character_and_loses_control_characters() {
        assert_eq!(clip_label("a\nb\tc"), "abc");
        let long = "가".repeat(100);
        let cut = clip_label(&long);
        assert!(cut.len() <= MAX_LABEL_BYTES && cut.chars().all(|c| c == '가'));
        assert_eq!(cut.chars().count(), 40);
    }

    #[test]
    fn a_replaced_slot_holds_the_new_bytes_and_leaves_no_temporary_file() {
        let dir = temp_dir("atomic");
        let path = dir.join("slot-a.orrsave");
        write_atomic(&path, b"old").unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["slot-a.orrsave".to_string()]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_old_temporary_files_of_saves_are_removed_when_a_run_starts() {
        let dir = temp_dir("leftovers");
        let put = |name: &str, age: u64| {
            let file = fs::File::create(dir.join(name)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        };
        let day = 24 * 60 * 60;
        put(".slot-quick.orrsave.812.0.tmp", day);
        put(".slot-auto.orrsave.812.13.tmp", 2 * day);
        let kept = [
            (".slot-quick.orrsave.900.0.tmp", 5), // another window writes it now
            (".slot-a b.orrsave.812.0.tmp", day),
            (".slot-quick.orrsave.812.tmp", day),
            (".slot-quick.orrsave.812.x.tmp", day),
            (".notes.tmp", day),
            ("slot-quick.orrsave", day),
        ];
        for (name, age) in kept {
            put(name, age);
        }
        fs::create_dir(dir.join(".slot-folder.orrsave.1.1.tmp")).unwrap();
        SaveDesk::default().enable(SaveStore::at(&dir, "demo", 1).unwrap(), 1, 60);
        let mut left: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        let mut expected: Vec<_> = kept.iter().map(|(name, _)| name.to_string()).chain([".slot-folder.orrsave.1.1.tmp".to_string()]).collect();
        left.sort();
        expected.sort();
        assert_eq!(left, expected);
        // What a write really names its file is such a name.
        let real = format!(".slot-a.{EXTENSION}.{}.{}.tmp", std::process::id(), NEXT_TEMP.load(Ordering::Relaxed));
        assert!(is_save_temp(&real));
        let _ = fs::remove_dir_all(dir);
    }

    /// A read-only slot file cannot be replaced on Windows: the write fails after the temporary file exists.
    #[cfg(windows)]
    #[test]
    fn a_write_that_fails_keeps_the_old_save_and_removes_the_temporary_file() {
        let dir = temp_dir("atomic_fail");
        let path = dir.join("slot-a.orrsave");
        write_atomic(&path, b"old").unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions.clone()).unwrap();
        assert!(write_atomic(&path, b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        let names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["slot-a.orrsave".to_string()], "no temporary file is left");
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();
        let _ = fs::remove_dir_all(dir);
    }

    /// A folder without write permission stops the write before the rename (the test user must not be root).
    #[cfg(unix)]
    #[test]
    fn a_write_that_fails_keeps_the_old_save() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("atomic_fail");
        let path = dir.join("slot-a.orrsave");
        write_atomic(&path, b"old").unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        let failed = write_atomic(&path, b"new").is_err();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        if failed {
            assert_eq!(fs::read(&path).unwrap(), b"old");
        }
        let _ = fs::remove_dir_all(dir);
    }
}
