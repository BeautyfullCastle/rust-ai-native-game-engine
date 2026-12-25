//! No-replace package publication with owned stage cleanup on Linux and Windows.
//! Requires trusted stable ancestry; held handles are not a hostile-user sandbox.
use super::{Metadata, PackageKind, Report};
use crate::authoring_io::{
    absent, create_private_dir, directory, error, open_child, read_at, recheck_directory,
    remove_child_dir, remove_file_if_present, rename_no_replace, same_directory, sync_directory,
    sync_file, write_new, Directory,
};
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
#[cfg(test)]
const MODEL: &str = "model.model.json";
const LICENSE: &str = "LICENSE.txt";
const MANIFEST: &str = "orr.package.json";
static SERIAL: AtomicU64 = AtomicU64::new(0);
fn absolute(path: &Path) -> Result<PathBuf, String> {
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir().map_err(error)?.join(path)
    };
    if path.as_os_str().as_encoded_bytes().len() > 4096
        || path.components().count() > 128
        || path.components().any(|p| matches!(p, Component::ParentDir))
        || path.components().any(|p| p.as_os_str() == ".orr")
        || path.as_os_str().as_encoded_bytes().contains(&0)
    {
        return Err("unsafe or oversized path; traversal and .orr are refused".into());
    }
    #[cfg(windows)]
    let path = local_disk_path(&path)?;
    Ok(path)
}
/// Drive paths only; refuses names that Windows would rewrite or treat as a stream.
#[cfg(windows)]
fn local_disk_path(path: &Path) -> Result<PathBuf, String> {
    use std::path::Prefix;
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::Prefix(p))
        if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || !matches!(parts.next(), Some(Component::RootDir))
    {
        return Err("only absolute local drive paths are supported".into());
    }
    for part in parts {
        let Component::Normal(name) = part else {
            continue;
        };
        let name = name.to_string_lossy();
        if name.ends_with(['.', ' ']) || name.contains(':') || name.eq_ignore_ascii_case(".orr") {
            return Err(
                "unsafe path component; streams, trailing dots and .orr are refused".into(),
            );
        }
    }
    Ok(path
        .components()
        .filter(|part| !matches!(part, Component::CurDir))
        .collect())
}
pub(super) fn snapshot(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    if max > 64 * 1024 * 1024 {
        return Err("snapshot bound exceeds 64 MiB".into());
    }
    let path = absolute(path)?;
    let parent_path = path.parent().ok_or("input parent missing")?;
    let name = path.file_name().ok_or("input filename missing")?;
    let parent = directory(parent_path)?;
    let bytes = read_at(&parent, name, max)?;
    recheck_directory(parent_path, &parent)?;
    Ok(bytes)
}
fn cleanup(
    parent_path: &Path,
    parent: &Directory,
    name: &str,
    stage: &Directory,
    names: [&str; 3],
) -> Result<(), String> {
    recheck_directory(parent_path, parent)?;
    let current = open_child(parent, name)?;
    if !same_directory(&current, stage)? {
        return Err("stage identity changed; refusing cleanup".into());
    }
    for name in names {
        remove_file_if_present(stage, name)?;
    }
    remove_child_dir(parent, name)
}
pub(super) fn preflight_output(output: &Path) -> Result<(), String> {
    let output = absolute(output)?;
    let parent_path = output.parent().ok_or("output parent missing")?;
    let parent = directory(parent_path)?;
    absent(
        &parent,
        output.file_name().ok_or("output filename missing")?,
    )?;
    recheck_directory(parent_path, &parent)
}
pub(super) fn publish(
    output: &Path,
    model: &[u8],
    license: &[u8],
    metadata: &Metadata,
) -> Result<Report, String> {
    publish_kind(output, model, license, metadata, PackageKind::Static)
}
pub(super) fn publish_kind(
    output: &Path,
    model: &[u8],
    license: &[u8],
    metadata: &Metadata,
    kind: PackageKind,
) -> Result<Report, String> {
    publish_with_kind(output, model, license, metadata, kind, |_, _| Ok(()))
}
#[cfg(test)]
fn publish_with(
    output: &Path,
    model: &[u8],
    license: &[u8],
    metadata: &Metadata,
    checkpoint: impl FnMut(&str, &Path) -> Result<(), String>,
) -> Result<Report, String> {
    publish_with_kind(
        output,
        model,
        license,
        metadata,
        PackageKind::Static,
        checkpoint,
    )
}
fn publish_with_kind(
    output: &Path,
    model: &[u8],
    license: &[u8],
    metadata: &Metadata,
    kind: PackageKind,
    mut checkpoint: impl FnMut(&str, &Path) -> Result<(), String>,
) -> Result<Report, String> {
    let model_name = kind.model_name();
    let names = [model_name, LICENSE, MANIFEST];
    if model.len() > 64 * 1024 * 1024 || license.len() > 1024 * 1024 {
        return Err("model/license exceeds package bound".into());
    }
    let output = absolute(output)?;
    let parent_path = output.parent().ok_or("output parent missing")?;
    let target = output.file_name().ok_or("output filename missing")?;
    let parent = directory(parent_path)?;
    absent(&parent, target)?;
    let mut allocated = None;
    for _ in 0..128 {
        let name = format!(
            ".orr-assembled-stage-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        );
        checkpoint("stage-candidate", &parent_path.join(&name))?;
        if create_private_dir(&parent, &name)? {
            allocated = Some(name);
            break;
        }
    }
    let name = allocated.ok_or("could not allocate private stage")?;
    let stage_path = parent_path.join(&name);
    let stage = open_child(&parent, &name).map_err(|e| {
        format!(
            "created stage could not be opened; inspect {}: {e}",
            stage_path.display()
        )
    })?;
    let mut published = false;
    let result = (|| -> Result<(), String> {
        checkpoint("stage-created", &stage_path)?;
        recheck_directory(&stage_path, &stage)?;
        write_new(&stage, model_name, model)?;
        write_new(&stage, LICENSE, license)?;
        recheck_directory(parent_path, &parent)?;
        recheck_directory(&stage_path, &stage)?;
        crate::source_authoring::create(&crate::source_authoring::Options {
            source: stage_path.clone(),
            name: metadata.name.clone(),
            version: metadata.version.clone(),
            engine: metadata.engine.clone(),
            capabilities: kind.capabilities().into_iter().collect(),
            dependencies: vec![],
            files: vec![model_name.into(), LICENSE.into()],
        })?;
        checkpoint("manifest-created", &stage_path)?;
        recheck_directory(&stage_path, &stage)?;
        let actual = fs::read_dir(&stage_path)
            .map_err(error)?
            .map(|entry| entry.map(|e| e.file_name()).map_err(error))
            .collect::<Result<BTreeSet<_>, _>>()?;
        let expected = names
            .into_iter()
            .map(std::ffi::OsString::from)
            .collect::<BTreeSet<_>>();
        if actual != expected {
            return Err("unexpected staged package inventory".into());
        }
        if read_at(&stage, model_name.as_ref(), 64 * 1024 * 1024)? != model
            || read_at(&stage, LICENSE.as_ref(), 1024 * 1024)? != license
        {
            return Err("staged model/license changed".into());
        }
        let manifest = read_at(&stage, MANIFEST.as_ref(), 1024 * 1024)?;
        let decoded: crate::Manifest = serde_json::from_slice(&manifest).map_err(error)?;
        // Bind admission to the request, not merely to a self-consistent staged file.
        // Source authoring preserves these strings; admission enforces canonical exact
        // versions and parses engine requirements without rewriting their spelling.
        let expected_manifest = crate::Manifest {
            schema: 1,
            name: metadata.name.clone(),
            version: metadata.version.clone(),
            engine: metadata.engine.clone(),
            capabilities: kind.capabilities(),
            dependencies: Default::default(),
            files: [model_name.to_owned(), LICENSE.to_owned()]
                .into_iter()
                .collect(),
        };
        if decoded != expected_manifest {
            return Err("staged package manifest differs from requested metadata".into());
        }
        let inspected =
            crate::inspect_for_install(&stage_path, crate::Runtime::content_only().engine_version)
                .map_err(error)?;
        if inspected.manifest != decoded {
            return Err("staged package inspection mismatch".into());
        }
        for name in names {
            sync_file(&stage, name)?;
        }
        sync_directory(&stage)?;
        checkpoint("before-rename", &stage_path)?;
        recheck_directory(parent_path, &parent)?;
        recheck_directory(&stage_path, &stage)?;
        if read_at(&stage, model_name.as_ref(), 64 * 1024 * 1024)? != model
            || read_at(&stage, LICENSE.as_ref(), 1024 * 1024)? != license
            || read_at(&stage, MANIFEST.as_ref(), 1024 * 1024)? != manifest
        {
            return Err("staged bytes changed before publication".into());
        }
        let final_inventory = fs::read_dir(&stage_path)
            .map_err(error)?
            .map(|entry| entry.map(|e| e.file_name()).map_err(error))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if final_inventory != expected {
            return Err("staged inventory changed before publication".into());
        }
        rename_no_replace(&parent, &name, target)?;
        published = true;
        checkpoint("after-rename", &output)?;
        recheck_directory(parent_path, &parent)?;
        recheck_directory(&output, &stage)?;
        sync_directory(&parent)?;
        Ok(())
    })();
    match result {
        Ok(()) => Ok(Report {
            output,
            durability_warning: None,
        }),
        Err(e) if published => Ok(Report {
            output,
            durability_warning: Some(format!("published; durability uncertain: {e}")),
        }),
        Err(e) => match cleanup(parent_path, &parent, &name, &stage, names) {
            Ok(()) => Err(e),
            Err(cleanup) => Err(format!(
                "{e}; cleanup incomplete: {cleanup}; inspect {}",
                stage_path.display()
            )),
        },
    }
}
#[cfg(test)]
#[path = "publish_tests.rs"]
mod tests;
