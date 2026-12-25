use super::{
    MAX_HISTORY, Panel, document_frame_ready, parse_rotation, parse_surface, parse_transform,
    reported_scene_matches_request,
};
use crate::{backend::HostSpec, game::EditorGame, mesh_art::Snapshot, model::Mode};
use orr_package::Manifest;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

const STATIC_GLB: &[u8] = include_bytes!("../../../orr_model/tests/fixtures/model.glb");

fn static_package(root: &Path) -> PathBuf {
    let package_root = root.join("verified-static-package");
    fs::create_dir(&package_root).unwrap();
    fs::write(package_root.join("model.glb"), STATIC_GLB).unwrap();
    fs::write(package_root.join("LICENSE.txt"), b"Example license text\n").unwrap();
    let runtime = orr_package::Runtime::content_only();
    let manifest = Manifest {
        schema: 1,
        name: "verified-static".into(),
        version: "1.0.0".into(),
        engine: format!("={}", runtime.engine_version),
        capabilities: BTreeSet::from(["models".into()]),
        dependencies: BTreeMap::new(),
        files: BTreeSet::from(["LICENSE.txt".into(), "model.glb".into()]),
    };
    fs::write(
        package_root.join("orr.package.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    package_root
}

#[test]
fn transform_parser_accepts_finite_values_and_rejects_invalid_values() {
    let offset = ["-1.25".into(), "0".into(), "3.5".into()];
    assert_eq!(
        parse_transform(&offset, "0.75").unwrap(),
        ([-1.25, 0.0, 3.5], 0.75)
    );

    assert!(parse_transform(&["NaN".into(), "0".into(), "0".into()], "1").is_err());
    assert!(parse_transform(&["0".into(), "0".into(), "0".into()], "inf").is_err());
    assert!(parse_transform(&["bad".into(), "0".into(), "0".into()], "1").is_err());
}

#[test]
fn loading_saved_material_slots_retains_clean_panel_baseline() {
    let temporary = tempfile::tempdir().unwrap();
    let package = static_package(temporary.path());
    let original = Snapshot::from_package(&package, "model.glb", "LICENSE.txt", [7; 32]).unwrap();
    let mut slot = crate::mesh_material_slots::Settings::identity(
        0,
        &original.source_model_arc().source().materials[0],
    );
    slot.tint = [0.25, 0.75, 1.0, 1.0];
    let edited = original.with_material_slots(vec![slot]).unwrap();
    let mut panel = Panel {
        scene: Some(temporary.path().join("mesh.scene.yaml")),
        graph_revision: Some([7; 32]),
        ..Panel::default()
    };
    panel.copy_transform(&edited);
    panel.push_initial(Some(edited));

    assert_eq!(panel.material_slots_draft, vec![slot]);
    assert!(!panel.material_slots.dirty());
    assert!(!panel.dirty());
    assert!(!panel.unapplied_form_dirty());
}

#[test]
fn unapplied_material_slots_do_not_mutate_the_applied_snapshot() {
    let temporary = tempfile::tempdir().unwrap();
    let package = static_package(temporary.path());
    let original = Snapshot::from_package(&package, "model.glb", "LICENSE.txt", [7; 32]).unwrap();
    let bytes = original.encode_embedded("mesh.scene.yaml").unwrap();
    let mut slot = crate::mesh_material_slots::Settings::identity(
        0,
        &original.source_model_arc().source().materials[0],
    );
    slot.tint = [0.25, 0.75, 1.0, 1.0];
    let mut panel = Panel {
        scene: Some(temporary.path().join("mesh.scene.yaml")),
        graph_revision: Some([7; 32]),
        ..Panel::default()
    };
    panel.copy_transform(&original);
    panel.push_initial(Some(original));
    panel.material_slots_draft = vec![slot];

    assert!(panel.unapplied_form_dirty());
    assert_eq!(
        panel
            .current_snapshot()
            .unwrap()
            .encode_embedded("mesh.scene.yaml")
            .unwrap(),
        bytes
    );
}

#[test]
fn material_slots_follow_art_history_without_leaving_unapplied_fields() {
    let temporary = tempfile::tempdir().unwrap();
    let package = static_package(temporary.path());
    let original = Snapshot::from_package(&package, "model.glb", "LICENSE.txt", [7; 32]).unwrap();
    let mut slot = crate::mesh_material_slots::Settings::identity(
        0,
        &original.source_model_arc().source().materials[0],
    );
    slot.tint = [0.25, 0.75, 1.0, 1.0];
    let edited = original.clone().with_material_slots(vec![slot]).unwrap();
    let mut panel = Panel {
        scene: Some(temporary.path().join("mesh.scene.yaml")),
        graph_revision: Some([7; 32]),
        ..Panel::default()
    };
    panel.copy_transform(&original);
    panel.push_initial(Some(original));
    panel.push_state(Some(edited));
    assert_eq!(panel.material_slots_draft, vec![slot]);
    assert!(!panel.material_slots.dirty());
    assert!(!panel.unapplied_form_dirty());
    assert!(panel.dirty());

    panel.undo();
    assert!(panel.material_slots_draft.is_empty());
    assert!(!panel.material_slots.dirty());
    assert!(!panel.dirty());
    panel.redo();
    assert_eq!(panel.material_slots_draft, vec![slot]);
    assert!(!panel.material_slots.dirty());
    assert!(!panel.unapplied_form_dirty());
}

#[test]
fn applied_art_history_clears_candidates_before_empty_undo_and_redo() {
    let temporary = tempfile::tempdir().unwrap();
    let package = static_package(temporary.path());
    let snapshot = Snapshot::from_package(&package, "model.glb", "LICENSE.txt", [7; 32]).unwrap();
    let mut panel = Panel {
        scene: Some(temporary.path().join("mesh.scene.yaml")),
        graph_revision: Some([7; 32]),
        candidate: Some(snapshot.clone()),
        ..Panel::default()
    };
    panel.push_state(Some(snapshot.clone()));
    assert!(panel.candidate.is_none());
    panel.candidate = Some(snapshot.clone());
    panel.undo();
    assert!(panel.candidate.is_none());
    assert!(panel.current_snapshot().is_none());
    assert!(!panel.material_slots.dirty());
    assert!(!panel.dirty());
    panel.candidate = Some(snapshot);
    panel.redo();
    assert!(panel.candidate.is_none());
    assert!(panel.current_snapshot().is_some());
    assert!(!panel.material_slots.dirty());
    assert!(!panel.unapplied_form_dirty());
}

#[test]
fn reset_form_drops_unapplied_art_and_keeps_applied_art() {
    let temporary = tempfile::tempdir().unwrap();
    let package = static_package(temporary.path());
    let snapshot = Snapshot::from_package(&package, "model.glb", "LICENSE.txt", [7; 32]).unwrap();
    let mut panel = Panel {
        scene: Some(temporary.path().join("mesh.scene.yaml")),
        graph_revision: Some([7; 32]),
        ..Panel::default()
    };

    // Nothing was ever applied, so Undo cannot clear the loaded model.
    panel.reset_history(None, Some(0));
    panel.copy_transform(&snapshot);
    panel.candidate = Some(snapshot.clone());
    assert!(panel.pending_form());
    panel.reset_form();
    assert!(panel.candidate.is_none());
    assert!(!panel.pending_form());
    assert!(!panel.dirty());

    let applied = snapshot
        .clone()
        .with_transform([0.25, 0.5, 0.25], 0.5)
        .unwrap();
    panel.push_state(Some(applied));
    let (cursor, entries) = (panel.cursor, panel.history.len());
    panel.copy_transform(&snapshot);
    panel.candidate = Some(snapshot);
    panel.offset[0] = "9".into();
    panel.reset_form();
    assert!(!panel.pending_form());
    assert_eq!(panel.offset, ["0.25", "0.5", "0.25"]);
    assert_eq!(panel.scale, "0.5");
    assert_eq!((panel.cursor, panel.history.len()), (cursor, entries));
    assert!(panel.current_snapshot().is_some());
    assert!(panel.dirty(), "the applied art is still unsaved");
}

#[test]
fn rotation_parser_accepts_intrinsic_xyz_degrees_and_rejects_invalid_values() {
    let quaternion = parse_rotation(&["90".into(), "0".into(), "0".into()]).unwrap();
    let expected = std::f32::consts::FRAC_1_SQRT_2;
    assert!((quaternion[0] - expected).abs() < 1.0e-6);
    assert!(quaternion[1].abs() < 1.0e-6);
    assert!(quaternion[2].abs() < 1.0e-6);
    assert!((quaternion[3] - expected).abs() < 1.0e-6);

    assert!(parse_rotation(&["NaN".into(), "0".into(), "0".into()]).is_err());
    assert!(parse_rotation(&["0".into(), "inf".into(), "0".into()]).is_err());
    assert!(parse_rotation(&["360001".into(), "0".into(), "0".into()]).is_err());
    assert!(parse_rotation(&["bad".into(), "0".into(), "0".into()]).is_err());
}

#[test]
fn surface_parser_preserves_identity_and_validates_numeric_fields() {
    assert_eq!(
        parse_surface(
            false,
            "invalid",
            &["NaN".into(), "bad".into()],
            &["0".into(), "0".into()],
            "-1",
            &["bad".into(), "0".into(), "0".into()],
        )
        .unwrap(),
        None
    );
    assert_eq!(
        parse_surface(
            true,
            "0",
            &["0.25".into(), "-0.5".into()],
            &["2".into(), "0.5".into()],
            "1",
            &["0.5".into(), "0".into(), "-1".into()],
        )
        .unwrap(),
        Some(crate::mesh_surface::Settings {
            material: 0,
            uv_offset: [0.25, -0.5],
            uv_scale: [2.0, 0.5],
            uv_quarter_turns: 1,
            pivot: [0.5, 0.0, -1.0],
        })
    );
    assert!(
        parse_surface(
            true,
            "-1",
            &["0".into(), "0".into()],
            &["1".into(), "1".into()],
            "0",
            &["0".into(), "0".into(), "0".into()]
        )
        .is_err()
    );
    assert!(
        parse_surface(
            true,
            "0",
            &["NaN".into(), "0".into()],
            &["1".into(), "1".into()],
            "0",
            &["0".into(), "0".into(), "0".into()]
        )
        .is_err()
    );
}

#[test]
fn private_undo_redo_restores_agent_art_rotation_fields() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let source = static_package(&root);
    let first_rotation = crate::mesh_rotation::from_degrees([20.0, 35.0, -15.0]).unwrap();
    let second_rotation = crate::mesh_rotation::from_degrees([-45.0, 10.0, 75.0]).unwrap();
    let first = Snapshot::from_package(&source, "model.glb", "LICENSE.txt", [0x5a; 32])
        .unwrap()
        .with_rotation(first_rotation)
        .unwrap();
    let second = first.clone().with_rotation(second_rotation).unwrap();
    let mut panel = Panel::default();

    panel.push_state(Some(first.clone()));
    panel.saved_id = Some(panel.current_entry().unwrap().id);
    panel.push_state(Some(second.clone()));
    panel.undo();
    assert_quaternion_close(panel.current_snapshot().unwrap().rotation(), first_rotation);
    assert_quaternion_close(parse_rotation(&panel.rotation).unwrap(), first_rotation);

    panel.redo();
    assert_quaternion_close(
        panel.current_snapshot().unwrap().rotation(),
        second_rotation,
    );
    assert_quaternion_close(parse_rotation(&panel.rotation).unwrap(), second_rotation);
}

#[test]
fn route_facing_apply_undo_redo_and_sidecar_reopen_preserve_selection() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let source = static_package(&root);
    let scene = root.join("facing.scene.yaml");
    fs::write(&scene, b"scene\n").unwrap();
    let fixed = Snapshot::from_package(&source, "model.glb", "LICENSE.txt", [0x5a; 32]).unwrap();
    let route = fixed
        .clone()
        .with_facing(crate::mesh_facing::Facing::Route)
        .unwrap();
    let mut panel = Panel::default();

    panel.push_state(Some(fixed));
    panel.saved_id = Some(panel.current_entry().unwrap().id);
    assert!(!panel.dirty());
    panel.face_route_direction = true;
    assert!(panel.facing_form_dirty());
    assert!(panel.dirty());
    panel.face_route_direction = false;
    assert!(!panel.facing_form_dirty());
    assert!(!panel.dirty());
    panel.push_state(Some(route.clone()));
    assert!(panel.face_route_direction);
    assert!(panel.dirty());
    panel.undo();
    assert!(!panel.face_route_direction);
    panel.redo();
    assert!(panel.face_route_direction);
    assert_eq!(
        panel.current_snapshot().unwrap().facing(),
        crate::mesh_facing::Facing::Route
    );

    crate::mesh_art::save(&scene, Some(&route), None).unwrap();
    fs::rename(&source, root.join("hidden-package-source")).unwrap();
    let (reopened, _) = crate::mesh_art::load(&scene, [0x5a; 32]).unwrap().unwrap();
    assert_eq!(reopened.facing(), crate::mesh_facing::Facing::Route);
    assert!(reopened.encode_embedded("facing.scene.yaml").is_ok());
}

#[test]
fn workspace_save_detects_unapplied_art_fields_and_different_candidates() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().canonicalize().unwrap();
    let source = static_package(&root);
    let snapshot = Snapshot::from_package(&source, "model.glb", "LICENSE.txt", [0x5a; 32]).unwrap();
    let mut panel = Panel::default();
    panel.push_state(Some(snapshot.clone()));
    panel.saved_id = Some(panel.current_entry().unwrap().id);
    panel.scene = Some(root.join("workspace-art.scene.yaml"));
    panel.copy_transform(&snapshot);

    assert!(!panel.unapplied_form_dirty());
    panel.offset[0] = "0.5".into();
    assert!(panel.unapplied_form_dirty());
    panel.copy_transform(&snapshot);
    panel.candidate = Some(snapshot.clone());
    assert!(!panel.unapplied_form_dirty());
    panel.candidate = None;
    panel.tint[0] = "invalid".into();
    assert!(panel.unapplied_form_dirty());
    panel.copy_transform(&snapshot);
    panel.candidate =
        Some(Snapshot::from_package(&source, "model.glb", "LICENSE.txt", [0x5b; 32]).unwrap());
    assert!(panel.unapplied_form_dirty());

    for angles in [[17.0, 31.0, 53.0], [0.0, 90.0, 0.0], [0.0, -90.0, 0.0]] {
        let rotated = snapshot
            .clone()
            .with_rotation(crate::mesh_rotation::from_degrees(angles).unwrap())
            .unwrap();
        let mut rotated_panel = Panel::default();
        rotated_panel.push_state(Some(rotated.clone()));
        rotated_panel.saved_id = Some(rotated_panel.current_entry().unwrap().id);
        rotated_panel.scene = Some(root.join("rotated-art.scene.yaml"));
        rotated_panel.copy_transform(&rotated);
        rotated_panel.candidate = Some(rotated);
        assert!(!rotated_panel.unapplied_form_dirty());

        let applied_from_original_angles = snapshot
            .clone()
            .with_rotation(crate::mesh_rotation::from_degrees(angles).unwrap())
            .unwrap();
        let mut applied_panel = Panel::default();
        applied_panel.push_state(Some(applied_from_original_angles.clone()));
        applied_panel.saved_id = Some(applied_panel.current_entry().unwrap().id);
        applied_panel.scene = Some(root.join("applied-rotation.scene.yaml"));
        applied_panel.copy_transform(&applied_from_original_angles);
        applied_panel.rotation = angles.map(|angle| angle.to_string());
        applied_panel.candidate = Some(applied_from_original_angles);
        assert!(!applied_panel.unapplied_form_dirty());
        applied_panel.rotation[0] = (angles[0] + 0.25).to_string();
        assert!(applied_panel.unapplied_form_dirty());
    }
}

#[test]
fn private_undo_redo_restores_agent_art_surface_settings() {
    let temporary = tempfile::tempdir().unwrap();
    let source = static_package(&temporary.path().canonicalize().unwrap());
    let material = Snapshot::from_package(&source, "model.glb", "LICENSE.txt", [0x5a; 32])
        .unwrap()
        .material_choices()[0];
    let first_surface = crate::mesh_surface::Settings {
        material,
        uv_offset: [0.25, -0.5],
        uv_scale: [2.0, 0.5],
        uv_quarter_turns: 1,
        pivot: [0.5, 0.0, -1.0],
    };
    let second_surface = crate::mesh_surface::Settings {
        material,
        uv_offset: [-0.25, 0.75],
        uv_scale: [0.75, 1.5],
        uv_quarter_turns: 3,
        pivot: [-0.5, 0.25, 1.0],
    };
    let first = Snapshot::from_package(&source, "model.glb", "LICENSE.txt", [0x5a; 32])
        .unwrap()
        .with_surface(Some(first_surface))
        .unwrap();
    let second = first.clone().with_surface(Some(second_surface)).unwrap();
    let mut panel = Panel::default();

    panel.push_state(Some(first.clone()));
    panel.saved_id = Some(panel.current_entry().unwrap().id);
    panel.push_state(Some(second.clone()));
    panel.undo();
    assert_eq!(
        panel.current_snapshot().unwrap().surface(),
        Some(first_surface)
    );
    assert_eq!(
        parse_surface(
            panel.surface_enabled,
            &panel.surface_material,
            &panel.surface_uv_offset,
            &panel.surface_uv_scale,
            &panel.surface_quarter_turns,
            &panel.surface_pivot,
        )
        .unwrap(),
        Some(first_surface)
    );

    panel.redo();
    assert_eq!(
        panel.current_snapshot().unwrap().surface(),
        Some(second_surface)
    );
    assert_eq!(
        parse_surface(
            panel.surface_enabled,
            &panel.surface_material,
            &panel.surface_uv_offset,
            &panel.surface_uv_scale,
            &panel.surface_quarter_turns,
            &panel.surface_pivot,
        )
        .unwrap(),
        Some(second_surface)
    );
    assert_eq!(second.clone().with_surface(None).unwrap().surface(), None);
}

#[test]
fn art_tint_parser_and_undo_redo_preserve_snapshot_tint() {
    let first_tint = [0.5, 0.75, 1.0, 0.25];
    let second_tint = [1.0, 0.25, 0.5, 0.75];
    assert_eq!(
        super::parse_tint(&first_tint.map(|value| value.to_string())).unwrap(),
        first_tint
    );
    assert!(super::parse_tint(&["NaN".into(), "1".into(), "1".into(), "1".into()]).is_err());
    assert!(super::parse_tint(&["-0.1".into(), "1".into(), "1".into(), "1".into()]).is_err());

    let temporary = tempfile::tempdir().unwrap();
    let source = static_package(&temporary.path().canonicalize().unwrap());
    let first = Snapshot::from_package(&source, "model.glb", "LICENSE.txt", [0x5a; 32])
        .unwrap()
        .with_tint(first_tint)
        .unwrap();
    let second = first.clone().with_tint(second_tint).unwrap();
    let mut panel = Panel::default();
    panel.push_state(Some(first.clone()));
    panel.saved_id = Some(panel.current_entry().unwrap().id);
    panel.push_state(Some(second.clone()));
    panel.undo();
    assert_eq!(panel.current_snapshot().unwrap().tint(), first_tint);
    assert_eq!(super::parse_tint(&panel.tint).unwrap(), first_tint);
    panel.redo();
    assert_eq!(panel.current_snapshot().unwrap().tint(), second_tint);
    assert_eq!(super::parse_tint(&panel.tint).unwrap(), second_tint);
}

fn assert_quaternion_close(actual: [f32; 4], expected: [f32; 4]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1.0e-5);
    }
}

#[test]
fn undo_redo_tracks_saved_state_and_history_is_bounded() {
    let mut panel = Panel::default();
    assert!(!panel.dirty());

    panel.push_state(None);
    assert!(panel.dirty());
    panel.undo();
    assert!(!panel.dirty());
    panel.redo();
    assert!(panel.dirty());

    panel.undo();
    panel.push_state(None);
    assert!(panel.dirty());
    assert_eq!(panel.cursor + 1, panel.history.len());

    for _ in 0..MAX_HISTORY + 2 {
        panel.push_state(None);
    }
    assert_eq!(panel.history.len(), MAX_HISTORY);
    assert_eq!(panel.cursor + 1, panel.history.len());
    assert!(panel.dirty());
}

#[test]
fn reported_scene_must_match_requested_mesh_navigation_scene() {
    let requested = PathBuf::from(r"C:\workspace\mesh.scene.yaml");
    let spec = HostSpec::local_game(requested.clone(), EditorGame::MeshNavigation);

    assert!(reported_scene_matches_request(
        EditorGame::MeshNavigation,
        &spec,
        Some(&requested)
    ));
    assert!(!reported_scene_matches_request(
        EditorGame::MeshNavigation,
        &spec,
        Some(std::path::Path::new(r"C:\workspace\old.scene.yaml"))
    ));
    assert!(!reported_scene_matches_request(
        EditorGame::PhysGame,
        &spec,
        Some(&requested)
    ));

    let wrong_game = HostSpec::local_game(requested.clone(), EditorGame::PhysGame);
    assert!(!reported_scene_matches_request(
        EditorGame::MeshNavigation,
        &wrong_game,
        Some(&requested)
    ));
    let remote = HostSpec::Remote {
        url: "ws://localhost:7777".into(),
        token: None,
    };
    assert!(!reported_scene_matches_request(
        EditorGame::MeshNavigation,
        &remote,
        Some(&requested)
    ));
}

#[test]
fn reported_scene_path_accepts_canonical_equivalence() {
    let temporary = tempfile::tempdir().unwrap();
    let scene = temporary.path().join("mesh.scene.yaml");
    std::fs::write(&scene, b"scene").unwrap();
    let canonical_scene = scene.canonicalize().unwrap();
    let requested = temporary.path().join(".").join("mesh.scene.yaml");
    let spec = HostSpec::local_game(requested, EditorGame::MeshNavigation);

    assert!(reported_scene_matches_request(
        EditorGame::MeshNavigation,
        &spec,
        Some(&canonical_scene)
    ));
}

#[test]
fn edit_frame_must_match_state_but_play_frame_can_advance_between_state_polls() {
    let scene = PathBuf::from(r"C:\workspace\mesh.scene.yaml");
    let spec = HostSpec::local_game(scene.clone(), EditorGame::MeshNavigation);

    assert!(document_frame_ready(
        EditorGame::MeshNavigation,
        &spec,
        Some(&scene),
        Mode::Edit,
        true,
        7,
        7,
    ));
    assert!(!document_frame_ready(
        EditorGame::MeshNavigation,
        &spec,
        Some(&scene),
        Mode::Edit,
        true,
        7,
        8,
    ));
    assert!(!document_frame_ready(
        EditorGame::MeshNavigation,
        &spec,
        Some(&scene),
        Mode::Edit,
        false,
        7,
        7,
    ));
    assert!(document_frame_ready(
        EditorGame::MeshNavigation,
        &spec,
        Some(&scene),
        Mode::Play,
        true,
        7,
        8,
    ));
    assert!(!document_frame_ready(
        EditorGame::MeshNavigation,
        &spec,
        Some(&scene),
        Mode::Play,
        false,
        7,
        8,
    ));
}

#[cfg(feature = "mesh-hazards")]
#[test]
fn hazard_art_requires_exact_requested_profile_and_scene() {
    let scene = PathBuf::from("hazards.scene.yaml");
    let hazards = HostSpec::local_game(scene.clone(), EditorGame::MeshHazardsV1);
    let navigation = HostSpec::local_game(scene.clone(), EditorGame::MeshNavigation);
    assert!(reported_scene_matches_request(
        EditorGame::MeshHazardsV1,
        &hazards,
        Some(&scene)
    ));
    assert!(!reported_scene_matches_request(
        EditorGame::MeshHazardsV1,
        &navigation,
        Some(&scene)
    ));
    assert!(!reported_scene_matches_request(
        EditorGame::MeshNavigation,
        &hazards,
        Some(&scene)
    ));
    assert!(!reported_scene_matches_request(
        EditorGame::MeshHazardsV1,
        &hazards,
        Some(Path::new("other.yaml"))
    ));
}

#[cfg(feature = "mesh-hazards")]
#[test]
fn hazard_static_art_load_apply_save_and_restart_preserve_frame_state() {
    let temp = tempfile::tempdir().unwrap();
    let scene = temp.path().join("hazards.scene.yaml");
    let mut editor =
        crate::mesh_hazards_creator::prepare(&scene, &Default::default(), true).unwrap();
    let initial = editor.checksum();
    let package = static_package(temp.path());
    let mut panel = Panel::default();
    panel.sync(&editor);
    assert!(panel.can_edit(&editor));
    assert!(panel.matches_saved_sidecar(None));
    panel.package_root = package.display().to_string();
    panel.load_candidate();
    assert!(panel.play_blocker(&editor).unwrap().contains("Apply"));
    panel.license_acknowledged = true;
    panel.apply(&editor);
    assert!(panel.dirty());
    assert!(panel.play_blocker(&editor).is_some());
    panel.save(&editor);
    assert!(panel.error.is_none(), "{:?}", panel.error);
    let sha = panel.sidecar_sha.clone().unwrap();
    assert!(panel.matches_saved_sidecar(Some(&sha)));
    assert!(!panel.matches_saved_sidecar(Some("wrong")));
    assert_eq!(editor.checksum(), initial);
    assert!(panel.placement(&editor).is_some());
    panel.offset[0] = "1".into();
    assert!(panel.play_blocker(&editor).is_some());
    assert!(!panel.matches_saved_sidecar(Some(&sha)));
    panel.offset[0] = "0".into();
    assert!(panel.play_blocker(&editor).is_none());
    assert!(editor.start_play());
    editor.step(3);
    editor.sync();
    panel.sync(&editor);
    assert!(panel.placement(&editor).is_some());
    editor.stop().unwrap();
    editor.sync();
    panel.sync(&editor);
    assert!(editor.start_play());
    editor.sync();
    panel.sync(&editor);
    assert_eq!(editor.checksum(), initial);
    assert!(panel.placement(&editor).is_some());
    assert!(panel.matches_saved_sidecar(Some(&sha)));
}
