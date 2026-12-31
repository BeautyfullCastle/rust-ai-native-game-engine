//! Why the last run of a game died, in a text file that a player can send to its developer
//! (see [`crate::App::crash_report`]).
//!
//! ```text
//! orrery-crash 1
//! game star_pick 0.1.0
//! engine 0.1.0
//! system windows x86_64
//!
//! panic in thread main, 2026-12-28 22:18:03 UTC, 94.2 s after the start
//! panicked at src/main.rs:41:9:
//! index out of bounds: the len is 3 but the index is 3
//! backtrace:
//! ...
//! ```
//!
//! The game that was played goes beside it as a recording for `--replay`, and the report then has the line
//! `recording crash.orrp` after `system`.

use std::backtrace::Backtrace;
use std::io::Write;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::player_file::{Place, PlayerFile};
use crate::save::SaveError;

const FILE: &str = "crash.txt";
/// The report of an earlier run, which a new one does not replace at once.
const OLD_FILE: &str = "crash-old.txt";
/// The game that died, for `--replay`.
const GAME: &str = "crash.orrp";
const OLD_GAME: &str = "crash-old.orrp";
/// The first failure is the cause; a few more show what it led to.
const MAX_FAILURES: usize = 4;
/// Of one failure, so that a deep recursion does not fill the disk.
const MAX_FAILURE_BYTES: usize = 32 * 1024;

struct Reporter {
    file: PlayerFile,
    start: Instant,
    written: Mutex<Written>,
}

#[derive(Default)]
struct Written {
    header: String,
    text: String,
    failures: usize,
    /// The files of the earlier run made room.
    moved: bool,
    game: Game,
    /// The file has the text.
    kept: bool,
}

/// The recording of the game that died.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Game {
    #[default]
    Missing,
    /// The first game that is offered is the one that failed, also when it cannot be written.
    Failed,
    Kept,
}

/// A process has one panic hook, so it has one reporter.
static REPORTER: OnceLock<Reporter> = OnceLock::new();

/// From now on a panic in any thread is written to the file. Fails for a bad game id only.
pub(crate) fn install(place: Place, version: &str) -> Result<(), SaveError> {
    let game = match &place {
        Place::Game(game) => format!("game {game} {version}"),
        Place::File(_) => format!("game {version}"),
    };
    let Some(file) = PlayerFile::locate(place, FILE, "reasons of crashes")? else { return Ok(()) };
    let engine = env!("CARGO_PKG_VERSION");
    let header = format!("orrery-crash 1\n{game}\nengine {engine}\nsystem {} {}\n", std::env::consts::OS, std::env::consts::ARCH);
    let reporter = Reporter { file, start: Instant::now(), written: Mutex::new(Written { header, ..Written::default() }) };
    if REPORTER.set(reporter).is_err() {
        return Ok(());
    }
    let next = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let title = format!("panic in thread {}", thread.name().unwrap_or("without a name"));
        // First the file: the next hook can wait for the player to close a message box.
        failed(&title, &format!("{info}\nbacktrace:\n{}", Backtrace::force_capture()));
        next(info);
        say(&note());
    }));
    Ok(())
}

/// The run ended with this error.
pub(crate) fn error(reason: &str) {
    failed("error", reason);
    say(&note());
}

/// Does a game that dies in this run leave its recording?
pub(crate) fn wants_game() -> bool {
    REPORTER.get().is_some_and(|reporter| reporter.lock().game == Game::Missing)
}

/// Did something fail in this run, on any thread?
pub(crate) fn has_failed() -> bool {
    REPORTER.get().is_some_and(|reporter| reporter.lock().failures > 0)
}

/// Writes the recording of the game that failed beside the report. The report can come before it or after it.
pub(crate) fn keep_game(recording: &[u8]) {
    let Some(reporter) = REPORTER.get() else { return };
    let mut written = reporter.lock();
    if written.game != Game::Missing {
        return;
    }
    reporter.make_room(&mut written);
    let file = reporter.file.beside(GAME);
    if let Err(error) = file.write(recording) {
        written.game = Game::Failed;
        return say(&format!("the game that failed was not written to {}: {error}", file.path().display()));
    }
    written.game = Game::Kept;
    say(&format!("The game that failed: {} (watch it with --replay)", file.path().display()));
    if written.failures > 0 {
        reporter.write(&mut written);
    }
}

/// Where the report is, to put after the reason that the player sees; empty without one.
pub(crate) fn note() -> String {
    match REPORTER.get() {
        Some(reporter) if reporter.lock().kept => {
            format!("\n\nCrash report: {}", reporter.file.path().display())
        }
        _ => String::new(),
    }
}

/// Unlike `eprintln!` this does not panic without a reader, which would abort inside the panic hook.
fn say(text: &str) {
    let text = text.trim_start();
    if !text.is_empty() {
        let _ = writeln!(std::io::stderr(), "{text}");
    }
}

fn failed(title: &str, text: &str) {
    let Some(reporter) = REPORTER.get() else { return };
    let mut written = reporter.lock();
    if written.failures == MAX_FAILURES {
        return;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs());
    let after = reporter.start.elapsed().as_secs_f32();
    let text = shorten(text.trim_end(), MAX_FAILURE_BYTES);
    written.text += &format!("\n{title}, {}, {after:.1} s after the start\n{text}\n", utc(now));
    written.failures += 1;
    reporter.make_room(&mut written);
    reporter.write(&mut written);
}

impl Reporter {
    fn lock(&self) -> MutexGuard<'_, Written> {
        self.written.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before the first file of this run: a report and the game beside it are always of the same run.
    fn make_room(&self, written: &mut Written) {
        if std::mem::replace(&mut written.moved, true) {
            return;
        }
        let path = |name| self.file.beside(name).path().to_path_buf();
        // A file that is not there is fine.
        if std::fs::rename(self.file.path(), path(OLD_FILE)).is_ok() {
            let _ = std::fs::remove_file(path(OLD_GAME));
            let _ = std::fs::rename(path(GAME), path(OLD_GAME));
        }
        let _ = std::fs::remove_file(path(GAME));
    }

    fn write(&self, written: &mut Written) {
        let recording = if written.game == Game::Kept { format!("recording {GAME}\n") } else { String::new() };
        match self.file.write(format!("{}{recording}{}", written.header, written.text)) {
            Ok(()) => written.kept = true,
            Err(error) => say(&format!("the crash report was not written to {}: {error}", self.file.path().display())),
        }
    }
}

fn shorten(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let end = (0..=max).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
    format!("{}\n(cut here, {} bytes more)", &text[..end], text.len() - end)
}

/// `2026-12-28 22:18:03 UTC`, from the days-to-date rule of the Gregorian calendar with years that start in March.
fn utc(unix_seconds: u64) -> String {
    let (days, seconds) = (unix_seconds / 86_400 + 719_468, unix_seconds % 86_400);
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + u64::from(month <= 2);
    format!("{year}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::{Command, Stdio};

    /// The failing game of the tests below, which run it as a child process: a hook belongs to a process.
    #[test]
    fn child() {
        let (Ok(how), Some(path)) = (std::env::var("ORR_CRASH_CHILD"), std::env::var_os("ORR_CRASH_FILE")) else { return };
        install(Place::File(path.into()), "1.2.3").unwrap();
        match how.as_str() {
            "error" => error("no window"),
            "thread" => {
                let loader = std::thread::Builder::new().name("loader".to_string()).spawn(|| panic!("lost level"));
                assert!(loader.unwrap().join().is_err());
                (0..9).for_each(|i| error(&format!("after it {i}")));
            }
            "panic" => panic!("lost window"),
            "game, error" => {
                keep_game(b"first game");
                keep_game(b"another");
                error("no window");
            }
            "error, game" => {
                assert!(wants_game() && !has_failed());
                error("no window");
                assert!(wants_game() && has_failed());
                keep_game(b"second game");
                assert!(!wants_game());
            }
            _ => {}
        }
    }

    fn run(how: &str, file: &Path) -> String {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "crash::tests::child", "--nocapture"]).env("ORR_CRASH_CHILD", how).env("ORR_CRASH_FILE", file);
        let output = child.stdin(Stdio::null()).output().unwrap();
        assert_eq!(output.status.success(), how != "panic");
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    #[test]
    fn a_failed_run_leaves_a_report_and_keeps_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("game").join(FILE);
        let read = |name: &str| std::fs::read_to_string(file.with_file_name(name)).unwrap();

        assert!(!run("fine", &file).contains("Crash report"));
        assert!(!file.exists(), "a run that ends well leaves nothing");

        let told = run("panic", &file);
        assert!(told.contains("lost window") && told.contains(&format!("Crash report: {}", file.display())), "{told}");
        let first = read(FILE);
        assert!(first.starts_with("orrery-crash 1\ngame 1.2.3\nengine "), "{first}");
        assert!(first.contains(&format!("\nsystem {} {}\n", std::env::consts::OS, std::env::consts::ARCH)), "{first}");
        assert!(first.contains("\npanic in thread crash::tests::child, 20") && first.contains("crash.rs:"), "{first}");
        assert!(first.contains("\nlost window\nbacktrace:\n"), "{first}");

        run("fine", &file);
        assert_eq!(read(FILE), first, "a good run does not remove it");
        run("error", &file);
        assert_eq!(read(OLD_FILE), first);
        let second = read(FILE);
        assert!(second.contains("\nerror, 20") && second.ends_with(" s after the start\nno window\n"), "{second}");
    }

    #[test]
    fn the_game_that_failed_stays_with_its_report() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("game").join(FILE);
        let read = |name: &str| std::fs::read_to_string(file.with_file_name(name)).ok();
        let marked = |name: &str| read(name).unwrap().contains("\nrecording crash.orrp\n\nerror, 20");

        let told = run("game, error", &file);
        assert!(told.contains(&file.with_file_name(GAME).display().to_string()), "{told}");
        assert_eq!((read(GAME).as_deref(), marked(FILE)), (Some("first game"), true));
        run("error, game", &file);
        assert_eq!((read(GAME).as_deref(), marked(FILE)), (Some("second game"), true));
        assert_eq!((read(OLD_GAME).as_deref(), marked(OLD_FILE)), (Some("first game"), true));

        // A run that failed without a game does not get the game of another run, now or as the older one.
        run("error", &file);
        assert_eq!((read(GAME), marked(FILE)), (None, false));
        assert_eq!((read(OLD_GAME).as_deref(), marked(OLD_FILE)), (Some("second game"), true));
        run("error", &file);
        assert_eq!((read(GAME), read(OLD_GAME), marked(OLD_FILE)), (None, None, false));
        // The player sent the report and deleted it.
        run("error, game", &file);
        std::fs::remove_file(&file).unwrap();
        run("error", &file);
        assert_eq!((read(GAME), marked(FILE)), (None, false));
    }

    #[test]
    fn the_first_failure_of_a_run_stays_and_the_rest_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        run("thread", &file);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\npanic in thread loader, ") && text.contains("lost level"), "{text}");
        assert!(text.contains("after it 2") && !text.contains("after it 3"), "{text}");
        assert!(!dir.path().join(OLD_FILE).exists(), "one run is one report");
        assert_eq!(shorten("가나다", 4), "가\n(cut here, 6 bytes more)");
        assert_eq!(shorten("가나다", 9), "가나다");
    }

    #[test]
    fn a_folder_that_cannot_be_used_does_not_change_how_the_run_ends() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("taken"), "a file").unwrap();
        let told = run("panic", &dir.path().join("taken").join(FILE));
        assert!(told.contains("lost window") && told.contains("was not written") && !told.contains("Crash report:"), "{told}");
        assert!(install(Place::Game("no/good".to_string()), "1").is_err());
    }

    #[test]
    fn the_time_is_a_date() {
        for (seconds, date) in [
            (0, "1970-01-01 00:00:00 UTC"),
            (951_782_400, "2000-02-29 00:00:00 UTC"),
            (1_798_496_283, "2026-12-28 22:18:03 UTC"),
            (1_798_761_599, "2026-12-31 23:59:59 UTC"),
            (4_107_542_400, "2100-03-01 00:00:00 UTC"),
        ] {
            assert_eq!(utc(seconds), date);
        }
    }
}
