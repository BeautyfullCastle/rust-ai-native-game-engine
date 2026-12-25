//! Staged files and their publication by one atomic replace.
use super::{error, FILE_FLAG_OPEN_REPARSE_POINT};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

const STAGE_ATTEMPTS: usize = 64;
static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

/// A uniquely named file next to its destination. Dropping it removes the file
/// unless it was published.
pub(crate) struct Stage<'a> {
    directory: &'a Path,
    name: String,
    noun: &'static str,
    file: Option<File>,
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        self.file = None;
        let _ = fs::remove_file(self.directory.join(&self.name));
    }
}

impl<'a> Stage<'a> {
    pub(crate) fn create(directory: &'a Path, noun: &'static str) -> Result<Self, String> {
        for _ in 0..STAGE_ATTEMPTS {
            let counter = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let name = format!(".{noun}-stage-{}-{counter}", std::process::id());
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(directory.join(&name))
            {
                Ok(file) => {
                    return Ok(Self {
                        directory,
                        name,
                        noun,
                        file: Some(file),
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(error(e)),
            }
        }
        Err(format!("could not allocate a unique {noun} stage"))
    }

    pub(crate) fn write_and_sync(
        &mut self,
        bytes: &[u8],
        checkpoint_sync: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let noun = self.noun;
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| format!("{noun} stage is closed"))?;
        file.write_all(bytes).map_err(error)?;
        checkpoint_sync()?;
        file.sync_all().map_err(error)
    }

    /// Moves the staged file over `name`. `MOVEFILE_WRITE_THROUGH` returns only after
    /// the move is on disk, which stands in for the directory sync of other systems.
    pub(crate) fn publish(&mut self, name: &str) -> Result<(), String> {
        // The stage handle must be closed before its file can be moved.
        self.file = None;
        let from = wide(&self.directory.join(&self.name), self.noun)?;
        let to = wide(&self.directory.join(name), self.noun)?;
        // SAFETY: both buffers are NUL terminated UTF-16 and live for the call.
        let moved = unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved == 0 {
            return Err(error(std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

fn wide(path: &Path, noun: &str) -> Result<Vec<u16>, String> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(format!("{noun} path contains a NUL"));
    }
    wide.push(0);
    Ok(wide)
}
