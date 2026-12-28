//! The license notices of the bundled players, made by `build.rs`. Both bundle formats list them after their other files.

/// The paths in a bundle, in manifest order. The first is always there, the second if the toolchain had the file.
const PATHS: [&str; 2] = ["licenses/LICENSES.txt", "licenses/rust-standard-library.html"];
const BYTES: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/LICENSES.txt")),
    include_bytes!(concat!(env!("OUT_DIR"), "/rust-standard-library.html")),
];
pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;

pub(crate) fn files() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    PATHS.into_iter().zip(BYTES).filter(|(_, bytes)| !bytes.is_empty())
}

/// Whether a manifest with `files` files, `others` of them not notices, has a possible number of notices.
pub(crate) fn valid_count(files: usize, others: usize) -> bool {
    (others + 1..=others + PATHS.len()).contains(&files)
}

/// Whether `path` is where the notice at `index` belongs.
pub(crate) fn is_at(path: &str, index: usize) -> bool {
    PATHS.get(index) == Some(&path)
}

/// Writes the notices of this build to a bundle folder that a test puts together by hand.
#[cfg(test)]
pub(crate) fn write(root: &std::path::Path) {
    use std::{fs, os::unix::fs::PermissionsExt};
    fs::create_dir(root.join("licenses")).unwrap();
    for (path, bytes) in files() {
        fs::write(root.join(path), bytes).unwrap();
        fs::set_permissions(root.join(path), fs::Permissions::from_mode(0o644)).unwrap();
    }
}
