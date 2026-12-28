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

use std::backtrace::Backtrace;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::player_file::{Place, PlayerFile};
use crate::save::SaveError;

const FILE: &str = "crash.txt";
/// The report of an earlier run, which a new one does not replace at once.
const OLD_FILE: &str = "crash-old.txt";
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
    text: String,
    failures: usize,
    /// The file has the text.
    kept: bool,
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
    let text = format!("orrery-crash 1\n{game}\nengine {engine}\nsystem {} {}\n", std::env::consts::OS, std::env::consts::ARCH);
    let reporter = Reporter { file, start: Instant::now(), written: Mutex::new(Written { text, ..Written::default() }) };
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

/// Where the report is, to put after the reason that the player sees; empty without one.
pub(crate) fn note() -> String {
    match REPORTER.get() {
        Some(reporter) if reporter.written.lock().unwrap_or_else(PoisonError::into_inner).kept => {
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
    let mut written = reporter.written.lock().unwrap_or_else(PoisonError::into_inner);
    if written.failures == MAX_FAILURES {
        return;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs());
    let after = reporter.start.elapsed().as_secs_f32();
    let text = shorten(text.trim_end(), MAX_FAILURE_BYTES);
    written.text += &format!("\n{title}, {}, {after:.1} s after the start\n{text}\n", utc(now));
    written.failures += 1;
    if !written.kept {
        let path = reporter.file.path();
        let _ = std::fs::rename(path, old_file(path.to_path_buf()));
    }
    match reporter.file.write(&written.text) {
        Ok(()) => written.kept = true,
        Err(error) => say(&format!("the crash report was not written to {}: {error}", reporter.file.path().display())),
    }
}

fn old_file(path: PathBuf) -> PathBuf {
    path.with_file_name(OLD_FILE)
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
