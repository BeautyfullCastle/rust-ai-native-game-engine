//! Turning one dropped `.glb` into an installed package: the model package
//! importer writes a temporary source, then the normal package install copies it.

use std::path::{Path, PathBuf};

use orr_model_bindings::model_bindings::ModelKind;
use orr_package::{Lock, Project, Runtime};
use sha2::{Digest, Sha256};

use crate::asset_files::PackageAsset;
use crate::model_package_import::{import_package, Request as ImportRequest, SourceFormat};

const VERSION: &str = "1.0.0";
const NAME_LIMIT: usize = 64;
/// Folder entries looked at for a license file.
const LICENSE_SCAN: usize = 1_000;

pub(crate) struct Request {
    pub(crate) source: PathBuf,
    pub(crate) license: PathBuf,
    pub(crate) name: String,
    /// The project that gets the package.
    pub(crate) root: PathBuf,
    pub(crate) reviewed: bool,
}

pub(crate) struct Imported {
    pub(crate) model: PackageAsset,
    pub(crate) notes: Vec<String>,
    /// False when an installed package already held the same model.
    pub(crate) added: bool,
}

/// Leaves the installed packages as they were on any error.
pub(crate) fn run(request: &Request) -> Result<Imported, String> {
    // Package sources must be outside the project; the install copies the bytes, so this one is dropped.
    let sources = tempfile::tempdir().map_err(|error| error.to_string())?;
    let report = import_package(ImportRequest {
        source: request.source.clone(),
        license: request.license.clone(),
        destination: sources.path().join("package"),
        name: request.name.clone(),
        version: VERSION.into(),
        kind: ModelKind::Static,
        source_format: SourceFormat::RawGlb,
        license_acknowledged: request.reviewed,
    })?;
    let notes = report.notes.iter().map(ToString::to_string).collect();
    let project = project(&request.root)?;
    let lock = project.verify().map_err(|error| error.to_string())?;
    if let Some(model) = installed(&lock, &report.source_sha256) {
        return Ok(Imported { model, notes, added: false });
    }
    if lock.packages.contains_key(&request.name) {
        return Err(format!(
            "The package name {} is taken by other content. Type another name.",
            request.name
        ));
    }
    project
        .install(&[report.root])
        .map_err(|error| error.to_string())?;
    let model = PackageAsset {
        package: report.package,
        asset: report.asset,
    };
    Ok(Imported { model, notes, added: true })
}

/// Takes a package that `run` added out of the lock again.
pub(crate) fn remove(root: &Path, package: &str) -> Result<(), String> {
    let removed = project(root)?.remove(package);
    removed.map(drop).map_err(|error| error.to_string())
}

fn project(root: &Path) -> Result<Project, String> {
    Project::open_for_install(root, Runtime::content_only().engine_version)
        .map_err(|error| error.to_string())
}

/// A static model asset with these bytes.
fn installed(lock: &Lock, sha256: &str) -> Option<PackageAsset> {
    lock.packages.iter().find_map(|(package, locked)| {
        let capabilities = &locked.manifest.capabilities;
        if !capabilities.contains("models") || capabilities.contains("animation") {
            return None;
        }
        let (asset, _) = locked.files.iter().find(|(asset, digest)| {
            *digest == sha256 && (asset.ends_with(".glb") || asset.ends_with(".orrmodel"))
        })?;
        Some(PackageAsset {
            package: package.clone(),
            asset: asset.clone(),
        })
    })
}

/// A valid package name from a file name. Names without Latin letters get a short hash.
pub(crate) fn package_name(file_name: &str) -> String {
    let stem = Path::new(file_name).file_stem();
    let mut name = String::new();
    for character in stem.and_then(|stem| stem.to_str()).unwrap_or_default().chars() {
        if character.is_ascii_alphanumeric() || character == '_' {
            name.push(character.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    name.truncate(NAME_LIMIT);
    let name = name.trim_end_matches('-');
    if name.chars().any(|character| character.is_ascii_alphabetic()) {
        return name.to_owned();
    }
    let digest = Sha256::digest(file_name.as_bytes());
    let short: String = digest.iter().take(4).map(|byte| format!("{byte:02x}")).collect();
    format!("model-{short}")
}

/// Why `name` cannot name a package.
pub(crate) fn name_problem(name: &str) -> Option<&'static str> {
    let valid = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte);
    if name.is_empty() || name.len() > NAME_LIMIT {
        Some("The package name needs 1 to 64 characters.")
    } else if !name.bytes().all(valid) {
        Some("The package name can use a-z, 0-9, - and _ only.")
    } else {
        None
    }
}

/// The license next to `source`: its own `.license.txt`, else the only candidate.
pub(crate) fn find_license(source: &Path) -> Option<PathBuf> {
    let stem = source.file_stem()?.to_str()?.to_lowercase();
    let own = format!("{stem}.license.txt");
    let mut found = Vec::new();
    for entry in source.parent()?.read_dir().ok()?.take(LICENSE_SCAN).flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        if name == own {
            return Some(entry.path());
        }
        if name.starts_with("license") || name.ends_with(".license.txt") {
            found.push(entry.path());
        }
    }
    // With several candidates the user says which one covers this model.
    (found.len() == 1).then(|| found.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_names_are_valid_for_any_file_name() {
        assert_eq!(package_name("Red Crate (2).glb"), "red-crate-2");
        assert_eq!(package_name("_a.b.glb"), "_a-b");
        let korean = package_name("상자 모형 2.glb");
        assert!(korean.starts_with("model-"), "{korean}");
        assert_ne!(korean, package_name("의자 2.glb"));
        for name in ["x".repeat(200) + ".glb", "한글.glb".into()] {
            assert_eq!(name_problem(&package_name(&name)), None);
        }
        assert!(name_problem("Red Crate").is_some());
    }

    #[test]
    fn a_license_is_preselected_only_when_it_is_clear_which() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("crate.glb");
        let write = |name: &str| std::fs::write(dir.path().join(name), "text").unwrap();
        assert_eq!(find_license(&model), None);
        write("LICENSE.txt");
        assert_eq!(find_license(&model), Some(dir.path().join("LICENSE.txt")));
        write("chair.license.txt");
        assert_eq!(find_license(&model), None);
        write("Crate.license.txt");
        assert_eq!(find_license(&model), Some(dir.path().join("Crate.license.txt")));
    }
}
