//! "Show in File Explorer". The program is started directly, never through a shell.

use std::io;
use std::path::Path;

/// Whether this system has File Explorer.
pub(crate) const CAN_REVEAL: bool = cfg!(windows);

#[cfg(windows)]
pub(super) fn explorer_command(path: &Path) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new("explorer.exe");
    // Explorer splits at commas unless the path is quoted, and `arg` quotes only
    // for spaces. A Windows path cannot hold a quote.
    let mut quoted = std::ffi::OsString::from("\"");
    quoted.push(path);
    quoted.push("\"");
    command.raw_arg("/select,").raw_arg(quoted);
    command
}

/// Opens the folder of `path` with the file selected.
#[cfg(windows)]
pub(crate) fn reveal_in_explorer(path: &Path) -> io::Result<()> {
    explorer_command(path).spawn().map(drop)
}

/// Not offered off Windows: the button is hidden there.
#[cfg(not(windows))]
pub(crate) fn reveal_in_explorer(_path: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
