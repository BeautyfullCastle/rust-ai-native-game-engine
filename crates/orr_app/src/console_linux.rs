//! A Linux game started from a file manager has no terminal, so its text goes to the journal or nowhere.
//! Then a failure is also shown in a dialog of the desktop. With a terminal, a pipe or a file nothing changes.

use std::ffi::OsStr;
use std::fs;
use std::io::IsTerminal;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// True when no one would read what is written to stderr.
fn unheard() -> bool {
    if std::io::stdin().is_terminal() || std::io::stdout().is_terminal() || std::io::stderr().is_terminal() {
        return false;
    }
    // Std opens /dev/null in place of a closed stderr.
    let stderr = Path::new("/proc/self/fd/2");
    let Ok(meta) = fs::metadata(stderr) else { return false };
    let null = fs::metadata("/dev/null").is_ok_and(|null| meta.file_type().is_char_device() && null.rdev() == meta.rdev());
    // The journal is a socket; older desktops collect the text of all their programs in this file.
    let session_log = fs::read_link(stderr).is_ok_and(|path| path.file_name() == Some(OsStr::new(".xsession-errors")));
    null || meta.file_type().is_socket() || session_log
}

/// Call before the window opens.
pub(crate) fn attach() {
    if unheard() {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            print(info);
            show(&format!("{info}{}", crate::crash::note()));
        }));
    }
}

/// Shows the reason a run failed when it would be lost.
pub(crate) fn report(reason: &str) {
    if unheard() {
        show(reason);
    }
}

/// Opens the first dialog program that is installed and does not wait for it, so a run that nobody watches ends.
fn show(text: &str) {
    static SHOWN: AtomicBool = AtomicBool::new(false);
    let scripted = std::env::args_os().any(|arg| arg == "--screenshot" || arg == "--ticks");
    if scripted || SHOWN.swap(true, Ordering::Relaxed) {
        return;
    }
    let program = std::env::current_exe().ok().and_then(|exe| exe.file_name().map(|name| name.to_string_lossy().into_owned()));
    let title = program.unwrap_or_else(|| "game".to_string());
    let dialogs: [(&str, &[&str]); 3] = [
        ("zenity", &["--error", "--no-markup", "--title", &title, "--text", text]),
        ("kdialog", &["--title", &title, "--error", text]),
        ("notify-send", &["--", &title, text]),
    ];
    for (dialog, args) in dialogs {
        let started = Command::new(dialog).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if started.is_ok() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    /// The failing game of the tests below, which run it as a child process.
    #[test]
    fn child() {
        match std::env::var("ORR_CONSOLE_CHILD").as_deref() {
            Ok("error") => {
                attach();
                report("no <level> & no window");
                report("a second reason");
            }
            Ok("panic") => {
                attach();
                panic!("lost window");
            }
            _ => {}
        }
    }

    /// Runs the child with stand-ins for `installed` dialogs; returns what the opened one was given.
    fn dialog(how: &str, installed: &[&str], stderr: Stdio, more: &[&str]) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        let shown = dir.path().join("shown");
        for name in installed {
            // A link, because a file that was just written cannot be run while another test forks.
            symlink(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/assets/dialog.sh"), dir.path().join(name)).unwrap();
        }
        let mut child = Command::new(std::env::current_exe().unwrap());
        // The harness takes what follows `--skip` as a name, so a flag of the game can stand there.
        child.args(["--exact", "console::tests::child", "--nocapture"]).args(more.iter().flat_map(|flag| ["--skip", flag]));
        child.env("ORR_CONSOLE_CHILD", how).env("PATH", dir.path()).env("SHOWN", &shown);
        let status = child.stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr).status().unwrap();
        assert_eq!(status.success(), how == "error", "{status}");
        // The dialog outlives the game, so give it time; without one there is nothing to wait for.
        let end = Instant::now() + Duration::from_secs(if installed.is_empty() { 0 } else { 2 });
        while !shown.exists() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        fs::read_to_string(shown).ok()
    }

    #[test]
    fn a_failure_no_one_would_read_opens_one_dialog() {
        let shown = dialog("error", &["zenity", "kdialog"], Stdio::null(), &[]).expect("a dialog");
        assert!(shown.starts_with("zenity|--error|--no-markup|--title|"), "{shown}");
        assert!(shown.ends_with("|--text|no <level> & no window|"), "{shown}");
        let journal = UnixStream::pair().unwrap();
        let shown = dialog("error", &["kdialog"], std::os::fd::OwnedFd::from(journal.0).into(), &[]).expect("a dialog");
        assert!(shown.starts_with("kdialog|"), "{shown}");
        let shown = dialog("panic", &["notify-send"], Stdio::null(), &[]).expect("a dialog");
        assert!(shown.starts_with("notify-send|--|") && shown.contains("lost window"), "{shown}");
    }

    #[test]
    fn a_failure_someone_reads_opens_no_dialog() {
        let dir = tempfile::tempdir().unwrap();
        let log = File::create(dir.path().join("log")).unwrap();
        assert_eq!(dialog("error", &["zenity"], log.into(), &[]), None);
        assert_eq!(dialog("error", &["zenity"], Stdio::null(), &["--screenshot"]), None);
        let session = File::create(dir.path().join(".xsession-errors")).unwrap();
        assert!(dialog("error", &["zenity"], session.into(), &[]).is_some());
        // No dialog program at all is not another failure.
        assert_eq!(dialog("error", &[], Stdio::null(), &[]), None);
    }
}
