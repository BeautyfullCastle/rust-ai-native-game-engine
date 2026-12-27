//! Lenient import of skeletal models as common tools write them by default. The
//! result is the same [`AnimatedModel`] as the strict import; every change has a note.
use crate::animation::AnimatedModel;
use crate::import::{self, ImportNote};
use crate::Error;
use std::path::Path;

/// [`super::import_path`] with the relaxed rules.
pub fn import_path(root: &Path, asset_id: &str) -> Result<(AnimatedModel, Vec<ImportNote>), Error> {
    import::import_path_with(root, asset_id, |id, bytes, resolve| import_with_resolver(id, bytes, resolve))
}

/// [`super::import_with_resolver`] with the relaxed rules.
pub fn import_with_resolver(
    asset_id: &str,
    bytes: &[u8],
    resolver: impl FnMut(&str) -> Result<Vec<u8>, Error>,
) -> Result<(AnimatedModel, Vec<ImportNote>), Error> {
    let (loaded, notes) = import::common::load_animated(asset_id, bytes, resolver)?;
    Ok((super::build(asset_id, loaded)?, notes))
}
