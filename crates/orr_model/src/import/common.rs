//! Lenient import of files as common tools write them by default. The result is
//! the same [`StaticModel`] as the strict import; every change has a note.
use super::sanitize::{sanitize, Target};
use super::{build_static, import_path_with, load_document, Document, ImportNote, Loaded};
use crate::{Error, StaticModel};
use std::path::Path;

/// [`super::import_path`] with the relaxed rules.
pub fn import_path(root: &Path, asset_id: &str) -> Result<(StaticModel, Vec<ImportNote>), Error> {
    import_path_with(root, asset_id, |id, bytes, resolve| import_with_resolver(id, bytes, resolve))
}

/// [`super::import_with_resolver`] with the relaxed rules.
pub fn import_with_resolver(
    asset_id: &str,
    bytes: &[u8],
    resolver: impl FnMut(&str) -> Result<Vec<u8>, Error>,
) -> Result<(StaticModel, Vec<ImportNote>), Error> {
    let (loaded, notes) = load(asset_id, bytes, resolver, Target::Model, |document| {
        if document.skins.is_some() || document.nodes.iter().any(|node| node.skin.is_some()) {
            return Err(crate::invalid("static importer does not support skins"));
        }
        Ok(())
    })?;
    Ok((build_static(asset_id, loaded)?, notes))
}

/// The resources of a skeletal model under the relaxed rules.
#[cfg(feature = "animation")]
pub(crate) fn load_animated(
    asset_id: &str,
    bytes: &[u8],
    resolver: impl FnMut(&str) -> Result<Vec<u8>, Error>,
) -> Result<(Loaded, Vec<ImportNote>), Error> {
    load(asset_id, bytes, resolver, Target::Animated, |_| Ok(()))
}

fn load(
    asset_id: &str,
    bytes: &[u8],
    resolver: impl FnMut(&str) -> Result<Vec<u8>, Error>,
    target: Target,
    admit: impl FnOnce(&Document) -> Result<(), Error>,
) -> Result<(Loaded, Vec<ImportNote>), Error> {
    let mut notes = Vec::new();
    // `animated` admits the accessor forms of ignored attributes and scans floats.
    let mut factors = Vec::new();
    let mut loaded = load_document(asset_id, bytes, resolver, true, |json| {
        let sanitized = sanitize(json, target)?;
        let document = sanitized.document;
        notes = sanitized.notes;
        factors = sanitized.factors;
        admit(&document)?;
        Ok((document, cfg!(feature = "import-jpeg").then_some(sanitized.images)))
    })?;
    notes.append(&mut loaded.image_notes);
    // Same order as the source materials; an appended default material stays diffuse.
    for (material, scalar) in loaded.materials.iter_mut().zip(factors) {
        material.scalar = scalar;
    }
    Ok((loaded, notes))
}
