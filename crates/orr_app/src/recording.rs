//! `--record` and `--replay`: a game in a file, to watch it again.
//!
//! The file is an `.orrp` recording of `orr_session`: the first frame, and what the players did in every tick.
//! A replay runs the rules of this build on it, so a bug that a player recorded happens again in the debugger, and
//! a build with other rules shows from which tick it plays differently.
//!
//! Every window of a networked game can record it (`orr_session::Tape`): the ticks that all players agree on, from the
//! one where the window came in.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use orr_bridge::{InProc, PlayHost, SimControl};
use orr_session::{ControlOp, PlaySession, ReplayError};
use orr_sim::Game;
use winit::keyboard::KeyCode;

/// Most files of one `--record` name.
const MAX_FILES: u32 = 9_999;

/// Can a recording be written to `path` later? Asked before the game starts, so that nobody plays for nothing.
pub(crate) fn check_target(path: &Path) -> Result<(), String> {
    if path.file_name().is_none() || path.is_dir() {
        return Err(format!("--record needs a file name, got '{}'", path.display()));
    }
    let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if !folder.is_dir() {
        return Err(format!("--record: there is no folder '{}'", folder.display()));
    }
    Ok(())
}

/// `bug.orrp`, then `bug-2.orrp`, `bug-3.orrp`...
fn numbered(path: &Path, n: u32) -> PathBuf {
    if n < 2 {
        return path.to_path_buf();
    }
    let mut name = path.file_stem().unwrap_or_default().to_os_string();
    name.push(format!("-{n}"));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

/// The recording of an offline game; `None` when no tick ran.
pub(crate) fn of<G: Game>(session: &PlaySession<G>) -> Option<Vec<u8>> {
    (session.last_tick() > session.first_tick()).then(|| session.save_replay())
}

/// Writes a recording to `path`, or to the next free number of it: a recording never replaces a file.
pub(crate) fn keep(bytes: &[u8], path: &Path) -> Result<PathBuf, String> {
    for n in 1..=MAX_FILES {
        let target = numbered(path, n);
        let failed = |e: std::io::Error| format!("the recording was not written to {}: {e}", target.display());
        match OpenOptions::new().write(true).create_new(true).open(&target) {
            Ok(mut file) => {
                file.write_all(bytes).and_then(|()| file.sync_all()).map_err(failed)?;
                return Ok(target);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(failed(e)),
        }
    }
    Err(format!("the recording was not written: {} and {MAX_FILES} numbers of it are taken", path.display()))
}

/// Opens a recording, ready to play. `config` is for a recording that has no first frame.
pub(crate) fn open<G: Game>(path: &Path, config: G::Config) -> Result<PlaySession<G>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read the recording {}: {e}", path.display()))?;
    let mut session = PlaySession::<G>::open_replay(&bytes, config, 0)
        .map_err(|e| format!("cannot play the recording {}: {}", path.display(), in_words(&e)))?;
    // After a change of the rules the recorded frames are of another game than the one in the window.
    session.seek_by_rules(true);
    session.control(ControlOp::Play);
    Ok(session)
}

/// The keys of a replay, for its start on stderr.
pub(crate) const KEYS: &str = "replay: K pauses and goes on, J and L jump a second back and on, comma and period go one tick back and on";

/// What a key does to a replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wind {
    /// Pauses, or goes on; at the end from the start.
    PlayOrPause,
    SecondBack,
    SecondOn,
    /// One tick, and stand still there.
    TickBack,
    TickOn,
}

impl Wind {
    pub fn of(key: KeyCode) -> Option<Wind> {
        Some(match key {
            KeyCode::KeyK => Wind::PlayOrPause,
            KeyCode::KeyJ => Wind::SecondBack,
            KeyCode::KeyL => Wind::SecondOn,
            KeyCode::Comma => Wind::TickBack,
            KeyCode::Period => Wind::TickOn,
            _ => return None,
        })
    }

    /// `true` when the game jumped to another tick, so that the views must start from its frame. A tick on is no jump:
    /// it is played, with its events.
    pub fn turn<G: Game>(self, bridge: &mut InProc<G, PlayHost<G>>) -> bool {
        let session = bridge.host().session();
        let (first, head, last, playing) = (session.first_tick(), session.head_tick(), session.last_tick(), session.is_playing());
        let second = u64::from(session.tick_rate().max(1));
        let (target, play) = match self {
            Wind::PlayOrPause if playing => (head, false),
            Wind::PlayOrPause => (if head < last { head } else { first }, true),
            Wind::SecondBack => (head.saturating_sub(second).max(first), playing),
            Wind::SecondOn => ((head + second).min(last), playing),
            Wind::TickBack => (head.saturating_sub(1).max(first), false),
            Wind::TickOn => (head, false),
        };
        // The queue of the bridge is empty: this thread is the only one that fills it.
        let mut control = |op| {
            let _ = bridge.control(op);
        };
        control(ControlOp::Pause);
        if target != head {
            control(ControlOp::Seek(target));
        }
        if play && target < last {
            control(ControlOp::Play);
        }
        if self == Wind::TickOn && head < last {
            // Not `InProc::step`, which does nothing in a pause.
            control(ControlOp::Step(1));
        }
        target != head
    }
}

/// Does the replay stand still before its end? At the end the picture goes on, as in a game that is over.
pub(crate) fn is_held<G: Game>(session: &PlaySession<G>) -> bool {
    !session.is_playing() && session.head_tick() < session.last_tick()
}

/// Why a recording does not open.
pub(crate) fn in_words(e: &ReplayError) -> String {
    let hint = match e {
        ReplayError::TooShort | ReplayError::BadMagic | ReplayError::UnsupportedVersion(_) => "",
        _ => " (the file is damaged, or it is of another game or of a version with other components, inputs or commands)",
    };
    format!("{e}{hint}")
}

/// What the window of a replay says about it.
#[derive(Default)]
pub(crate) struct ReplayWatch {
    title: String,
    told_different: bool,
    told_end: bool,
}

impl ReplayWatch {
    /// The new title of the window when it changed: `game - replay 0:07 / 1:30, paused at tick 431`. Says on stderr, once each, that the
    /// game plays differently and that the recording is over.
    pub fn look<G: Game>(&mut self, session: &PlaySession<G>, game: &str) -> Option<&str> {
        let clock = |tick: u64| {
            let seconds = (tick - session.first_tick()) / u64::from(session.tick_rate().max(1));
            format!("{}:{:02}", seconds / 60, seconds % 60)
        };
        let (head, last) = (session.head_tick(), session.last_tick());
        let mut title = format!("{game} - replay {} / {}", clock(head), clock(last));
        if is_held(session) {
            title += &format!(", paused at tick {head}");
        }
        if let Some(tick) = session.first_mismatch() {
            title += &format!(" (different from tick {tick})");
            if !std::mem::replace(&mut self.told_different, true) {
                eprintln!("replay: from tick {tick} on the game is not the recorded one: the rules changed since, or they use something outside of the game state");
            }
        }
        if head >= last && !std::mem::replace(&mut self.told_end, true) {
            let same = if session.first_mismatch().is_none() { ", every tick as recorded" } else { "" };
            eprintln!("replay: the recording ends at tick {last}{same}");
        }
        if title == self.title {
            return None;
        }
        self.title = title;
        Some(&self.title)
    }
}
