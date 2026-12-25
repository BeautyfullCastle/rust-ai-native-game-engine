//! Directory-pinned primitives shared by offline authoring callers.
//! Callers own path policy and must pass already validated absolute directory paths.
//! Trusted stable ancestry is required; this module does not establish a sandbox.

pub(crate) fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[cfg(target_os = "linux")]
pub(crate) use linux::*;
#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(target_os = "linux")]
mod linux {
    use super::error;
    use rustix::fs::{self as unix, AtFlags, Mode, OFlags};
    use std::{
        fs::{self, File},
        io::Read,
        os::unix::fs::MetadataExt,
        path::{Component, Path},
    };

    pub(crate) const DIR_FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    pub(crate) type Directory = File;

    // Publisher operations on a pinned directory, one set per platform.
    #[cfg(feature = "model-authoring")]
    mod publishing {
        use super::*;
        use rustix::fs::RenameFlags;
        use std::{ffi::OsStr, io::Write};

        pub(crate) fn absent(parent: &File, name: &OsStr) -> Result<(), String> {
            match unix::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
                Err(rustix::io::Errno::NOENT) => Ok(()),
                Ok(_) => Err("output already exists; choose a new directory".into()),
                Err(e) => Err(error(e)),
            }
        }
        /// `false` means the name is already taken.
        pub(crate) fn create_private_dir(parent: &File, name: &str) -> Result<bool, String> {
            match unix::mkdirat(parent, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                Ok(()) => Ok(true),
                Err(rustix::io::Errno::EXIST) => Ok(false),
                Err(e) => Err(error(e)),
            }
        }
        pub(crate) fn open_child(parent: &File, name: &str) -> Result<File, String> {
            unix::openat(parent, name, DIR_FLAGS, Mode::empty())
                .map(File::from)
                .map_err(error)
        }
        pub(crate) fn same_directory(a: &File, b: &File) -> Result<bool, String> {
            Ok(same(
                &a.metadata().map_err(error)?,
                &b.metadata().map_err(error)?,
            ))
        }
        pub(crate) fn write_new(directory: &File, name: &str, bytes: &[u8]) -> Result<(), String> {
            let mut file = File::from(
                unix::openat(
                    directory,
                    name,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::ROTH,
                )
                .map_err(error)?,
            );
            file.write_all(bytes).map_err(error)?;
            file.sync_all().map_err(error)
        }
        pub(crate) fn sync_file(directory: &File, name: &str) -> Result<(), String> {
            File::from(
                unix::openat(
                    directory,
                    name,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(error)?,
            )
            .sync_all()
            .map_err(error)
        }
        pub(crate) fn sync_directory(directory: &File) -> Result<(), String> {
            directory.sync_all().map_err(error)
        }
        pub(crate) fn remove_file_if_present(directory: &File, name: &str) -> Result<(), String> {
            match unix::unlinkat(directory, name, AtFlags::empty()) {
                Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
                Err(e) => Err(error(e)),
            }
        }
        pub(crate) fn remove_child_dir(parent: &File, name: &str) -> Result<(), String> {
            unix::unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(error)
        }
        pub(crate) fn rename_no_replace(
            parent: &File,
            from: &str,
            to: &OsStr,
        ) -> Result<(), String> {
            unix::renameat_with(parent, from, parent, to, RenameFlags::NOREPLACE).map_err(error)
        }
    }
    #[cfg(feature = "model-authoring")]
    pub(crate) use publishing::*;

    pub(crate) fn directory(path: &Path) -> Result<File, String> {
        let mut fd = File::open("/").map_err(error)?;
        for part in path.components() {
            match part {
                Component::RootDir => {}
                Component::Normal(name) => {
                    fd = File::from(
                        unix::openat(&fd, name, DIR_FLAGS, Mode::empty()).map_err(error)?,
                    );
                }
                Component::CurDir => {}
                _ => return Err("unsafe directory component".into()),
            }
        }
        Ok(fd)
    }

    pub(crate) fn same(a: &fs::Metadata, b: &fs::Metadata) -> bool {
        a.dev() == b.dev() && a.ino() == b.ino()
    }

    pub(crate) fn same_snapshot(a: &fs::Metadata, b: &fs::Metadata) -> bool {
        same(a, b)
            && a.len() == b.len()
            && a.mtime() == b.mtime()
            && a.mtime_nsec() == b.mtime_nsec()
            && a.ctime() == b.ctime()
            && a.ctime_nsec() == b.ctime_nsec()
    }

    pub(crate) fn recheck_directory(path: &Path, fd: &File) -> Result<(), String> {
        let current = directory(path)?;
        if !same(
            &current.metadata().map_err(error)?,
            &fd.metadata().map_err(error)?,
        ) {
            return Err("directory identity changed".into());
        }
        Ok(())
    }

    pub(crate) fn read_at(
        parent: &File,
        name: &std::ffi::OsStr,
        max: usize,
    ) -> Result<Vec<u8>, String> {
        let mut file = File::from(
            unix::openat(
                parent,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(error)?,
        );
        let before = file.metadata().map_err(error)?;
        if !before.is_file() || before.len() > max as u64 {
            return Err("input must be a bounded regular file".into());
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(max as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        let after = file.metadata().map_err(error)?;
        let current = unix::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(error)?;
        if bytes.len() > max
            || bytes.len() as u64 != before.len()
            || !same_snapshot(&before, &after)
            || current.st_dev != after.dev()
            || current.st_ino != after.ino()
        {
            return Err("input changed during bounded snapshot".into());
        }
        Ok(bytes)
    }
}

#[cfg(windows)]
mod windows {
    use super::error;
    use std::{
        ffi::OsStr,
        fs::{self, File, OpenOptions},
        io::{self, Read, Write},
        os::windows::{ffi::OsStrExt, fs::MetadataExt},
        path::{Path, PathBuf},
    };
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};

    /// A folder handle plus the path it was opened by; children are addressed by path.
    pub(crate) struct Directory {
        path: PathBuf,
        file: File,
    }

    pub(crate) fn directory(path: &Path) -> Result<Directory, String> {
        orr_fsid::check_real_folders(path).map_err(error)?;
        Ok(Directory {
            path: path.to_owned(),
            file: orr_fsid::open_directory(path).map_err(error)?,
        })
    }

    pub(crate) fn recheck_directory(path: &Path, pinned: &Directory) -> Result<(), String> {
        orr_fsid::check_real_folders(path).map_err(error)?;
        if !orr_fsid::same_directory(path, &pinned.file).map_err(error)? {
            return Err("directory identity changed".into());
        }
        Ok(())
    }

    pub(crate) fn read_at(parent: &Directory, name: &OsStr, max: usize) -> Result<Vec<u8>, String> {
        let path = parent.path.join(name);
        let mut file = orr_fsid::open_file(&path).map_err(error)?;
        let before = file.metadata().map_err(error)?;
        if before.len() > max as u64 {
            return Err("input must be a bounded regular file".into());
        }
        let mut bytes = Vec::new();
        (&mut file)
            .take(max as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        let after = file.metadata().map_err(error)?;
        if bytes.len() > max
            || bytes.len() as u64 != before.len()
            || after.len() != before.len()
            || after.last_write_time() != before.last_write_time()
            || after.creation_time() != before.creation_time()
            || !orr_fsid::same_file(&path, &file).map_err(error)?
        {
            return Err("input changed during bounded snapshot".into());
        }
        Ok(bytes)
    }

    pub(crate) fn absent(parent: &Directory, name: &OsStr) -> Result<(), String> {
        match fs::symlink_metadata(parent.path.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Ok(_) => Err("output already exists; choose a new directory".into()),
            Err(e) => Err(error(e)),
        }
    }

    /// `false` means the name is already taken. The folder inherits the parent's ACL.
    pub(crate) fn create_private_dir(parent: &Directory, name: &str) -> Result<bool, String> {
        match fs::create_dir(parent.path.join(name)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(error(e)),
        }
    }

    pub(crate) fn open_child(parent: &Directory, name: &str) -> Result<Directory, String> {
        directory(&parent.path.join(name))
    }

    pub(crate) fn same_directory(a: &Directory, b: &Directory) -> Result<bool, String> {
        orr_fsid::same_handle(&a.file, &b.file).map_err(error)
    }

    pub(crate) fn write_new(directory: &Directory, name: &str, bytes: &[u8]) -> Result<(), String> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.path.join(name))
            .map_err(error)?;
        file.write_all(bytes).map_err(error)?;
        file.sync_all().map_err(error)
    }

    // FlushFileBuffers needs a writable handle.
    pub(crate) fn sync_file(directory: &Directory, name: &str) -> Result<(), String> {
        OpenOptions::new()
            .write(true)
            .open(directory.path.join(name))
            .and_then(|file| file.sync_all())
            .map_err(error)
    }

    // Windows has no directory sync; the write-through rename is the only flush request.
    pub(crate) fn sync_directory(_: &Directory) -> Result<(), String> {
        Ok(())
    }

    pub(crate) fn remove_file_if_present(directory: &Directory, name: &str) -> Result<(), String> {
        match fs::remove_file(directory.path.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(error(e)),
            _ => Ok(()),
        }
    }

    pub(crate) fn remove_child_dir(parent: &Directory, name: &str) -> Result<(), String> {
        fs::remove_dir(parent.path.join(name)).map_err(error)
    }

    // `fs::rename` can replace an existing target, so call MoveFileExW without REPLACE_EXISTING.
    pub(crate) fn rename_no_replace(
        parent: &Directory,
        from: &str,
        to: &OsStr,
    ) -> Result<(), String> {
        // The verbatim form lifts the MAX_PATH limit that std handles for its own calls.
        let base = fs::canonicalize(&parent.path).map_err(error)?;
        let wide =
            |path: PathBuf| -> Vec<u16> { path.as_os_str().encode_wide().chain(Some(0)).collect() };
        let (from, to) = (wide(base.join(from)), wide(base.join(to)));
        // SAFETY: both buffers are NUL-terminated and live across the call.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(error(io::Error::last_os_error()));
        }
        Ok(())
    }
}
