//! The license notices of the players, made by `build.rs`. Every exported game carries them.

const PLAYER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/LICENSES.txt"));
/// Empty if the toolchain that built this has no such file.
const RUST: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rust-standard-library.html"));

/// The path in the exported folder and the bytes of each notice file.
pub(crate) fn files() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    [("licenses/LICENSES.txt", PLAYER), ("licenses/rust-standard-library.html", RUST)]
        .into_iter()
        .filter(|(_, bytes)| !bytes.is_empty())
}
