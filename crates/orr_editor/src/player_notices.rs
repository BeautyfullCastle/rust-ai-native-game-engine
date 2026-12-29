//! The license notices of the mesh players, made by `build.rs`. Every exported mesh game carries them.

/// The folder of the notices in a bundle.
pub(crate) const FOLDER: &str = "licenses";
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

/// Whether a manifest that lists its notices as `paths` has all it needs, in order.
pub(crate) fn complete<'a>(paths: impl IntoIterator<Item = &'a str>) -> bool {
    let paths: Vec<&str> = paths.into_iter().collect();
    !paths.is_empty() && PATHS.starts_with(&paths)
}
