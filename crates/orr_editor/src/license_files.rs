//! Which files can be offered as the license of an imported model. Nothing here draws.

use std::path::{Path, PathBuf};

use orr_package::{Project, Runtime};

/// Folder entries looked at in each folder.
const FOLDER_SCAN: usize = 1_000;
/// Folders looked at from the model's folder upwards.
const DEPTH: usize = 16;
/// Files offered from folders, and again from installed packages.
const LIMIT: usize = 8;
/// The importer refuses a larger license file.
const MAX_BYTES: u64 = 1024 * 1024;
const LOCK_FILE: &str = "orr.packages.lock.json";
const OBJECTS: &str = ".orr/packages/objects";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) path: PathBuf,
    pub(crate) label: String,
}

/// `license*`, `licence*` or `copying*` as a text file, or `*.license.txt`.
pub(crate) fn is_license_name(name: &str) -> bool {
    let name = name.to_lowercase();
    let text = match name.rsplit_once('.') {
        Some((_, extension)) => extension == "txt" || extension == "md",
        None => true,
    };
    let prefixed = ["license", "licence", "copying"]
        .iter()
        .any(|prefix| name.starts_with(prefix));
    name.ends_with(".license.txt") || (prefixed && text)
}

/// A file dropped from outside that can become the license: any `.txt` or `.md`,
/// or a license name without an extension.
pub(crate) fn is_text_drop(path: &Path) -> bool {
    match path.extension() {
        Some(extension) => {
            extension.eq_ignore_ascii_case("txt") || extension.eq_ignore_ascii_case("md")
        }
        None => path
            .file_name()
            .is_some_and(|name| is_license_name(&name.to_string_lossy())),
    }
}

/// The license files of one folder, sorted by name.
fn in_folder(folder: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = folder.read_dir() else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .take(FOLDER_SCAN)
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
        .filter(|(name, _)| is_license_name(name))
        .collect();
    found.sort();
    found
}

fn own_name(source: &Path) -> Option<String> {
    Some(format!("{}.license.txt", source.file_stem()?.to_str()?.to_lowercase()))
}

/// The license next to `source`: its own `.license.txt`, else the only candidate.
pub(crate) fn preselected(source: &Path) -> Option<PathBuf> {
    let own = own_name(source)?;
    let mut found = in_folder(source.parent()?);
    if let Some(index) = found.iter().position(|(name, _)| name.to_lowercase() == own) {
        return Some(found.swap_remove(index).1);
    }
    // With several candidates the user says which one covers this model.
    (found.len() == 1).then(|| found.remove(0).1)
}

/// The model's folder and its parents up to `root`, then installed packages.
pub(crate) fn candidates(source: &Path, root: &Path) -> Vec<Candidate> {
    let mut found = from_folders(source, root);
    found.extend(from_packages(root));
    found
}

fn from_folders(source: &Path, root: &Path) -> Vec<Candidate> {
    let Some(folder) = source.parent() else {
        return Vec::new();
    };
    let own = own_name(source);
    let inside = folder.starts_with(root);
    let mut found = Vec::new();
    for current in folder.ancestors().take(DEPTH) {
        let mut files = in_folder(current);
        files.sort_by_key(|(name, _)| Some(name.to_lowercase()) != own);
        for (_, path) in files {
            if !usable(&path) {
                continue;
            }
            let base = if inside { root } else { folder };
            let label = path.strip_prefix(base).unwrap_or(&path).display().to_string();
            found.push(Candidate { path, label });
        }
        // A model from outside the project offers its own folder only.
        if !inside || current == root || found.len() >= LIMIT {
            break;
        }
    }
    found.truncate(LIMIT);
    found
}

fn from_packages(root: &Path) -> Vec<Candidate> {
    if !root.join(LOCK_FILE).exists() {
        return Vec::new();
    }
    // An unreadable lock is reported by the import itself.
    let lock = Project::open_for_install(root, Runtime::content_only().engine_version)
        .and_then(|project| project.list());
    let Ok(lock) = lock else {
        return Vec::new();
    };
    let files = lock.packages.iter().flat_map(|(package, locked)| {
        let folder = root.join(OBJECTS).join(&locked.digest);
        locked.files.keys().filter_map(move |file| {
            let name = file.rsplit('/').next()?;
            is_license_name(name).then(|| Candidate {
                path: folder.join(file),
                label: format!("Package {package}: {file}"),
            })
        })
    });
    files.filter(|found| usable(&found.path)).take(LIMIT).collect()
}

fn usable(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|data| data.is_file() && (1..=MAX_BYTES).contains(&data.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(folder: &Path, name: &str) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, "text").unwrap();
        path
    }

    #[test]
    fn license_names_are_text_files() {
        for name in ["LICENSE", "licence.MD", "Copying.txt", "LICENSE-MIT", "crate.License.txt"] {
            assert!(is_license_name(name), "{name}");
        }
        for name in ["license.png", "readme.txt", "my-license.md", "crate.glb"] {
            assert!(!is_license_name(name), "{name}");
        }
        assert!(is_text_drop(Path::new("terms.TXT")) && is_text_drop(Path::new("LICENSE")));
        assert!(!is_text_drop(Path::new("notes")) && !is_text_drop(Path::new("a.glb")));
    }

    #[test]
    fn a_license_is_preselected_only_when_it_is_clear_which() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("crate.glb");
        assert_eq!(preselected(&model), None);
        let only = write(dir.path(), "LICENSE.txt");
        assert_eq!(preselected(&model), Some(only));
        write(dir.path(), "chair.license.txt");
        assert_eq!(preselected(&model), None);
        let own = write(dir.path(), "Crate.license.txt");
        assert_eq!(preselected(&model), Some(own));
    }

    #[test]
    fn candidates_stop_at_the_project_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        let folder = root.join("art").join("models");
        write(dir.path(), "LICENSE");
        let top = write(&root, "COPYING");
        let near = write(&folder, "LICENSE.md");
        let own = write(&folder, "crate.license.txt");
        std::fs::write(folder.join("LICENSE.txt"), "").unwrap();
        let paths = |source: &Path| -> Vec<PathBuf> {
            candidates(source, &root).into_iter().map(|found| found.path).collect()
        };
        assert_eq!(paths(&folder.join("crate.glb")), [own, near, top]);
        let outside = dir.path().join("downloads");
        let beside = write(&outside, "licence.txt");
        assert_eq!(paths(&outside.join("crate.glb")), [beside]);
    }
}
