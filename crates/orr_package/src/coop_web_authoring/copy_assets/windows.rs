//! Path-based walk that refuses every reparse point, with the same batch rules as Linux.
use super::Options;
use crate::authoring_io::{directory, error, read_at, recheck_directory, rename_no_replace};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
pub(super) const MAX_FILE: usize = 64 * 1024 * 1024;
const MAX_TOTAL: usize = 128 * 1024 * 1024;
const MAX_COUNT: usize = 4096;
pub(super) const MAX_DEPTH: usize = 64;
static SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Snapshot {
    files: BTreeMap<PathBuf, Vec<u8>>,
    dirs: BTreeSet<PathBuf>,
    total: usize,
}
impl Snapshot {
    fn bounded(&self) -> Result<(), String> {
        if self.files.len() + self.dirs.len() > MAX_COUNT {
            return Err("source entry count exceeds4096".into());
        }
        Ok(())
    }
    fn file(&mut self, relative: PathBuf, path: &Path) -> Result<(), String> {
        if self.files.contains_key(&relative) {
            return Ok(());
        }
        let root = path.parent().ok_or("source parent missing")?;
        let parent = directory(root)?;
        let name = path.file_name().ok_or("source filename missing")?;
        let data = read_at(&parent, name, MAX_FILE)?;
        recheck_directory(root, &parent)?;
        self.total = self
            .total
            .checked_add(data.len())
            .ok_or("source byte overflow")?;
        if self.total > MAX_TOTAL {
            return Err("source total exceeds128MiB".into());
        }
        self.files.insert(relative, data);
        self.bounded()
    }
    fn walk(&mut self, path: &Path, relative: &Path, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("asset path exceeds bounds".into());
        }
        let pinned = directory(path)?;
        self.dirs.insert(relative.into());
        self.bounded()?;
        for entry in fs::read_dir(path).map_err(error)? {
            let name = entry.map_err(error)?.file_name();
            let (child, relative) = (path.join(&name), relative.join(&name));
            let info = fs::symlink_metadata(&child).map_err(error)?;
            if orr_fsid::is_link(&info) {
                return Err("source must not contain links or reparse points".into());
            }
            if info.is_dir() {
                self.walk(&child, &relative, depth + 1)?;
            } else {
                self.file(relative, &child)?;
            }
        }
        recheck_directory(path, &pinned)
    }
}

fn snapshot(options: &Options) -> Result<Snapshot, String> {
    let root = directory(&options.source)?;
    let mut result = Snapshot::default();
    for name in super::super::offline::asset_names()
        .iter()
        .copied()
        .filter(|n| *n != "game.wasm")
    {
        let relative: PathBuf = name.split('/').collect();
        result.file(relative.clone(), &options.source.join(&relative))?;
        for ancestor in relative.ancestors().skip(1) {
            if !ancestor.as_os_str().is_empty() {
                result.dirs.insert(ancestor.into());
            }
        }
    }
    result.walk(&options.source.join("assets"), Path::new("assets"), 1)?;
    if let Some(path) = &options.wasm {
        result.file("game.wasm".into(), path)?;
    }
    recheck_directory(&options.source, &root)?;
    Ok(result)
}

fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty()
        || path.as_os_str().as_encoded_bytes().len() > 4096
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err("invalid bounded path".into());
    }
    let path = std::path::absolute(path).map_err(error)?;
    if path.components().count() > MAX_DEPTH {
        return Err("absolute path exceeds bound".into());
    }
    Ok(path)
}

// Inspects every existing component. A missing component means the rest is absent.
fn existing(path: &Path, want_dir: bool) -> Result<Option<fs::Metadata>, String> {
    let folders = orr_fsid::ancestors_to_check(path).map_err(error)?;
    let mut last = None;
    for (i, current) in folders.iter().enumerate() {
        let info = match fs::symlink_metadata(current) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(error(e)),
        };
        let folder = i + 1 < folders.len() || want_dir;
        if orr_fsid::is_link(&info) || (folder && !info.is_dir()) || (!folder && !info.is_file()) {
            return Err(format!("unsafe destination component: {}", path.display()));
        }
        last = Some(info);
    }
    Ok(last)
}

fn make_folders(path: &Path) -> Result<(), String> {
    for folder in orr_fsid::ancestors_to_check(path).map_err(error)? {
        if let Err(e) = fs::create_dir(&folder) {
            // A drive root reports access denied instead of "already exists".
            if !folder.is_dir() {
                return Err(error(e));
            }
        }
        // Refused before anything is created below it.
        if orr_fsid::is_link(&fs::symlink_metadata(&folder).map_err(error)?) {
            return Err(format!(
                "unsafe destination component: {}",
                folder.display()
            ));
        }
    }
    orr_fsid::check_real_folders(path).map_err(error)
}

type Identity = (orr_fsid::FileId, Vec<u8>);
fn identity(path: &Path) -> Result<Option<Identity>, String> {
    if existing(path, false)?.is_none() {
        return Ok(None);
    }
    let parent = directory(path.parent().ok_or("output parent missing")?)?;
    let name = path.file_name().ok_or("output filename missing")?;
    let id = orr_fsid::file_id(&orr_fsid::open_file(path).map_err(error)?).map_err(error)?;
    let length = fs::symlink_metadata(path).map_err(error)?.len();
    let length = usize::try_from(length).map_err(error)?;
    Ok(Some((id, read_at(&parent, name, length.min(MAX_FILE))?)))
}

fn write_file(
    path: &Path,
    bytes: &[u8],
    expected: Option<&Identity>,
    checkpoint: &mut impl FnMut(&str, &Path) -> Result<(), String>,
    published: &mut usize,
) -> Result<(), String> {
    let root = path.parent().ok_or("output parent missing")?;
    let parent = directory(root)?;
    let target: &OsStr = path.file_name().ok_or("output filename missing")?;
    let mut allocated = None;
    for _ in 0..128 {
        let name = format!(
            ".orr-web-copy-{}-{}.tmp",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        );
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(&name))
        {
            Ok(file) => {
                allocated = Some((name, file));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(error(e)),
        }
    }
    let (name, mut stage) = allocated.ok_or("cannot claim private copy sibling")?;
    let stage_path = root.join(&name);
    let result = (|| {
        stage.write_all(bytes).map_err(error)?;
        stage.sync_all().map_err(error)?;
        checkpoint("before-replace", path)?;
        recheck_directory(root, &parent)?;
        if !orr_fsid::same_file(&stage_path, &stage).map_err(error)?
            || read_at(&parent, name.as_ref(), MAX_FILE)? != bytes
        {
            return Err("copy sibling identity or bytes changed".into());
        }
        match (expected, identity(path)?) {
            (Some(a), Some(b)) if *a == b => fs::rename(&stage_path, path).map_err(error)?,
            (None, None) => rename_no_replace(&parent, &name, target)?,
            _ => return Err("destination changed since batch preflight".into()),
        }
        *published += 1;
        checkpoint("after-replace", path)?;
        if !orr_fsid::same_file(path, &stage).map_err(error)? {
            return Err("published copy identity changed".into());
        }
        recheck_directory(root, &parent)
    })();
    result.map_err(|e: String| {
        format!(
            "{e}; inspect owned sibling {} (may already be renamed); no automatic cleanup",
            stage_path.display()
        )
    })
}

pub(super) fn copy(
    options: Options,
    mut checkpoint: impl FnMut(&str, &Path) -> Result<(), String>,
) -> Result<(), String> {
    let options = Options {
        source: absolute(&options.source)?,
        output: absolute(&options.output)?,
        wasm: options.wasm.as_deref().map(absolute).transpose()?,
    };
    // NTFS names are case-insensitive by default, so overlap is compared that way.
    let fold = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let (source, output) = (fold(&options.source), fold(&options.output));
    if source.starts_with(&output) || output.starts_with(&source) {
        return Err("source/output overlap refused".into());
    }
    if options
        .wasm
        .as_ref()
        .is_some_and(|p| fold(p).starts_with(&output))
    {
        return Err("WASM source must be outside output".into());
    }
    let snapshot = snapshot(&options)?;
    existing(&options.output, true)?;
    for dir in &snapshot.dirs {
        existing(&options.output.join(dir), true)?;
    }
    let mut expected = BTreeMap::new();
    for relative in snapshot.files.keys() {
        expected.insert(relative.clone(), identity(&options.output.join(relative))?);
    }
    // Nothing is written before all source admission and destination preflight above.
    let mut published = 0;
    let result = (|| {
        make_folders(&options.output)?;
        for relative in &snapshot.dirs {
            make_folders(&options.output.join(relative))?;
        }
        for (relative, bytes) in &snapshot.files {
            write_file(
                &options.output.join(relative),
                bytes,
                expected[relative].as_ref(),
                &mut checkpoint,
                &mut published,
            )?;
        }
        Ok(())
    })();
    result.map_err(|e:String|format!("copy failed after {published} file publications; generated directories/stages or a partial batch may remain; durability may be uncertain; preserve and inspect, do not rollback blindly: {e}"))
}
