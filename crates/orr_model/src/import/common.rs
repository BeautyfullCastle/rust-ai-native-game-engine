//! Lenient import of files as common tools write them by default. The result is
//! the same [`StaticModel`] as the strict import; every change has a note.
use super::sanitize::{sanitize, Target};
use super::{build_static, import_path_with, load_document, ImportNote};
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
    let mut notes = Vec::new();
    // `animated` admits the accessor forms of ignored attributes and scans floats.
    let loaded = load_document(asset_id, bytes, resolver, true, |json| {
        let (document, ignored) = sanitize(json, Target::Model)?;
        notes = ignored;
        if document.skins.is_some() || document.nodes.iter().any(|node| node.skin.is_some()) {
            return Err(crate::invalid("static importer does not support skins"));
        }
        Ok(document)
    })?;
    Ok((build_static(asset_id, loaded)?, notes))
}
