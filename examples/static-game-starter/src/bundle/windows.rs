//! Windows side of the starter bundle. File modes are recorded as 0: no POSIX bits are asserted.
use super::*;
use std::{
    fs::{Metadata, OpenOptions},
    io::Write,
    os::windows::fs::MetadataExt,
};

// The runner, PE admission and no-replace move are the ones the Windows project export uses.
#[path = "../../../../crates/orr_sample/src/windows_export/pe.rs"]
mod pe;
// `open_read` there is used by the project export only.
#[allow(dead_code)]
#[path = "../../../../crates/orr_sample/src/windows_room/platform.rs"]
mod files;
#[path = "../../../../crates/orr_sample/src/windows_export/process.rs"]
mod process;
pub(super) use process::run_bounded;

pub const TARGET: &str = "x86_64-pc-windows-msvc";
/// Forwards no arguments: batch cannot filter them safely. Run the executable for evidence paths.
pub const LAUNCHER: &str = "@echo off\r\nsetlocal DisableDelayedExpansion\r\nif not \"%~1\"==\"\" (\r\n    echo unsupported launcher argument 1>&2\r\n    exit /b 2\r\n)\r\n\"%~dp0bin\\standalone.exe\" --scene \"%~dp0scene\\game.scene.yaml\"\r\nexit /b %ERRORLEVEL%\r\n";
pub(super) const BINARY: &str = "bin/standalone.exe";
pub(super) const LAUNCHER_NAME: &str = "run-game.cmd";
pub(super) const EXECUTABLE_MODE: u32 = 0;
pub(super) const DATA_MODE: u32 = 0;
pub(super) const REQUIREMENTS: &str = "Windows x86-64 with a compatible Direct3D 12 or Vulkan graphics driver; a runtime built without +crt-static also needs the Microsoft Visual C++ Redistributable (VCRUNTIME140.dll)";

pub(super) fn query_command(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command.env_clear();
    for name in ["SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

pub(super) fn admit_runtime(binary: &Snapshot) -> Result<(), String> {
    pe::validate_pe(&binary.bytes)?;
    // The import table names the DLL only when the C runtime was linked dynamically.
    let needle = b"VCRUNTIME140.dll";
    if binary.bytes.windows(needle.len()).any(|w| w == needle) {
        eprintln!("warning: this runtime needs VCRUNTIME140.dll, which a plain Windows may not have; rebuild it with RUSTFLAGS=\"-C target-feature=+crt-static\"");
    }
    Ok(())
}

pub(super) fn publish(stage: &Path, output: &Path) -> Result<(), String> {
    files::publish(stage, output)
}

pub(super) fn check_path(path: &Path, directory: bool) -> Result<PathBuf, String> {
    let text = path.to_str().ok_or("path must be UTF-8")?;
    if text.is_empty()
        || text.len() > 4096
        || text.chars().any(char::is_control)
        || path.components().count() > 64
    {
        return Err("invalid or excessive filesystem path".into());
    }
    // `absolute` would silently fold `..` away, so it is refused first.
    if path.components().any(|p| matches!(p, Component::ParentDir)) {
        return Err("parent traversal rejected".into());
    }
    let absolute = std::path::absolute(path).map_err(error)?;
    let mut current = PathBuf::new();
    let mut parts = absolute.components().peekable();
    while let Some(part) = parts.next() {
        current.push(part);
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        let meta = fs::symlink_metadata(&current).map_err(error)?;
        let as_folder = directory || parts.peek().is_some();
        if (as_folder && !files::is_directory(&meta)) || (!as_folder && !files::is_regular(&meta)) {
            return Err("requires regular link-free paths".into());
        }
    }
    fs::canonicalize(&current).map_err(error)
}

pub(super) fn output_path(path: &Path) -> Result<PathBuf, String> {
    let text = path.to_str().ok_or("output path must be Unicode")?;
    if path.components().any(|p| matches!(p, Component::ParentDir)) {
        return Err("output traversal rejected".into());
    }
    // Win32 drops trailing dots and spaces, which would publish under another name.
    if text.ends_with(['.', ' ']) {
        return Err("output name must not end with a dot or space".into());
    }
    files::destination(&std::path::absolute(path).map_err(error)?)
}

pub(super) fn write_new(path: &Path, bytes: &[u8], _mode: u32) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(error)?;
    file.write_all(bytes).map_err(error)?;
    file.sync_all().map_err(error)
}

#[derive(Debug, PartialEq, Eq)]
struct FileIdentity {
    id: orr_fsid::FileId,
    len: u64,
    created: u64,
    written: u64,
}
impl FileIdentity {
    fn of(file: &fs::File, m: &Metadata) -> Result<Self, String> {
        if orr_fsid::link_count(file).map_err(error)? != 1 {
            return Err("input must be single-link and within byte limit".into());
        }
        Ok(Self {
            id: orr_fsid::file_id(file).map_err(error)?,
            len: m.len(),
            created: m.creation_time(),
            written: m.last_write_time(),
        })
    }
}
pub(super) struct Snapshot {
    pub(super) path: PathBuf,
    pub(super) bytes: Vec<u8>,
    pub(super) digest: String,
    identity: FileIdentity,
    limit: u64,
}
impl Snapshot {
    pub(super) fn mode(&self) -> u32 {
        0
    }
    pub(super) fn read(path: &Path, limit: u64) -> Result<Self, String> {
        let path = check_path(path, false)?;
        let mut file = orr_fsid::open_file(&path).map_err(error)?;
        let identity = FileIdentity::of(&file, &file.metadata().map_err(error)?)?;
        if identity.len > limit {
            return Err("input must be single-link and within byte limit".into());
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        check_path(&path, false)?;
        if bytes.len() as u64 != identity.len
            || identity != FileIdentity::of(&file, &file.metadata().map_err(error)?)?
            || !orr_fsid::same_file(&path, &file).map_err(error)?
        {
            return Err("input changed while reading".into());
        }
        Ok(Self {
            path,
            digest: hash(&bytes),
            bytes,
            identity,
            limit,
        })
    }
    pub(super) fn recheck(&self) -> Result<(), String> {
        let now = Self::read(&self.path, self.limit)?;
        if now.identity != self.identity || now.digest != self.digest {
            return Err("source changed before publication".into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
