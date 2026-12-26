//! The models of installed packages, read from the project's package lock.

use std::path::{Path, PathBuf};

use crate::model_bindings::{resolve_project, Bindings};
use orr_package::{Lock, Project, Runtime};

use super::{Asset, Kind, Listing, PackageAsset, ScanContext};

const GROUP: &str = "Installed models";
const LOCK_FILE: &str = "orr.packages.lock.json";
const OBJECTS: &str = ".orr/packages/objects";

/// Puts the installed models in front of the listed files.
pub(super) fn add_models(listing: &mut Listing, scene: &Path, context: &ScanContext) {
    let found = package_root(scene, context).and_then(|root| {
        if !root.join(LOCK_FILE).exists() {
            return Ok(Vec::new());
        }
        models(listing, &root, &lock(&root)?)
    });
    match found {
        Ok(models) => {
            listing.assets.splice(0..0, models);
        }
        Err(error) => listing.package_error = Some(format!("Installed models: {error}")),
    }
}

/// The project that model bindings of `scene` name, as a drop would resolve it.
fn package_root(scene: &Path, context: &ScanContext) -> Result<PathBuf, String> {
    if let Some((base, project)) = &context.bindings {
        return resolve_project(base, project);
    }
    let mut sidecar = scene.as_os_str().to_os_string();
    sidecar.push(".models.json");
    let sidecar = PathBuf::from(sidecar);
    let project = if sidecar.exists() {
        Bindings::open(sidecar)?.document().project.clone()
    } else {
        context.project.clone()
    };
    let folder = scene.parent().ok_or("the scene path has no folder")?;
    resolve_project(folder, &project)
}

fn lock(root: &Path) -> Result<Lock, String> {
    Project::open_for_install(root, Runtime::content_only().engine_version)
        .and_then(|project| project.list())
        .map_err(|error| error.to_string())
}

/// Static models only: a drop connects a model as static.
fn models(listing: &mut Listing, root: &Path, lock: &Lock) -> Result<Vec<Asset>, String> {
    let mut models = Vec::new();
    for (package, locked) in &lock.packages {
        let capabilities = &locked.manifest.capabilities;
        if !capabilities.contains("models") || capabilities.contains("animation") {
            continue;
        }
        for asset in locked.files.keys().filter(|asset| is_model(asset)) {
            let path = root.join(OBJECTS).join(&locked.digest).join(asset);
            let Ok(metadata) = path.metadata() else {
                listing.unreadable += 1;
                continue;
            };
            models.push(Asset {
                folder: GROUP.into(),
                name: format!("{package} / {asset}"),
                path,
                kind: Kind::Model,
                bytes: metadata.len(),
                scene_use: None,
                installed: Some(PackageAsset {
                    package: package.clone(),
                    asset: asset.clone(),
                }),
            });
        }
    }
    Ok(models)
}

fn is_model(asset: &str) -> bool {
    let asset = asset.to_ascii_lowercase();
    asset.ends_with(".orrmodel") || asset.ends_with(".glb")
}
