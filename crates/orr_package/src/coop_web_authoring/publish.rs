//! Atomic no-replace file publication; no deletion of uncertain or foreign objects.
use super::sampler::Verified;
use std::{path::Path, sync::atomic::AtomicU64};
static SERIAL: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "linux")]
#[path = "publish/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "publish/windows.rs"]
mod platform;
pub(super) use platform::preflight;
use platform::write_bounded;
pub(super) fn publish(path: &Path, verified: &Verified) -> Result<Option<String>, String> {
    write(path, verified.prepared().bytes(), |_, _| Ok(()))
}
pub(super) fn publish_scene(
    path: &Path,
    verified: &super::scene::Verified,
) -> Result<Option<String>, String> {
    write(path, verified.bytes(), |_, _| Ok(()))
}
#[cfg(feature = "coop-native-authoring")]
pub(super) fn publish_native_scene(
    path: &Path,
    verified: &super::native_scene::Verified,
) -> Result<Option<String>, String> {
    write(path, verified.bytes(), |_, _| Ok(()))
}
pub(super) fn publish_offline(
    path: &Path,
    verified: &super::offline::OfflineHtml,
) -> Result<Option<String>, String> {
    write_bounded(
        path,
        verified.bytes(),
        super::offline::MAX_OUTPUT,
        |_, _| Ok(()),
    )
}
fn write(
    path: &Path,
    bytes: &[u8],
    checkpoint: impl FnMut(&str, &Path) -> Result<(), String>,
) -> Result<Option<String>, String> {
    write_bounded(path, bytes, 65536, checkpoint)
}
#[cfg(test)]
#[path = "publish_tests.rs"]
mod tests;
