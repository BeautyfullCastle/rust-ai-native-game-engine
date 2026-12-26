//! Fixed twelve-file visible publication; no recursive cleanup.
use super::{Report, CUES};
use std::{collections::BTreeSet, path::Path};
#[cfg(target_os = "linux")]
#[path = "publish/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "publish/windows.rs"]
mod platform;
pub(super) use platform::preflight;
use platform::publish_with;
pub(super) fn publish(output: &Path, files: &[(String, Vec<u8>)]) -> Result<Report, String> {
    publish_with(output, files, |_, _, _| Ok(()))
}
fn expected_files(files: &[(String, Vec<u8>)]) -> Result<BTreeSet<String>, String> {
    let expected: BTreeSet<_> = CUES
        .iter()
        .map(|cue| format!("{cue}.pcm"))
        .chain(["bank.json".into(), "LICENSE.txt".into()])
        .collect();
    let actual: BTreeSet<_> = files.iter().map(|(name, _)| name.clone()).collect();
    if files.len() != 12
        || actual != expected
        || files.iter().any(|(name, bytes)| {
            bytes.len()
                > if name == "bank.json" {
                    128 * 1024
                } else if name == "LICENSE.txt" {
                    64 * 1024
                } else {
                    96008
                }
        })
    {
        return Err("invalid fixed soundbank file set/bounds".into());
    }
    Ok(expected)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring_io::error;
    use std::fs;
    fn files() -> Vec<(String, Vec<u8>)> {
        CUES.iter()
            .map(|s| (format!("{s}.pcm"), vec![1]))
            .chain([
                ("bank.json".into(), vec![2]),
                ("LICENSE.txt".into(), vec![3]),
            ])
            .collect()
    }
    #[test]
    fn fixed_inventory_and_no_overwrite() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("bank");
        let mut f = files();
        f[0].0 = "foreign".into();
        assert!(publish(&out, &f).is_err());
        assert!(!out.exists());
        let f = files();
        assert!(publish(&out, &f).unwrap().durability_warning.is_none());
        assert!(publish(&out, &f).is_err());
        assert_eq!(fs::read(out.join("bank.json")).unwrap(), vec![2]);
    }
    #[test]
    fn failure_preserves_partial_and_foreign_files() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("bank");
        let e = publish_with(&out, &files(), |phase, _, p| {
            if phase == "file-written" {
                fs::write(p.join("foreign"), b"keep").map_err(error)?;
                return Err("injected write failure".into());
            }
            Ok(())
        })
        .unwrap_err();
        assert!(e.contains("partial output"));
        assert_eq!(fs::read(out.join("foreign")).unwrap(), b"keep");
        assert_eq!(fs::read(out.join("attack-light.pcm")).unwrap(), vec![1]);
        assert!(publish(&out, &files()).is_err());
    }
    #[test]
    fn completed_sync_failure_is_uncertain_not_absent() {
        for point in ["before-directory-sync", "before-parent-sync"] {
            let t = tempfile::tempdir().unwrap();
            let out = t.path().join("bank");
            let r = publish_with(&out, &files(), |p, _, _| {
                if p == point {
                    Err("injected sync failure".into())
                } else {
                    Ok(())
                }
            })
            .unwrap();
            assert!(r.durability_warning.is_some());
            assert_eq!(fs::read_dir(&out).unwrap().count(), 12);
            assert!(publish(&out, &files()).is_err());
        }
    }
    #[test]
    fn injected_replacement_is_preserved() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("bank");
        let old = t.path().join("claimed-old");
        let e = publish_with(&out, &files(), |phase, _, p| {
            if phase == "before-verify" {
                fs::rename(p, &old).map_err(error)?;
                fs::create_dir(p).map_err(error)?;
                fs::write(p.join("foreign"), b"keep").map_err(error)?;
            }
            Ok(())
        })
        .unwrap_err();
        assert!(e.contains("identity changed"));
        assert_eq!(fs::read(out.join("foreign")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(old).unwrap().count(), 12);
    }
}
