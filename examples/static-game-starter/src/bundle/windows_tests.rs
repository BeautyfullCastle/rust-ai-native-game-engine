use super::*;
use crate::delivery::DeliveryGame;

fn notices() -> Result<Licenses, String> {
    Ok(vec![("licenses/LICENSES.txt", b"terms\n".to_vec())])
}

struct Fixture {
    root: tempfile::TempDir,
    options: Options,
    identity: Value,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("한글 폴더");
        fs::create_dir(&folder).unwrap();
        // The test executable is a real PE32+; a fresh copy has one link.
        let runtime = folder.join("delivery-player.exe");
        let exe = fs::read(std::env::current_exe().unwrap()).unwrap();
        fs::write(&runtime, &exe).unwrap();
        let scene = folder.join("original.scene.yaml");
        fs::write(&scene, crate::delivery::SCENE).unwrap();
        let identity = admit::<DeliveryGame>(crate::delivery::SCENE)
            .unwrap()
            .identity()
            .clone();
        let options = Options {
            runtime,
            runtime_sha256: hash(&exe),
            scene,
            output: folder.join("new bundle 묶음"),
            source_sha: "a".repeat(40),
            trusted_runtime: true,
            manifest: "unused".into(),
        };
        Self {
            root,
            options,
            identity,
        }
    }
    fn answer(&self, provenance: bool) -> Vec<u8> {
        serde_json::to_vec(&if provenance {
            json!({"source_sha":self.options.source_sha})
        } else {
            self.identity.clone()
        })
        .unwrap()
    }
    fn export(&self) -> Result<Value, String> {
        export_with::<DeliveryGame>(&self.options, notices, |_, _, p| Ok(self.answer(p)))
    }
    fn clean_failure(&self) {
        assert!(!self.options.output.exists());
        let parent = self.options.output.parent().unwrap();
        assert!(!fs::read_dir(parent).unwrap().any(|p| p
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".orr-static-bundle-")));
    }
}

#[test]
fn deterministic_receipt_and_exact_inventory_without_source_paths() {
    let (first, second) = (Fixture::new(), Fixture::new());
    let a = first.export().unwrap();
    assert_eq!(a, second.export().unwrap());
    assert_eq!(a["target"], TARGET);
    assert_eq!(a["identity"], first.identity);
    let paths: Vec<_> = a["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["path"].as_str().unwrap(), f["mode"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        paths,
        [
            ("bin/standalone.exe", 0),
            ("licenses/LICENSES.txt", 0),
            ("run-game.cmd", 0),
            ("scene/game.scene.yaml", 0)
        ]
    );
    assert!(!a
        .to_string()
        .contains(first.root.path().file_name().unwrap().to_str().unwrap()));
    assert_eq!(
        fs::read(first.options.output.join("run-game.cmd")).unwrap(),
        LAUNCHER.as_bytes()
    );
    assert_eq!(
        fs::read(first.options.output.join("bundle.json")).unwrap(),
        fs::read(second.options.output.join("bundle.json")).unwrap()
    );
}

#[test]
fn wrong_hash_image_scene_identity_or_revision_never_publishes() {
    for case in 0..5 {
        let mut f = Fixture::new();
        match case {
            0 => f.options.runtime_sha256 = "0".repeat(64),
            1 => {
                fs::write(&f.options.runtime, b"\x7fELF not a PE").unwrap();
                f.options.runtime_sha256 = hash(b"\x7fELF not a PE");
            }
            2 => fs::write(&f.options.scene, b"not a valid scene").unwrap(),
            3 => f.identity = json!({}),
            _ => f.options.source_sha = "b".repeat(40),
        }
        let result = export_with::<DeliveryGame>(&f.options, notices, |_, _, p| {
            assert!(case > 2, "invalid inputs must not execute code");
            Ok(if p && case == 4 {
                b"{}".to_vec()
            } else {
                f.answer(p)
            })
        });
        assert!(result.is_err(), "case {case}");
        f.clean_failure();
    }
}

#[test]
fn source_or_stage_changes_leave_nothing_behind() {
    for case in 0..5 {
        let f = Fixture::new();
        let result = export_with::<DeliveryGame>(&f.options, notices, |binary, _, p| {
            if p {
                let stage = binary.parent().unwrap().parent().unwrap();
                match case {
                    0 => fs::write(&f.options.runtime, b"source mutation").unwrap(),
                    1 => fs::write(stage.join("unexpected"), b"dirty").unwrap(),
                    2 => fs::write(binary, b"binary mutation").unwrap(),
                    3 => fs::create_dir(binary.parent().unwrap().join("empty")).unwrap(),
                    _ => junction(&stage.join("linked"), &stage.join("scene")),
                }
            }
            Ok(f.answer(p))
        });
        assert!(result.is_err(), "case {case}");
        f.clean_failure();
    }
}

#[test]
fn existing_and_racing_destinations_remain_untouched() {
    for preexisting in [true, false] {
        let f = Fixture::new();
        let occupy = || {
            fs::create_dir(&f.options.output).unwrap();
            fs::write(f.options.output.join("sentinel"), b"keep").unwrap();
        };
        if preexisting {
            occupy();
        }
        assert!(export_with::<DeliveryGame>(&f.options, notices, |_, _, p| {
            if p {
                occupy();
            }
            Ok(f.answer(p))
        })
        .is_err());
        assert_eq!(fs::read_dir(&f.options.output).unwrap().count(), 1);
        assert_eq!(
            fs::read(f.options.output.join("sentinel")).unwrap(),
            b"keep"
        );
    }
}

fn junction(link: &Path, target: &Path) {
    // `mklink` does not accept verbatim paths.
    let plain = |p: &Path| p.to_str().unwrap().trim_start_matches(r"\\?\").to_owned();
    let status = Command::new("cmd")
        .args(["/C", "mklink", "/J", &plain(link), &plain(target)])
        .output()
        .unwrap();
    assert!(status.status.success(), "{status:?}");
}

#[test]
fn snapshots_and_outputs_reject_junctions_hardlinks_and_bad_names() {
    let f = Fixture::new();
    let folder = f.options.scene.parent().unwrap().to_owned();
    assert!(Snapshot::read(&f.options.scene, 1).is_err());
    assert!(Snapshot::read(&folder, MAX_BINARY_BYTES).is_err());
    assert!(Snapshot::read(&folder.join("../escape"), MAX_BINARY_BYTES).is_err());

    let link = f.root.path().join("junction");
    junction(&link, &folder);
    assert!(Snapshot::read(&link.join("original.scene.yaml"), MAX_SCENE_BYTES).is_err());
    assert!(output_path(&link.join("bundle")).is_err());
    assert!(output_path(&link).is_err());

    fs::hard_link(&f.options.runtime, folder.join("alias.exe")).unwrap();
    assert!(Snapshot::read(&f.options.runtime, MAX_BINARY_BYTES).is_err());

    for name in ["bundle.", "bundle ", "a:stream", "CON", "x/../bundle"] {
        assert!(output_path(&folder.join(name)).is_err(), "{name}");
    }
    assert!(output_path(Path::new(r"\\server\share\bundle")).is_err());
    assert!(output_path(&folder.join("새 묶음")).is_ok());
}

#[test]
fn launcher_refuses_arguments() {
    let tmp = tempfile::tempdir().unwrap();
    let launcher = tmp.path().join("run-game.cmd");
    fs::write(&launcher, LAUNCHER).unwrap();
    for argument in ["--scene", "delivery", "--record"] {
        let status = Command::new(&launcher)
            .arg(argument)
            .output()
            .unwrap()
            .status;
        assert_eq!(status.code(), Some(2), "{argument}");
    }
}
