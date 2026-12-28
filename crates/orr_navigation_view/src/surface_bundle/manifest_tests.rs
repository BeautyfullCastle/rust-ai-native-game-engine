#[path = "../../tests/support/surface_fixture.rs"]
mod support;
use super::*;
use crate::surface_bundle::{verify_bundle, MANIFEST_PATH};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
};
const YAML: &str = include_str!("../../../../scenes/navigation_point.scene.yaml");
const TERRAIN: &[u8] = include_bytes!("../../../../scenes/navigation/point_demo.orrt");
struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("bundle");
        fs::create_dir_all(root.join("project/navigation")).unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        for (name, bytes, mode) in [
            (SCENE_PATH, YAML.as_bytes(), 0o644),
            ("project/navigation/point_demo.orrt", TERRAIN, 0o644),
            (RUNTIME_PATH, b"fixture runtime snapshot".as_slice(), 0o755),
            (LAUNCHER_PATH, LAUNCHER, 0o755),
        ] {
            fs::write(root.join(name), bytes).unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
        }
        let surface = support::surface(support::RELATIVE, support::RELATIVE)
            .to_bytes()
            .unwrap();
        fs::write(
            root.join("project/navigation/point_demo.orrt.surface.json"),
            &surface,
        )
        .unwrap();
        fs::set_permissions(
            root.join("project/navigation/point_demo.orrt.surface.json"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        notices::write(&root);
        let f = Self { _temp: temp, root };
        let manifest = f.manifest();
        f.write(&manifest);
        f
    }
    fn manifest(&self) -> Manifest {
        let player = SurfacePlayer::open(&self.root.join(SCENE_PATH)).unwrap();
        Manifest::from_snapshots(
            &Snapshot::read(&self.root.join(SCENE_PATH), MAX_SCENE).unwrap(),
            "navigation/point_demo.orrt",
            &Snapshot::read(
                &self.root.join("project/navigation/point_demo.orrt"),
                orr_terrain::MAX_FILE_BYTES,
            )
            .unwrap(),
            &Snapshot::read(
                &self
                    .root
                    .join("project/navigation/point_demo.orrt.surface.json"),
                8 * 1024 * 1024,
            )
            .unwrap(),
            &Snapshot::read(&self.root.join(RUNTIME_PATH), MAX_RUNTIME).unwrap(),
            Some(" user-revision-claim ".into()),
            &player,
        )
        .unwrap()
    }
    fn write(&self, manifest: &Manifest) {
        fs::write(self.root.join(MANIFEST_PATH), manifest.encode().unwrap()).unwrap();
        fs::set_permissions(
            self.root.join(MANIFEST_PATH),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
    }
}
#[test]
fn closed_bundle_matches_initial_state_and_normalizes_published_modes() {
    let f = Fixture::new();
    let player = verify_bundle(&f.root, None).unwrap();
    let manifest = f.manifest();
    assert_eq!(manifest.payload.initial_checksum, player.checksum());
    assert_eq!(
        manifest.payload.source_revision.as_deref(),
        Some("user-revision-claim")
    );
    assert_eq!(
        Manifest::parse(&manifest.encode().unwrap()).unwrap(),
        manifest
    );
    assert!(verify_bundle(&f.root, Some(&f.root.join(RUNTIME_PATH))).is_ok());
    assert!(verify_bundle(&f.root, Some(&f.root.join(LAUNCHER_PATH))).is_err());
    fs::set_permissions(f.root.join(RUNTIME_PATH), fs::Permissions::from_mode(0o700)).unwrap();
    let constructed = f.manifest();
    assert_eq!(constructed.payload.files[3].mode, 0o755);
    assert!(verify_bundle(&f.root, None).is_err());
}
#[test]
fn license_notices_are_listed_and_cannot_be_left_out_moved_or_changed() {
    let f = Fixture::new();
    let text = fs::read_to_string(f.root.join("licenses/LICENSES.txt")).unwrap();
    assert!(text.contains("\nserde_json ") && text.contains("PolyForm Noncommercial"));
    assert_eq!(f.manifest().payload.files[5].path, "licenses/LICENSES.txt");
    let refused = |change: &dyn Fn(&mut Vec<Descriptor>)| {
        let mut manifest = f.manifest();
        change(&mut manifest.payload.files);
        manifest.content_sha256 = digest(&manifest.payload).unwrap();
        manifest.validate().is_err() && Manifest::parse(&serde_json::to_vec(&manifest).unwrap()).is_err()
    };
    assert!(!refused(&|_| ()));
    assert!(refused(&|files| files.truncate(5)));
    assert!(refused(&|files| files[5].path = "licenses/other.txt".into()));
    assert!(refused(&|files| files[5].role = Role::Scene));
    assert!(refused(&|files| files[5].bytes = notices::MAX_BYTES + 1));
    fs::write(f.root.join("licenses/LICENSES.txt"), "none").unwrap();
    assert!(verify_bundle(&f.root, None).is_err());
}
#[test]
fn duplicate_unknown_sequence_and_hash_tampering_are_refused() {
    let f = Fixture::new();
    let original = String::from_utf8(f.manifest().encode().unwrap()).unwrap();
    for text in [
        original.replacen("\"version\": 2", "\"version\": 2, \"version\": 2", 1),
        original.replacen("\"path\":", "\"unknown\": 4, \"path\":", 1),
        original.replacen("\"version\": 2", "\"version\": 1", 1),
    ] {
        assert!(Manifest::parse(text.as_bytes()).is_err());
    }
    let mut value: serde_json::Value = serde_json::from_str(&original).unwrap();
    value["payload"]["files"][0]["sha256"] = "0".repeat(64).into();
    assert!(Manifest::parse(&serde_json::to_vec(&value).unwrap()).is_err());
    value["payload"] = serde_json::json!([]);
    assert!(Manifest::parse(&serde_json::to_vec(&value).unwrap()).is_err());
    assert!(Manifest::parse(b"[]").is_err());
}
#[test]
fn exact_inventory_and_snapshot_recheck_reject_extra_missing_symlink_and_changes() {
    let f = Fixture::new();
    let snapshot = Snapshot::read(&f.root.join(SCENE_PATH), MAX_SCENE).unwrap();
    fs::write(f.root.join(SCENE_PATH), format!("{YAML}# mutation\n")).unwrap();
    assert!(snapshot.recheck().is_err());
    assert!(verify_bundle(&f.root, None).is_err());
    fs::write(f.root.join(SCENE_PATH), YAML).unwrap();
    fs::create_dir(f.root.join("extra-empty")).unwrap();
    assert!(verify_bundle(&f.root, None).is_err());
    fs::remove_dir(f.root.join("extra-empty")).unwrap();
    fs::write(f.root.join("extra"), b"extra").unwrap();
    assert!(verify_bundle(&f.root, None).is_err());
    fs::remove_file(f.root.join("extra")).unwrap();
    fs::remove_file(f.root.join(LAUNCHER_PATH)).unwrap();
    assert!(verify_bundle(&f.root, None).is_err());
    symlink(RUNTIME_PATH, f.root.join(LAUNCHER_PATH)).unwrap();
    assert!(verify_bundle(&f.root, None).is_err());
}
#[test]
fn descriptor_path_collision_traversal_and_initial_checksum_mismatch_fail() {
    let f = Fixture::new();
    for path in [
        "../escape.orrt",
        "project/../escape.orrt",
        "project/game.scene.yaml/child.orrt",
        "/absolute.orrt",
    ] {
        let mut manifest = f.manifest();
        manifest.payload.files[1].path = path.into();
        manifest.content_sha256 = digest(&manifest.payload).unwrap();
        assert!(manifest.validate().is_err(), "{path}");
    }
    let mut manifest = f.manifest();
    manifest.payload.initial_checksum ^= 1;
    manifest.content_sha256 = digest(&manifest.payload).unwrap();
    f.write(&manifest);
    assert!(verify_bundle(&f.root, None).is_err());
}
#[test]
fn launcher_and_manifest_mode_are_bound_and_no_source_claim_is_authority() {
    let f = Fixture::new();
    let mut manifest = f.manifest();
    manifest.payload.source_revision = Some("claim does not authorize other bytes".into());
    manifest.content_sha256 = digest(&manifest.payload).unwrap();
    f.write(&manifest);
    assert!(verify_bundle(&f.root, None).is_ok());
    fs::write(f.root.join(LAUNCHER_PATH), b"#!/bin/sh\nexit 0\n").unwrap();
    assert!(verify_bundle(&f.root, None).is_err());
    fs::write(f.root.join(LAUNCHER_PATH), LAUNCHER).unwrap();
    fs::set_permissions(
        f.root.join(MANIFEST_PATH),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert!(verify_bundle(&f.root, None).is_err());
}

#[test]
fn surface_payload_missing_tampered_rebound_or_wrong_profile_is_refused() {
    let f = Fixture::new();
    let path = f
        .root
        .join("project/navigation/point_demo.orrt.surface.json");
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, b"{}").unwrap();
    assert!(verify_bundle(&f.root, None).is_err());
    fs::write(&path, &bytes).unwrap();
    let mut manifest = f.manifest();
    manifest.payload.files[2].path = "project/other.orrt.surface.json".into();
    manifest.content_sha256 = digest(&manifest.payload).unwrap();
    assert!(manifest.validate().is_err());
    let original = String::from_utf8(f.manifest().encode().unwrap()).unwrap();
    assert!(Manifest::parse(
        original
            .replace("NavigationYard3DSurfacePointV2", "NavigationYard3DPointV1")
            .as_bytes()
    )
    .is_err());
    fs::rename(&path, f.root.join("hidden")).unwrap();
    assert!(verify_bundle(&f.root, None).is_err());
}
/// A terrain-patrol build refuses the legacy surface bundle on purpose
/// (`SavedSource::capture`); check that refusal instead of the binding.
fn refused_under_terrain_patrol(scene: &std::path::Path) -> bool {
    if !orr_games::navigation_yard3d_game::TERRAIN_PATROL_ENABLED {
        return false;
    }
    let error = crate::surface_bundle::SavedSource::capture(scene)
        .err()
        .expect("terrain patrol must refuse the legacy surface bundle");
    assert!(error.contains("terrain patrol"), "{error}");
    true
}
#[test]
fn saved_source_binds_surface_bytes_and_identity() {
    let temp = tempfile::tempdir().unwrap();
    let scene = support::fixture(temp.path());
    if refused_under_terrain_patrol(&scene) {
        return;
    }
    let source = crate::surface_bundle::SavedSource::capture(&scene).unwrap();
    let sidecar = temp
        .path()
        .join(format!("{}.surface.json", support::RELATIVE));
    let bytes = fs::read(&sidecar).unwrap();
    assert_eq!(source.surface_bytes(), bytes);
    fs::write(
        &sidecar,
        support::surface(support::RELATIVE, "other/asset")
            .to_bytes()
            .unwrap(),
    )
    .unwrap();
    assert!(source.recheck().is_err());
    assert!(SurfacePlayer::open(&scene).is_err());
    fs::write(
        &sidecar,
        support::surface("other/path.orrt", support::RELATIVE)
            .to_bytes()
            .unwrap(),
    )
    .unwrap();
    assert!(SurfacePlayer::open(&scene).is_err());
    fs::write(&sidecar, bytes).unwrap();
    fs::remove_file(&sidecar).unwrap();
    assert!(SurfacePlayer::open(&scene).is_err());
}

#[test]
fn runtime_and_surface_bounds_and_typed_stale_source_are_not_bypassed() {
    let f = Fixture::new();
    for (index, bound) in [(2, 8 * 1024 * 1024), (3, 64 * 1024 * 1024)] {
        let mut manifest = f.manifest();
        manifest.payload.files[index].bytes = bound + 1;
        manifest.content_sha256 = digest(&manifest.payload).unwrap();
        assert!(manifest.validate().is_err());
    }
    let source_root = tempfile::tempdir().unwrap();
    let scene = support::fixture(source_root.path());
    if refused_under_terrain_patrol(&scene) {
        return;
    }
    let source = crate::surface_bundle::SavedSource::capture(&scene).unwrap();
    fs::write(
        source_root
            .path()
            .join(format!("{}.surface.json", support::RELATIVE)),
        b"changed",
    )
    .unwrap();
    let request = crate::surface_bundle::export::ExportRequest {
        runtime: source_root.path().join("missing-runtime"),
        runtime_sha256: "0".repeat(64),
        output: source_root.path().join("must-not-exist"),
        trusted_runtime: true,
        source_revision: None,
    };
    assert!(
        crate::surface_bundle::export::export_for_source(&request, &source)
            .unwrap_err()
            .contains("snapshot changed")
    );
    assert!(!request.output.exists());
}
