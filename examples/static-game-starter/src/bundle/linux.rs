//! Linux side of the starter bundle: descriptor flags, modes, renameat2 and process groups.
use super::*;
#[path = "linux_process.rs"]
mod process_group;
use process_group::*;
pub(super) use process_group::run_bounded;
use std::{
    fs::OpenOptions,
    io::Write,
    os::{
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
};

pub const TARGET: &str = "x86_64-unknown-linux-gnu";
pub(super) const BINARY: &str = "bin/standalone";
pub(super) const LAUNCHER_NAME: &str = "run-game";
pub(super) const EXECUTABLE_MODE: u32 = 0o755;
pub(super) const DATA_MODE: u32 = 0o644;
pub(super) const REQUIREMENTS: &str = "Linux x86-64 glibc, system ELF loader, display server and compatible Vulkan/graphics driver; not a fully static executable or universal Linux bundle";
/// Only these explicit external evidence paths can be forwarded. The delivered
/// scene and statically selected game cannot be overridden, even with `--`.
pub const LAUNCHER: &str = r#"#!/bin/sh
set -eu
record= replay= observe=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --record|--replay|--observe)
            key=$1
            [ "$#" -ge 2 ] || { echo 'missing evidence path' >&2; exit 2; }
            case "$2" in /*) ;; *) echo 'evidence path must be absolute' >&2; exit 2;; esac
            case "$key" in
                --record) [ -z "$record$replay" ] || exit 2; record=$2;;
                --replay) [ -z "$record$replay" ] || exit 2; replay=$2;;
                --observe) [ -z "$observe" ] || exit 2; observe=$2;;
            esac
            shift 2;;
        *) echo 'unsupported launcher argument' >&2; exit 2;;
    esac
done
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
set -- --scene "$root/scene/game.scene.yaml"
[ -z "$record" ] || set -- "$@" --record "$record"
[ -z "$replay" ] || set -- "$@" --replay "$replay"
[ -z "$observe" ] || set -- "$@" --observe "$observe"
exec "$root/bin/standalone" "$@"
"#;

pub(super) fn query_command(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C");
    command
}

pub(super) fn admit_runtime(binary: &Snapshot) -> Result<(), String> {
    if binary.identity.mode & 0o111 == 0 || binary.identity.mode & 0o7022 != 0 {
        return Err("runtime requires executable mode without special or shared-write bits".into());
    }
    validate_elf(&binary.bytes)
}

// No check-then-replacing rename and no unsupported-filesystem fallback.
pub(super) fn publish(stage: &Path, output: &Path) -> Result<(), String> {
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        stage,
        rustix::fs::CWD,
        output,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(|e| format!("atomic no-replace publication failed: {e}"))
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
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_err(error)?.join(path)
    };
    let mut current = PathBuf::new();
    let mut parts = absolute.components().peekable();
    while let Some(part) = parts.next() {
        if matches!(part, Component::ParentDir) {
            return Err("parent traversal rejected".into());
        }
        current.push(part);
        let meta = fs::symlink_metadata(&current).map_err(error)?;
        if meta.file_type().is_symlink()
            || if directory || parts.peek().is_some() {
                !meta.is_dir()
            } else {
                !meta.is_file()
            }
        {
            return Err("requires regular link-free paths".into());
        }
    }
    Ok(current)
}
pub(super) fn output_path(path: &Path) -> Result<PathBuf, String> {
    let leaf = path
        .file_name()
        .ok_or("output needs a final directory name")?;
    if path.components().any(|p| matches!(p, Component::ParentDir)) {
        return Err("output traversal rejected".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let output = check_path(parent, true)?.join(leaf);
    if output.as_os_str().len() > 4096
        || output
            .to_str()
            .is_none_or(|s| s.chars().any(char::is_control))
    {
        return Err("invalid output path".into());
    }
    match fs::symlink_metadata(&output) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(output),
        Ok(_) => Err("output already exists".into()),
        Err(e) => Err(error(e)),
    }
}
#[derive(Debug, PartialEq, Eq)]
struct FileIdentity {
    dev: u64,
    ino: u64,
    len: u64,
    mode: u32,
    mtime: (i64, i64),
    ctime: (i64, i64),
    links: u64,
}
impl FileIdentity {
    fn of(m: &fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            len: m.len(),
            mode: m.mode(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
            links: m.nlink(),
        }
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
        self.identity.mode & 0o7777
    }
    pub(super) fn read(path: &Path, limit: u64) -> Result<Self, String> {
        let path = check_path(path, false)?;
        let before = fs::symlink_metadata(&path).map_err(error)?;
        if before.nlink() != 1 || before.len() > limit {
            return Err("input must be single-link and within byte limit".into());
        }
        // NONBLOCK prevents a raced FIFO from hanging; NOFOLLOW rejects a raced final symlink.
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(
                (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
            )
            .open(&path)
            .map_err(error)?;
        if !file.metadata().map_err(error)?.is_file()
            || FileIdentity::of(&file.metadata().map_err(error)?) != FileIdentity::of(&before)
        {
            return Err("input changed while opening".into());
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        check_path(&path, false)?;
        let identity = FileIdentity::of(&before);
        if bytes.len() as u64 != identity.len
            || bytes.len() as u64 > limit
            || identity != FileIdentity::of(&file.metadata().map_err(error)?)
            || identity != FileIdentity::of(&fs::symlink_metadata(&path).map_err(error)?)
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
fn validate_elf(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 64
        || &bytes[..7] != b"\x7fELF\x02\x01\x01"
        || !matches!(u16::from_le_bytes([bytes[16], bytes[17]]), 2 | 3)
        || u16::from_le_bytes([bytes[18], bytes[19]]) != 62
        || u16::from_le_bytes([bytes[52], bytes[53]]) != 64
    {
        return Err("runtime must be little-endian x86-64 ELF64 executable".into());
    }
    Ok(())
}
pub(super) fn write_new(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(error)?;
    file.write_all(bytes).map_err(error)?;
    file.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(error)?;
    file.sync_all().map_err(error)
}
#[cfg(test)]
#[path = "linux_tests.rs"]
mod tests;
