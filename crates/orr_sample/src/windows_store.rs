//! Guarded file primitives shared by the Windows stores. Windows has no directory
//! descriptors, so every step re-opens by path and compares the file identity
//! (volume serial and file index). `noun` names the stored data in messages.
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
};

mod lock;
mod stage;
pub(crate) use lock::{lock, read_lock, ReadLock};
pub(crate) use stage::Stage;

pub(crate) const FILE_ATTRIBUTE_READONLY: u32 = 0x0001;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const SHARE_EVERYTHING: u32 = 7;
const MAX_PATH_COMPONENTS: usize = 128;
const MAX_PATH_BYTES: usize = 4096;
const MAX_COMPONENT_BYTES: usize = 255;

fn error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// What one open handle says about its file. Two stats of the same file have the
/// same `volume` and `index`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stat {
    pub(crate) volume: u32,
    pub(crate) index: u64,
    pub(crate) links: u32,
    pub(crate) size: u64,
    pub(crate) attributes: u32,
    written: u64,
    created: u64,
}

pub(crate) fn stat_file(file: &File) -> Result<Stat, String> {
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle belongs to `file`, which outlives the call, and `info` is writable.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let wide = |low: u32, high: u32| (u64::from(high) << 32) | u64::from(low);
    Ok(Stat {
        volume: info.dwVolumeSerialNumber,
        index: wide(info.nFileIndexLow, info.nFileIndexHigh),
        links: info.nNumberOfLinks,
        size: wide(info.nFileSizeLow, info.nFileSizeHigh),
        attributes: info.dwFileAttributes,
        written: wide(
            info.ftLastWriteTime.dwLowDateTime,
            info.ftLastWriteTime.dwHighDateTime,
        ),
        created: wide(
            info.ftCreationTime.dwLowDateTime,
            info.ftCreationTime.dwHighDateTime,
        ),
    })
}

pub(crate) fn same_file(a: &Stat, b: &Stat) -> bool {
    a.volume == b.volume && a.index == b.index
}

pub(crate) fn same_identity(a: Option<&Stat>, b: Option<&Stat>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Opens the object itself (not what a link points to) only to ask about it.
fn open_for_stat(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .access_mode(0)
        .share_mode(SHARE_EVERYTHING)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub(crate) fn stat_directory(path: &Path, noun: &str) -> Result<Stat, String> {
    let stat = stat_file(&open_for_stat(path).map_err(error)?)?;
    if stat.attributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || stat.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(format!("{noun} directory must be a plain directory"));
    }
    Ok(stat)
}

pub(crate) fn stat_regular(directory: &Path, name: &str) -> Result<Option<Stat>, String> {
    let file = match open_for_stat(&directory.join(name)) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(error(e)),
    };
    let stat = stat_file(&file)?;
    if stat.attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || stat.links != 1
    {
        return Err(format!(
            "{name} must be a regular file without links or reparse points"
        ));
    }
    Ok(Some(stat))
}

/// An absolute disk path without relative, ambiguous or stream components.
pub(crate) fn validate_disk_directory(path: &Path, noun: &str) -> Result<(), String> {
    let mut components = path.components();
    let disk = matches!(
        components.next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) && matches!(components.next(), Some(Component::RootDir));
    if !disk || path.file_name().is_none() {
        return Err(format!(
            "{noun} directory must be an absolute non-root disk path"
        ));
    }
    if path.components().count() > MAX_PATH_COMPONENTS
        || path.as_os_str().as_encoded_bytes().len() > MAX_PATH_BYTES
    {
        return Err(format!("{noun} directory path exceeds bounds"));
    }
    let text = path
        .to_str()
        .ok_or_else(|| format!("{noun} directory must be Unicode on Windows"))?;
    let relative = path
        .components()
        .any(|part| matches!(part, Component::ParentDir | Component::CurDir));
    if relative || has_unsafe_name(text) {
        return Err(format!(
            "{noun} directory contains an unsafe path component"
        ));
    }
    Ok(())
}

fn has_unsafe_name(text: &str) -> bool {
    let text = text.strip_prefix(r"\\?\").unwrap_or(text);
    let mut parts = text.split(['\\', '/']);
    // The drive prefix is the first part and may contain the only colon.
    let _drive = parts.next();
    parts.any(|part| {
        part == "."
            || part == ".."
            || part.len() > MAX_COMPONENT_BYTES
            || part.contains([':', '\0', '<', '>', '"', '|', '?', '*'])
            || part.ends_with(['.', ' '])
    })
}

/// Every existing component must be a plain directory. Missing ones are created
/// only when `create` is set (commit time). Nothing is created for a read.
pub(crate) fn open_plain_directory(
    path: &Path,
    create: bool,
    noun: &str,
) -> Result<Option<PathBuf>, String> {
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        if !matches!(part, Component::Normal(_)) {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !create => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => create_one(&current)?,
            Err(e) => return Err(format!("unsafe or unavailable {noun} directory: {e}")),
        }
        require_plain(&current, noun)?;
    }
    Ok(Some(current))
}

fn create_one(path: &Path) -> Result<(), String> {
    match fs::create_dir(path) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(error(e)),
        _ => Ok(()),
    }
}

fn require_plain(path: &Path, noun: &str) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|e| format!("unsafe or unavailable {noun} directory: {e}"))?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(format!(
            "unsafe or unavailable {noun} directory: not a plain directory"
        ));
    }
    Ok(())
}

pub(crate) enum Bounded {
    Missing,
    TooLarge,
    Bytes(Vec<u8>),
}

/// Reads at most `max` bytes of one regular file and notices a change during the read.
pub(crate) fn read_bounded(directory: &Path, name: &str, max: usize) -> Result<Bounded, String> {
    let Some(before) = stat_regular(directory, name)? else {
        return Ok(Bounded::Missing);
    };
    if before.size > max as u64 {
        return Ok(Bounded::TooLarge);
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(SHARE_EVERYTHING)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(directory.join(name))
        .map_err(error)?;
    let opened = stat_file(&file)?;
    if !same_file(&before, &opened) || opened.links != 1 {
        return Err(format!("{name} changed while opening"));
    }
    read_unchanged(&file, &before, name, max)
}

fn read_unchanged(file: &File, before: &Stat, name: &str, max: usize) -> Result<Bounded, String> {
    let mut bytes = Vec::new();
    file.take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() > max {
        return Ok(Bounded::TooLarge);
    }
    let after = stat_file(file)?;
    if before.size != after.size || before.written != after.written {
        return Err(format!("{name} changed while reading"));
    }
    Ok(Bounded::Bytes(bytes))
}
