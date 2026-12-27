//! The folder walk, breadth first, with fixed limits.

use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::games::{Levels, Readers};
use super::{find_project_root, Asset, Kind};
use crate::game::EditorGame;

/// Bytes read from a YAML file to see if it is a scene.
const SNIFF_BYTES: u64 = 4096;
const SCENE_SCHEMA: &str = "schema: orr.scene/";
/// Folders that hold build output or third party code.
const SKIPPED_FOLDERS: [&str; 2] = ["target", "node_modules"];

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Listed files.
    pub(crate) files: usize,
    /// Folder levels below the root.
    pub(crate) depth: usize,
    /// Directory entries looked at, listed or not.
    pub(crate) entries: usize,
}

pub(crate) const LIMITS: Limits = Limits {
    files: 5_000,
    depth: 8,
    entries: 50_000,
};

/// The answer of one scan.
#[derive(Debug, Default)]
pub(crate) struct Listing {
    pub(crate) root: PathBuf,
    /// Sorted by folder, then name.
    pub(crate) assets: Vec<Asset>,
    pub(crate) file_limit_hit: bool,
    pub(crate) depth_limit_hit: bool,
    pub(crate) entry_limit_hit: bool,
    /// Folders or entries the system refused to read.
    pub(crate) unreadable: usize,
    /// Why the installed models are missing.
    pub(crate) package_error: Option<String>,
}

impl Listing {
    /// What is missing from the list and why. Empty for a complete list.
    pub(crate) fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.file_limit_hit {
            notes.push(format!("Stopped at {} files.", LIMITS.files));
        }
        if self.entry_limit_hit {
            notes.push(format!("Stopped after {} entries.", LIMITS.entries));
        }
        if self.depth_limit_hit {
            notes.push(format!(
                "Folders deeper than {} are not listed.",
                LIMITS.depth
            ));
        }
        if self.unreadable > 0 {
            notes.push(format!("{} item(s) could not be read.", self.unreadable));
        }
        notes.extend(self.package_error.clone());
        notes
    }
}

/// What the scan needs to know about the editor.
#[derive(Clone, Default)]
pub(crate) struct ScanContext {
    /// The game of this window. Scenes are not checked without it.
    pub(crate) game: Option<EditorGame>,
    /// Set when a connected game runs the scene.
    pub(crate) levels: Option<Levels>,
    /// Folder and project entry of the open model bindings.
    #[cfg(feature = "models")]
    pub(crate) bindings: Option<(PathBuf, String)>,
    /// The project entry new model bindings would get.
    #[cfg(feature = "models")]
    pub(crate) project: String,
}

/// Scans the project of `scene`: the folder with its manifest, else its own folder.
/// Models of installed packages come first.
pub(crate) fn scan_project(
    scene: &Path,
    context: &ScanContext,
    cancel: &AtomicBool,
) -> Result<Listing, String> {
    let scene = std::path::absolute(scene).map_err(|error| error.to_string())?;
    let root = find_project_root(&scene)
        .or_else(|| scene.parent().map(Path::to_path_buf))
        .ok_or("the scene path has no folder")?;
    let mut listing = scan_folder(root, LIMITS, cancel)?;
    if let Some(game) = context.game {
        let readers = Readers::new(game, &scene, context.levels.clone());
        let scenes = listing.assets.iter_mut().filter(|asset| asset.kind == Kind::Scene);
        for asset in scenes {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            asset.scene_use = Some(readers.classify(&asset.path, asset.bytes));
        }
    }
    #[cfg(feature = "models")]
    super::installed::add_models(&mut listing, &scene, context);
    Ok(listing)
}

pub(crate) fn scan_folder(
    root: PathBuf,
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<Listing, String> {
    fs::read_dir(&root).map_err(|error| format!("cannot read {}: {error}", root.display()))?;
    let mut walk = Walk {
        listing: Listing {
            root: root.clone(),
            ..Listing::default()
        },
        limits,
        entries: 0,
        pending: VecDeque::from([(root, String::new(), 0)]),
    };
    while let Some((folder, relative, depth)) = walk.pending.pop_front() {
        if cancel.load(Ordering::Relaxed) || walk.is_full() {
            break;
        }
        walk.folder(&folder, &relative, depth);
    }
    let mut listing = walk.listing;
    listing
        .assets
        .sort_by_cached_key(|asset| (asset.folder.to_lowercase(), asset.name.to_lowercase()));
    Ok(listing)
}

struct Walk {
    listing: Listing,
    limits: Limits,
    entries: usize,
    /// Folder, its path below the root, its depth.
    pending: VecDeque<(PathBuf, String, usize)>,
}

impl Walk {
    fn is_full(&self) -> bool {
        self.listing.file_limit_hit || self.listing.entry_limit_hit
    }

    fn folder(&mut self, folder: &Path, relative: &str, depth: usize) {
        let Ok(entries) = fs::read_dir(folder) else {
            self.listing.unreadable += 1;
            return;
        };
        for entry in entries {
            if self.entries == self.limits.entries {
                self.listing.entry_limit_hit = true;
            }
            if self.is_full() {
                return;
            }
            self.entries += 1;
            match entry.and_then(|entry| entry.file_type().map(|kind| (entry, kind))) {
                // Links and junctions report as symlinks and could leave the project.
                Ok((_, kind)) if kind.is_symlink() => {}
                Ok((entry, kind)) if kind.is_dir() => self.subfolder(&entry, relative, depth),
                Ok((entry, _)) => self.file(&entry, relative),
                Err(_) => self.listing.unreadable += 1,
            }
        }
    }

    fn subfolder(&mut self, entry: &fs::DirEntry, relative: &str, depth: usize) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_skipped(&name) {
            return;
        }
        if depth == self.limits.depth {
            self.listing.depth_limit_hit = true;
            return;
        }
        let below = if relative.is_empty() {
            name
        } else {
            format!("{relative}/{name}")
        };
        self.pending.push_back((entry.path(), below, depth + 1));
    }

    fn file(&mut self, entry: &fs::DirEntry, relative: &str) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(mut kind) = Kind::from_name(&name) else {
            return;
        };
        if self.listing.assets.len() == self.limits.files {
            self.listing.file_limit_hit = true;
            return;
        }
        let Ok(metadata) = entry.metadata() else {
            self.listing.unreadable += 1;
            return;
        };
        let path = entry.path();
        if kind == Kind::Data && is_yaml(&name) {
            match has_scene_schema(&path) {
                Ok(true) => kind = Kind::Scene,
                Ok(false) => {}
                Err(_) => self.listing.unreadable += 1,
            }
        }
        self.listing.assets.push(Asset {
            folder: relative.to_string(),
            name,
            path,
            kind,
            bytes: metadata.len(),
            installed: None,
            scene_use: None,
        });
    }
}

fn is_skipped(folder: &str) -> bool {
    folder.starts_with('.')
        || SKIPPED_FOLDERS
            .iter()
            .any(|skipped| folder.eq_ignore_ascii_case(skipped))
}

fn is_yaml(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with(".yaml") || name.ends_with(".yml")
}

/// Scenes such as `level.yaml` are told apart by their schema line.
fn has_scene_schema(path: &Path) -> std::io::Result<bool> {
    let mut head = Vec::new();
    fs::File::open(path)?
        .take(SNIFF_BYTES)
        .read_to_end(&mut head)?;
    Ok(String::from_utf8_lossy(&head)
        .lines()
        .any(|line| line.starts_with(SCENE_SCHEMA)))
}
