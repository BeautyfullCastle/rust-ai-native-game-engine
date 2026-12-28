use super::*;
use crate::delivery::DeliveryGame;
use std::os::unix::fs::symlink;
use std::thread;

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
        let runtime = root.path().join("delivery-player");
        let mut elf = vec![0u8; 64];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16] = 3;
        elf[18] = 62;
        elf[52] = 64;
        write_new(&runtime, &elf, 0o755).unwrap();
        let scene = root.path().join("original.scene.yaml");
        write_new(&scene, crate::delivery::SCENE.as_bytes(), 0o644).unwrap();
        let identity = admit::<DeliveryGame>(crate::delivery::SCENE)
            .unwrap()
            .identity()
            .clone();
        let options = Options {
            runtime,
            runtime_sha256: hash(&elf),
            scene,
            output: root.path().join("new bundle"),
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
    fn clean_failure(&self) {
        assert!(!self.options.output.exists());
        assert!(!fs::read_dir(self.root.path()).unwrap().any(|p| p
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".orr-static-bundle-")));
        assert_eq!(
            fs::read(&self.options.scene).unwrap(),
            crate::delivery::SCENE.as_bytes()
        );
    }
}
#[test]
fn deterministic_receipt_and_exact_inventory_without_source_paths() {
    let first = Fixture::new();
    let second = Fixture::new();
    let a = export_with::<DeliveryGame>(&first.options, notices, |_, _, p| Ok(first.answer(p))).unwrap();
    let b =
        export_with::<DeliveryGame>(&second.options, notices, |_, _, p| Ok(second.answer(p))).unwrap();
    assert_eq!(a, b);
    assert_eq!(a["identity"], first.identity);
    let paths: Vec<_> = a["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["bin/standalone", "licenses/LICENSES.txt", "run-game", "scene/game.scene.yaml"]);
    assert_eq!(fs::read(first.options.output.join("licenses/LICENSES.txt")).unwrap(), b"terms\n");
    assert!(!a.to_string().contains(first.root.path().to_str().unwrap()));
    assert_eq!(
        fs::read(first.options.output.join("scene/game.scene.yaml")).unwrap(),
        crate::delivery::SCENE.as_bytes()
    );
    assert_eq!(
        fs::metadata(first.options.output.join("bin/standalone"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o755
    );
    assert_eq!(
        fs::read(first.options.output.join("bundle.json")).unwrap(),
        fs::read(second.options.output.join("bundle.json")).unwrap()
    );
}
#[test]
fn fractional_scene_exports_successfully_with_analysis_of_copied_scene() {
    for (start, goal, current, origin) in [
        ("[0, 0]", "[4, 0]", true, true),
        ("[-0.5, 0.25]", "[4, 0]", false, true),
        ("[1.5, -0.25]", "[3.5, 1.75]", true, false),
        ("[0, 0]", "[4.5, 0]", false, false),
    ] {
        let mut fixture = Fixture::new();
        let scene = crate::delivery::SCENE
            .replace("position: [0, 0]", &format!("position: {start}"))
            .replace("goal: [4, 0]", &format!("goal: {goal}"));
        fs::write(&fixture.options.scene, &scene).unwrap();
        fixture.identity = admit::<DeliveryGame>(&scene).unwrap().identity().clone();
        let receipt =
            export_with::<DeliveryGame>(&fixture.options, notices, |_, _, p| Ok(fixture.answer(p)))
                .unwrap();
        let copied =
            fs::read_to_string(fixture.options.output.join("scene/game.scene.yaml")).unwrap();
        assert_eq!(copied, scene);
        let admitted = admit::<DeliveryGame>(&copied).unwrap();
        assert_eq!(receipt["reachability"], admitted.reachability_report());
        assert_eq!(receipt["reachability"]["current_to_goal"], current);
        assert_eq!(receipt["reachability"]["origin_to_goal"], origin);
        assert_eq!(receipt["identity"], *admitted.identity());
        assert!(receipt["identity"].get("reachability").is_none());
    }
}

#[test]
fn missing_license_notices_never_publish() {
    let f = Fixture::new();
    let query = |_: &Path, _: &Path, _| panic!("the runtime must not run");
    let failed = export_with::<DeliveryGame>(&f.options, || Err("no cargo".into()), query);
    assert_eq!(failed.unwrap_err(), "no cargo");
    f.clean_failure();
}

#[test]
fn notices_of_a_package_name_the_engine_and_its_crates() {
    let files = licenses(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))).unwrap();
    assert_eq!(files[0].0, "licenses/LICENSES.txt");
    let text = std::str::from_utf8(&files[0].1).unwrap();
    for part in ["\norr_session ", "\nwinit ", "\nbytemuck ", "PolyForm Noncommercial License", "Required Notice:"] {
        assert!(text.contains(part), "'{part}' is missing");
    }
    assert!(!text.contains(env!("CARGO_MANIFEST_DIR")), "a folder of the builder is in the notices");
    assert!(licenses(Path::new("missing/Cargo.toml")).unwrap_err().starts_with("cannot collect the license notices: "));
}

#[test]
fn unsupported_bundle_omits_optional_analysis() {
    use crate::switchboard::SwitchGame;
    let mut fixture = Fixture::new();
    fs::write(&fixture.options.scene, crate::switchboard::SCENE).unwrap();
    fixture.identity = admit::<SwitchGame>(crate::switchboard::SCENE)
        .unwrap()
        .identity()
        .clone();
    let receipt =
        export_with::<SwitchGame>(&fixture.options, notices, |_, _, p| Ok(fixture.answer(p))).unwrap();
    assert!(receipt.get("reachability").is_none());
    assert_eq!(receipt["identity"], fixture.identity);
}

#[test]
fn wrong_identity_or_compile_revision_never_publishes() {
    for wrong_provenance in [false, true] {
        let f = Fixture::new();
        assert!(export_with::<DeliveryGame>(&f.options, notices, |_, _, p| Ok(
            if p == wrong_provenance {
                b"{}".to_vec()
            } else {
                f.answer(p)
            }
        ))
        .is_err());
        f.clean_failure();
    }
}
#[test]
fn wrong_hash_mode_architecture_and_invalid_initial_scene_rejected() {
    for case in 0..6 {
        let mut f = Fixture::new();
        match case {
            0 => f.options.runtime_sha256 = "0".repeat(64),
            1 => fs::set_permissions(&f.options.runtime, fs::Permissions::from_mode(0o644))
                .unwrap(),
            2 => fs::set_permissions(&f.options.runtime, fs::Permissions::from_mode(0o777))
                .unwrap(),
            3 => {
                let mut bytes = fs::read(&f.options.runtime).unwrap();
                bytes[18] = 183;
                fs::write(&f.options.runtime, &bytes).unwrap();
                f.options.runtime_sha256 = hash(&bytes);
            }
            4 => {
                fs::write(&f.options.scene, b"not a valid scene").unwrap();
            }
            _ => {
                fs::write(
                    &f.options.scene,
                    crate::delivery::SCENE.replace("won: 0", "won: 1"),
                )
                .unwrap();
            }
        }
        assert!(export_with::<DeliveryGame>(&f.options, notices, |_, _, _| panic!(
            "invalid inputs must not execute code"
        ))
        .is_err());
        assert!(!f.options.output.exists());
    }
}
#[test]
fn source_mutation_dirty_stage_and_staged_mutation_rejected() {
    for case in 0..4 {
        let f = Fixture::new();
        assert!(export_with::<DeliveryGame>(&f.options, notices, |binary, _, p| {
            if p {
                match case {
                    0 => {
                        fs::write(&f.options.runtime, b"source mutation").unwrap();
                    }
                    1 => {
                        fs::write(
                            binary
                                .parent()
                                .unwrap()
                                .parent()
                                .unwrap()
                                .join("unexpected"),
                            b"dirty",
                        )
                        .unwrap();
                    }
                    2 => {
                        fs::write(binary, b"binary mutation").unwrap();
                    }
                    _ => {
                        fs::set_permissions(binary, fs::Permissions::from_mode(0o777)).unwrap();
                    }
                }
            }
            Ok(f.answer(p))
        })
        .is_err());
        f.clean_failure();
    }
}
#[test]
fn existing_and_racing_destinations_remain_untouched() {
    for preexisting in [true, false] {
        let f = Fixture::new();
        if preexisting {
            fs::create_dir(&f.options.output).unwrap();
            fs::write(f.options.output.join("sentinel"), b"keep").unwrap();
        }
        assert!(export_with::<DeliveryGame>(&f.options, notices, |_, _, p| {
            if p {
                fs::create_dir(&f.options.output).unwrap();
                fs::write(f.options.output.join("sentinel"), b"keep").unwrap();
            }
            Ok(f.answer(p))
        })
        .is_err());
        assert_eq!(
            fs::read(f.options.output.join("sentinel")).unwrap(),
            b"keep"
        );
        assert_eq!(fs::read_dir(&f.options.output).unwrap().count(), 1);
    }
}
#[test]
fn snapshots_reject_symlinks_hardlinks_special_files_and_bounds() {
    let f = Fixture::new();
    let alias = f.root.path().join("alias");
    symlink(&f.options.runtime, &alias).unwrap();
    assert!(Snapshot::read(&alias, MAX_BINARY_BYTES).is_err());
    fs::remove_file(&alias).unwrap();
    fs::hard_link(&f.options.runtime, &alias).unwrap();
    assert!(Snapshot::read(&alias, MAX_BINARY_BYTES).is_err());
    assert!(Snapshot::read(&f.options.scene, 1).is_err());
    assert!(Snapshot::read(Path::new("/dev/null"), MAX_BINARY_BYTES).is_err());
    assert!(Snapshot::read(&f.root.path().join("../escape"), MAX_BINARY_BYTES).is_err());
    let dirlink = f.root.path().join("dirlink");
    symlink(f.root.path(), &dirlink).unwrap();
    assert!(Snapshot::read(&dirlink.join("original.scene.yaml"), MAX_SCENE_BYTES).is_err());
}
#[test]
fn stage_symlink_and_added_empty_directory_rejected() {
    for linked in [true, false] {
        let f = Fixture::new();
        assert!(export_with::<DeliveryGame>(&f.options, notices, |binary, _, p| {
            if p {
                if linked {
                    fs::remove_file(binary).unwrap();
                    symlink(&f.options.runtime, binary).unwrap();
                } else {
                    fs::create_dir(binary.parent().unwrap().join("empty")).unwrap();
                }
            }
            Ok(f.answer(p))
        })
        .is_err());
        f.clean_failure();
    }
}
#[test]
fn bounded_process_rejects_overflow_timeout_and_failure() {
    for (script, timeout, bound) in [
        ("printf 123456789", Duration::from_secs(1), 4),
        ("sleep 2", Duration::from_millis(20), 64),
        ("exit 7", Duration::from_secs(1), 64),
    ] {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        assert!(run_bounded(&mut command, timeout, bound).is_err());
    }
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "printf ok"]);
    assert_eq!(
        run_bounded(&mut command, Duration::from_secs(1), 64).unwrap(),
        b"ok"
    );
}
#[test]
fn process_group_cleanup_covers_inherited_redirected_and_timeout_descendants() {
    for mode in ["inherited", "redirected", "timeout"] {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("marker");
        let pid_file = tmp.path().join("pid");
        let script = match mode {
            "redirected" => "(sleep 1; printf survived > \"$1\") >/dev/null 2>&1 & printf '%s' \"$!\" > \"$2\"; exit 0",
            "timeout" => "(sleep 1; printf survived > \"$1\") & printf '%s' \"$!\" > \"$2\"; wait",
            _ => "(sleep 1; printf survived > \"$1\") & printf '%s' \"$!\" > \"$2\"; exit 0",
        };
        let mut command = Command::new("/bin/sh");
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args(["-c", script, "bundle-test"])
            .arg(&marker)
            .arg(&pid_file);
        let result = run_bounded(&mut command, Duration::from_millis(300), 1024);
        assert_eq!(result.is_err(), mode == "timeout", "{mode}: {result:?}");
        let pid = fs::read_to_string(pid_file).unwrap();
        thread::sleep(Duration::from_millis(1100));
        assert!(
            !marker.exists(),
            "{mode} descendant survived process-group cleanup"
        );
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
            assert!(
                stat.split_once(") ").unwrap().1.starts_with('Z'),
                "live descendant: {stat}"
            );
        }
    }
}
