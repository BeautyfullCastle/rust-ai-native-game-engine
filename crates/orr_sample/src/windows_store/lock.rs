//! Locking by share mode of one stable lock file.
use super::*;

const FILE_SHARE_READ: u32 = 1;
const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_LOCK_VIOLATION: i32 = 33;

pub(crate) enum ReadLock {
    Missing,
    Held(File),
    Busy,
}

fn is_lock_conflict(e: &std::io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
    )
}

/// Read access that allows only other readers: a writer, which needs write access
/// and no sharing, cannot open the lock file while this handle is open.
pub(crate) fn read_lock(directory: &Path, lock_name: &str, noun: &str) -> Result<ReadLock, String> {
    let Some(before) = stat_regular(directory, lock_name)? else {
        return Ok(ReadLock::Missing);
    };
    let file = match OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(directory.join(lock_name))
    {
        Ok(file) => file,
        Err(e) if is_lock_conflict(&e) => return Ok(ReadLock::Busy),
        Err(e) => return Err(format!("{noun} read locking is unavailable: {e}")),
    };
    let opened = stat_file(&file)?;
    let named = stat_regular(directory, lock_name)?
        .ok_or_else(|| format!("{noun} lock disappeared while opening for load"))?;
    if !same_file(&before, &opened) || !same_file(&named, &opened) {
        return Err(format!("{noun} lock changed while opening for load"));
    }
    Ok(ReadLock::Held(file))
}

/// The exclusive, nonblocking writer lock: open for writing with no sharing at all.
/// The lock file is never removed or replaced, including on failure.
pub(crate) fn lock(directory: &Path, lock_name: &str, noun: &str) -> Result<File, String> {
    let old = stat_regular(directory, lock_name)?;
    if old
        .as_ref()
        .is_some_and(|stat| stat.attributes & FILE_ATTRIBUTE_READONLY != 0)
    {
        return Err(format!("{noun} lock is read-only"));
    }
    let file = open_exclusive(&directory.join(lock_name), old.is_some())
        .map_err(|e| format!("{noun} are locked or locking is unavailable: {e}"))?;
    let Some(named) = stat_regular(directory, lock_name)? else {
        return Err(format!("{noun} lock disappeared"));
    };
    if !same_file(&named, &stat_file(&file)?) {
        return Err(format!("{noun} lock changed while opening"));
    }
    Ok(file)
}

fn open_exclusive(path: &Path, exists: bool) -> std::io::Result<File> {
    let options = || {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        options
    };
    if exists {
        return options().open(path);
    }
    match options().create_new(true).open(path) {
        // Another cooperating writer may have created the stable lock.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => options().open(path),
        other => other,
    }
}
