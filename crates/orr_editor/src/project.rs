//! Saved Arena project admission. This is a bounded, non-adversarial file-open
//! boundary, not a sandbox against concurrent hostile filesystem replacement.
//! All scene bytes and sprite assets are checked before any host or texture is
//! created. Package installation and lock authority stay in `orr_package`.
#[cfg(test)]
use crate::game::EditorGame;
use crate::{
    app::EditorApp,
    backend::HostSpec,
    editor::Editor,
    sprite_bindings::{self, Asset, Bindings},
};
pub use orr_sample::project::PreparedArenaScene;
#[cfg(test)]
use orr_sample::project::{MAX_SCENE_BYTES, MAX_SCENE_ENTITIES};
#[cfg(test)]
use std::fs;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

type PreparedSprites = (Bindings, BTreeMap<(String, String), Asset>);
/// Editor-specific startup adapter around the shared read-only candidate.
pub struct PreparedProject {
    root: PathBuf,
    scene: PreparedArenaScene,
    sprites: Option<PreparedSprites>,
    ui: Option<orr_sample::project::PreparedUi>,
    #[cfg(feature = "tilemap")]
    tilemap: Option<crate::tilemap_panel::TilemapPanel>,
    #[cfg(feature = "tilemap")]
    tilemap_asset: Option<(orr_sample::project_sprites::AssetKey, Asset)>,
}
impl PreparedProject {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, String> {
        #[cfg(feature = "tilemap")]
        let before = {
            let project = orr_package::Project::open(root.as_ref(), sprite_bindings::compiled_runtime()).map_err(|error| error.to_string())?;
            (project.root().to_path_buf(), project_files_stamp(project.root())?)
        };
        // This application's own opt-in is authoritative, even if another
        // dependency happens to unify orr_sample/game-ui into the build.
        let support = if cfg!(feature = "project-ui") {
            orr_sample::project::UiSupport::Supported
        } else {
            orr_sample::project::UiSupport::Unsupported
        };
        let prepared = orr_sample::project::PreparedProject::open_with_capabilities(
            root,
            sprite_bindings::compiled_runtime(),
            support,
            if cfg!(feature = "tilemap") { orr_sample::project::TilemapSupport::Supported } else { orr_sample::project::TilemapSupport::Unsupported },
        )?;
        let parts = prepared.into_presentation_parts();
        #[cfg(feature = "tilemap")]
        let tilemap = parts.tilemap.map(|tilemap| crate::tilemap_panel::TilemapPanel::prepare(&parts.root, parts.scene.path(), tilemap)).transpose()?;
        #[cfg(feature = "tilemap")]
        if before.0 != parts.root || before.1 != project_files_stamp(&parts.root)? {
            return Err("project manifest or active lock changed during editor tilemap admission".into());
        }
        let (root, scene, sprites, ui) = (parts.root, parts.scene, parts.sprites, parts.ui);
        let sprites = sprites.map(|s| (Bindings::from_document(s.path, s.document), s.assets));
        Ok(Self {
            root,
            scene,
            sprites,
            ui,
            #[cfg(feature = "tilemap")]
            tilemap,
            #[cfg(feature = "tilemap")]
            tilemap_asset: parts.tilemap_asset,
        })
    }
    pub fn ui(&self) -> Option<&orr_sample::project::PreparedUi> {
        self.ui.as_ref()
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn scene_path(&self) -> &Path {
        self.scene.path()
    }

    /// Uses the owned admitted scene bytes, never an unchecked startup re-read.
    pub fn host_spec(&self) -> HostSpec {
        HostSpec::PreparedArena {
            scene: self.scene.clone(),
            listen: None,
            debug_hooks: false,
        }
    }

    /// Restore decoded assets only after the caller connected the admitted host.
    /// Rechecks the live host identity/targets before installing presentation.
    /// GPU installation can fail; errors propagate without publishing or deleting files.
    pub fn into_app(
        self,
        mut editor: Editor,
        render_state: Option<egui_wgpu::RenderState>,
        ctx: &egui::Context,
    ) -> Result<EditorApp, String> {
        #[cfg(feature = "tilemap")]
        if self.tilemap.is_some() {
            if !editor.admitted_tilemap_scene_matches(&self.scene) {
                return Err("tilemap presentation host was replaced, loaded or saved after admission; reopen complete project".into());
            }
            validate_tilemap_host(&mut editor, self.scene.path(), self.sprites.as_ref().map(|(bindings, _)| bindings.document()))?;
        }
        #[cfg(not(feature = "tilemap"))]
        let _ = &mut editor;
        #[cfg(feature = "tilemap")]
        let tilemap_render_state = render_state.clone();
        let mut app = EditorApp::new(editor, render_state);
        #[cfg(feature = "project-ui")]
        if let Some(ui) = self.ui {
            app.project_ui = Some(crate::project_ui::Preview::install(ui, ctx));
        }
        if let Some((bindings, assets)) = self.sprites {
            app.sprites.install_prepared(ctx, bindings, assets);
        }
        #[cfg(feature = "tilemap")]
        if let Some(mut panel) = self.tilemap {
            panel.install_editor_identity(&app.editor)?;
            app.sprites.install_tilemap_asset(ctx, self.tilemap_asset);
            panel.install_renderer(tilemap_render_state.as_ref(), &app.sprites)?;
            app.tilemap = Some(panel);
        }
        Ok(app)
    }
}

/// Validate only presentation-sensitive current scene targets before Scene Save.
#[cfg(feature = "tilemap")]
pub(crate) fn validate_tilemap_host(
    editor: &mut Editor, expected_scene: &Path,
    sprites: Option<&orr_sample::project_sprites::Document>,
) -> Result<(), String> {
    if editor.game() != crate::game::EditorGame::Arena || !editor.spec().is_local() {
        return Err("tilemap requires its admitted local Arena host".into());
    }
    let state = editor.host_call("sim.state", serde_json::json!({}))?;
    let path = state.get("scene_path").and_then(serde_json::Value::as_str).ok_or("tilemap host has no saved scene path")?;
    if std::fs::canonicalize(path).map_err(|error| error.to_string())? != expected_scene {
        return Err("tilemap host scene differs from admitted project".into());
    }
    let answer = editor.host_call("scene.save", serde_json::json!({"write": false, "source": "doc"}))?;
    let text = answer.get("text").and_then(serde_json::Value::as_str).ok_or("host did not return authored scene text")?;
    if text.len() as u64 > orr_sample::project::MAX_SCENE_BYTES { return Err("authored scene exceeds saved-project limit".into()); }
    let scene = orr_reflect::Scene::parse(text, &orr_sample::project::arena_types()).map_err(|error| error.to_string())?;
    if scene.entities.len() > orr_sample::project::MAX_SCENE_ENTITIES { return Err("authored scene exceeds saved-project entity limit".into()); }
    if let Some(sprites) = sprites { orr_sample::project::validate_arena_sprite_targets(&scene, sprites)?; }
    Ok(())
}

#[cfg(feature = "tilemap")]
fn project_files_stamp(root: &Path) -> Result<[Option<Vec<u8>>; 2], String> {
    let read = |name: &str| -> Result<Option<Vec<u8>>, String> {
        let path = root.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(_) => orr_sample::project::read_regular(&path, 1024 * 1024).map(Some),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    };
    Ok([read("orr.project.json")?, read("orr.packages.lock.json")?])
}

/// Install an already-admitted Collect presentation without rereading project files.
#[cfg(feature="collect-dodge")]
pub fn install_collect_presentation(app: &mut EditorApp, mut project: orr_sample::collect_project::PreparedProject, ctx: &egui::Context) {
    #[cfg(feature="collect-audio")]
    if let Some(audio) = project.take_audio() {
        match crate::collect_audio_panel::Panel::new(audio, &mut app.editor) {
            Ok(panel) => app.collect_audio = Some(panel),
            Err(error) => app.editor.error(error),
        }
    }
    #[cfg(feature="collect-ui")]
    if let Some(ui) = project.take_ui() {
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("collect-authoring".into(), egui::FontData::from_owned(ui.font.clone()).into());
        for family in [egui::FontFamily::Proportional,egui::FontFamily::Monospace] { fonts.families.entry(family).or_default().insert(0,"collect-authoring".into()); }
        crate::theme::set_fonts(ctx, fonts);
        app.install_collect_ui_preview(&ui);
        app.collect_ui = Some(crate::collect_ui_panel::Panel::new(ui));
    }
    if let Some(sprites) = project.take_sprites() {
        app.sprites.install_prepared(ctx, Bindings::from_document(sprites.path, sprites.document), sprites.assets);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value as J};

    const SCENE: &str = "schema: orr.scene/1\nsingletons:\n  Score: { kills: [0,0,0,0,0,0,0,0] }\nentities:\n  e_00000001:\n    Position: { pos: [0,0] }\n    PlayerTag: { slot: 0 }\n";

    fn write_json(path: impl AsRef<Path>, value: &J) {
        fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    }
    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::write(root.join("arena.scene.yaml"), SCENE).unwrap();
        write_json(
            root.join("orr.project.json"),
            &json!({
                "schema":2,"engine":"*",
                "entry":{"game":"arena","scene":"arena.scene.yaml"}
            }),
        );
        dir
    }
    fn change_json(path: impl AsRef<Path>, edit: impl FnOnce(&mut J)) {
        let mut value = serde_json::from_slice(&fs::read(path.as_ref()).unwrap()).unwrap();
        edit(&mut value);
        write_json(path, &value);
    }
    fn add_sidecar(root: &Path, binding: bool) {
        change_json(root.join("orr.project.json"), |m| {
            m["entry"]["sprites"] = json!("view.json")
        });
        let mut document =
            json!({"version":2,"scene":"arena.scene.yaml","project":".","bindings":{}});
        if binding {
            document["bindings"]["e_00000001"] = json!({
                "package":"art","document":"sprite.json",
                "source":{"Locomotion":{"idle":"idle","walk":"walk"}},"units_per_pixel":0.1
            });
            document["camera_follow"] = json!("e_00000001");
        }
        write_json(root.join("view.json"), &document);
    }
    fn sprite() -> J {
        json!({"format":"orr_sprite","version":1,
        "atlas":{"image":"atlas.png","width":1,"height":1},
        "regions":[{"id":1,"x":0,"y":0,"width":1,"height":1}],
        "clips":[
            {"id":"idle","mode":"loop","frames":[{"region":1,"duration_ms":100}]},
            {"id":"walk","mode":"loop","frames":[{"region":1,"duration_ms":50}]}
        ]})
    }
    fn png() -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[255, 0, 0, 255])
                .unwrap();
        }
        bytes
    }
    fn install(root: &Path, capabilities: &[&str], document: J, image: &[u8]) -> PathBuf {
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        write_json(
            source.join("orr.package.json"),
            &json!({
                "schema":1,"name":"art","version":"1.0.0","engine":"*",
                "capabilities":capabilities,"files":["sprite.json","atlas.png"]
            }),
        );
        write_json(source.join("sprite.json"), &document);
        fs::write(source.join("atlas.png"), image).unwrap();
        let project = orr_package::Project::open_for_install(
            root,
            orr_package::Runtime::content_only().engine_version,
        )
        .unwrap();
        let lock = project.install(&[source]).unwrap();
        root.join(".orr/packages/objects")
            .join(&lock.packages["art"].digest)
    }
    fn error(root: &Path) -> String {
        match PreparedProject::open(root) {
            Ok(_) => panic!("invalid project was admitted"),
            Err(error) => error,
        }
    }

    #[test]
    fn metadata_only_or_missing_manifest_is_not_an_entry() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        write_json(
            root.join("orr.project.json"),
            &json!({"schema":1,"engine":"*"}),
        );
        assert!(error(&root).contains("metadata-only"));
        fs::remove_file(root.join("orr.project.json")).unwrap();
        assert!(error(&root).contains("requires orr.project.json"));
    }

    #[test]
    fn scene_only_and_empty_sidecar_are_valid_clean_candidates() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        let prepared = PreparedProject::open(&root).unwrap();
        assert_eq!(prepared.root(), root);
        assert_eq!(prepared.scene_path(), root.join("arena.scene.yaml"));
        assert!(prepared.sprites.is_none());
        add_sidecar(&root, false);
        let prepared = PreparedProject::open(&root).unwrap();
        let (bindings, assets) = prepared.sprites.unwrap();
        assert!(!bindings.dirty());
        assert!(assets.is_empty());
    }

    #[test]
    fn complete_candidate_owns_checked_scene_binding_and_decoded_pixels() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        add_sidecar(&root, true);
        let object = install(&root, &["sprite"], sprite(), &png());
        let prepared = PreparedProject::open(&root).unwrap();
        fs::write(root.join("arena.scene.yaml"), b"unchecked replacement").unwrap();
        fs::write(root.join("view.json"), b"unchecked replacement").unwrap();
        fs::remove_dir_all(object).unwrap();
        assert_eq!(prepared.scene.text(), SCENE);
        let (bindings, assets) = prepared.sprites.unwrap();
        assert_eq!(
            bindings.document().camera_follow.as_deref(),
            Some("e_00000001")
        );
        assert_eq!(
            assets[&("art".into(), "sprite.json".into())].rgba,
            [255, 0, 0, 255]
        );
    }

    #[test]
    fn whole_active_lock_is_verified_without_sprite_references() {
        for sidecar in [false, true] {
            let dir = fixture();
            let root = dir.path().canonicalize().unwrap();
            if sidecar {
                add_sidecar(&root, false);
            }
            let object = install(&root, &["sprite"], sprite(), &png());
            fs::write(object.join("atlas.png"), b"tampered unreferenced bytes").unwrap();
            assert!(error(&root).contains("package verification"));
        }
    }

    #[test]
    fn unknown_runtime_capability_rejects_even_without_a_sidecar() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        install(&root, &["not-compiled"], sprite(), &png());
        assert!(error(&root).contains("compiled capability"));
    }

    #[test]
    fn inventory_includes_exactly_the_compiled_content_features() {
        let runtime = sprite_bindings::compiled_runtime();
        let mut expected = std::collections::BTreeSet::from(["sprite".to_owned()]);
        if cfg!(feature = "models") {
            expected.insert("models".into());
        }
        if cfg!(feature = "animated-models") {
            expected.insert("animation".into());
        }
        if cfg!(feature = "irradiance-probes") {
            expected.insert("irradiance-probes".into());
        }
        if cfg!(feature = "terrain") {
            expected.insert("terrain_v1".into());
        }
        assert_eq!(runtime.capabilities, expected);
    }

    #[test]
    fn referenced_package_must_declare_sprite_capability() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        add_sidecar(&root, true);
        install(&root, &[], sprite(), &png());
        assert!(error(&root).contains("must declare the sprite capability"));
    }

    #[test]
    fn scene_parse_and_size_and_entity_bounds_precede_host_admission() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        fs::write(
            root.join("arena.scene.yaml"),
            SCENE.replace("Position", "orr_physics::Body"),
        )
        .unwrap();
        assert!(error(&root).contains("Arena scene"));
        let path = root.join("arena.scene.yaml");
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(MAX_SCENE_BYTES + 1)
            .unwrap();
        assert!(error(&root).contains("bytes"));
        let mut text = String::from("schema: orr.scene/1\nsingletons: {}\nentities:\n");
        for i in 1..=MAX_SCENE_ENTITIES + 1 {
            text.push_str(&format!("  e_{i:08x}: {{}}\n"));
        }
        fs::write(path, text).unwrap();
        assert!(error(&root).contains("20000 entities"));
    }

    #[test]
    fn missing_or_unusable_bound_and_follow_targets_are_rejected() {
        for role in ["bindings", "camera_follow"] {
            for target in ["e_00000002", "invalid-guid"] {
                let dir = fixture();
                let root = dir.path().canonicalize().unwrap();
                add_sidecar(&root, false);
                change_json(root.join("view.json"), |d| {
                    if role == "bindings" {
                        d[role][target] = json!({"package":"art","document":"sprite.json","source":{"Region":1},"units_per_pixel":0.1});
                    } else {
                        d[role] = json!(target);
                    }
                });
                assert!(error(&root).contains("GUID"));
            }
        }
        for remove in [
            "    Position: { pos: [0,0] }\n",
            "    PlayerTag: { slot: 0 }\n",
        ] {
            let dir = fixture();
            let root = dir.path().canonicalize().unwrap();
            add_sidecar(&root, false);
            change_json(root.join("view.json"), |d| {
                d["camera_follow"] = json!("e_00000001")
            });
            fs::write(root.join("arena.scene.yaml"), SCENE.replace(remove, "")).unwrap();
            assert!(error(&root).contains("usable Arena Position"));
        }
    }

    #[test]
    fn nested_sidecar_resolves_only_the_same_root_and_scene() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        add_sidecar(&root, false);
        fs::create_dir(root.join("views")).unwrap();
        fs::rename(root.join("view.json"), root.join("views/view.json")).unwrap();
        change_json(root.join("orr.project.json"), |m| {
            m["entry"]["sprites"] = json!("views/view.json")
        });
        let path = root.join("views/view.json");
        change_json(&path, |d| {
            d["project"] = json!("..");
            d["scene"] = json!("../arena.scene.yaml");
        });
        PreparedProject::open(&root).unwrap();
        change_json(&path, |d| d["project"] = json!("."));
        assert!(error(&root).contains("same project root"));
        fs::write(root.join("other.scene.yaml"), SCENE).unwrap();
        change_json(&path, |d| {
            d["project"] = json!("..");
            d["scene"] = json!("../other.scene.yaml");
        });
        assert!(error(&root).contains("entry scene"));
        change_json(&path, |d| d["scene"] = json!("../../escape"));
        assert!(error(&root).contains("escapes"));
    }

    #[test]
    fn invalid_regions_clips_documents_and_atlases_are_rejected() {
        for kind in ["region", "walk", "atlas", "document", "png"] {
            let dir = fixture();
            let root = dir.path().canonicalize().unwrap();
            add_sidecar(&root, true);
            let mut document = sprite();
            match kind {
                "region" => change_json(root.join("view.json"), |d| {
                    d["bindings"]["e_00000001"]["source"] = json!({"Region":999})
                }),
                "walk" => change_json(root.join("view.json"), |d| {
                    d["bindings"]["e_00000001"]["source"]["Locomotion"]["walk"] = json!("missing")
                }),
                "atlas" => document["atlas"]["width"] = json!(2),
                "document" => document["regions"][0]["width"] = json!(99),
                _ => {}
            }
            let bytes = if kind == "png" {
                b"invalid PNG".to_vec()
            } else {
                png()
            };
            install(&root, &["sprite"], document, &bytes);
            let _ = error(&root);
        }
    }

    #[test]
    fn missing_files_special_files_and_sidecar_size_are_rejected() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        add_sidecar(&root, false);
        fs::remove_file(root.join("view.json")).unwrap();
        assert!(error(&root).contains("view.json"));
        fs::create_dir(root.join("view.json")).unwrap();
        assert!(error(&root).contains("regular file"));
        fs::remove_dir(root.join("view.json")).unwrap();
        fs::File::create(root.join("view.json"))
            .unwrap()
            .set_len(sprite_bindings::MAX_BYTES + 1)
            .unwrap();
        assert!(error(&root).contains("bytes"));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_ancestors_and_parent_normalization_cannot_hide_aliases() {
        use std::os::unix::fs::symlink;
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        add_sidecar(&root, false);
        fs::create_dir(root.join("real")).unwrap();
        symlink(root.join("real"), root.join("alias")).unwrap();
        change_json(root.join("view.json"), |d| d["project"] = json!("alias/.."));
        assert!(error(&root).contains("symlink"));
        change_json(root.join("view.json"), |d| d["project"] = json!("."));
        fs::rename(root.join("view.json"), root.join("real/view.json")).unwrap();
        change_json(root.join("orr.project.json"), |m| {
            m["entry"]["sprites"] = json!("alias/view.json")
        });
        assert!(error(&root).contains("symlink"));
        change_json(root.join("orr.project.json"), |m| {
            m["entry"].as_object_mut().unwrap().remove("sprites");
        });
        fs::rename(
            root.join("arena.scene.yaml"),
            root.join("real/arena.scene.yaml"),
        )
        .unwrap();
        symlink(
            root.join("real/arena.scene.yaml"),
            root.join("arena.scene.yaml"),
        )
        .unwrap();
        assert!(error(&root).contains("symlink"));
    }

    #[cfg(unix)]
    #[test]
    fn fifo_inputs_reject_before_open_with_timeout_guard() {
        use std::{
            process::Command,
            time::{Duration, Instant},
        };
        const ROOT: &str = "ORR_EDITOR_PROJECT_FIFO_ROOT";
        if let Some(root) = std::env::var_os(ROOT) {
            let root = PathBuf::from(root);
            assert!(error(&root).contains("regular file"));
            return;
        }
        for file in ["arena.scene.yaml", "view.json"] {
            let dir = fixture();
            let root = dir.path().canonicalize().unwrap();
            add_sidecar(&root, false);
            fs::remove_file(root.join(file)).unwrap();
            assert!(Command::new("mkfifo")
                .arg(root.join(file))
                .status()
                .unwrap()
                .success());
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "project::tests::fifo_inputs_reject_before_open_with_timeout_guard",
                    "--nocapture",
                ])
                .env(ROOT, &root)
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(status) = child.try_wait().unwrap() {
                    assert!(status.success());
                    break;
                }
                if Instant::now() >= deadline {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    panic!("FIFO admission blocked");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    #[test]
    fn first_host_uses_admitted_bytes_then_restart_uses_saved_local_scene() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        let prepared = PreparedProject::open(&root).unwrap();
        fs::write(
            root.join("arena.scene.yaml"),
            SCENE.replace("[0,0]", "[9,0]"),
        )
        .unwrap();
        let mut backend = crate::backend::Backend::connect(&prepared.host_spec()).unwrap();
        let position = json!({"entity":"e_00000001","component":"Position","path":"pos"});
        assert_eq!(
            backend.erp.call("world.get", position.clone()).unwrap()["value"],
            json!([0, 0])
        );
        assert!(
            matches!(&backend.spec, HostSpec::LocalGame { game: EditorGame::Arena, scene, .. } if scene == prepared.scene_path())
        );
        // Save through ERP, which does not use the editor UI's save hook.
        backend
            .erp
            .call(
                "world.patch",
                json!({"entity":"e_00000001","component":"Position","path":"pos","value":[7,0]}),
            )
            .unwrap();
        backend
            .erp
            .call("scene.save", json!({"write":true}))
            .unwrap();
        let restart = backend.spec.clone();
        drop(backend);
        let mut backend = crate::backend::Backend::connect(&restart).unwrap();
        assert_eq!(
            backend.erp.call("world.get", position).unwrap()["value"],
            json!([7, 0])
        );
    }

    #[test]
    fn legacy_v1_sprite_sidecar_is_admitted_without_migration() {
        let dir = fixture();
        let root = dir.path().canonicalize().unwrap();
        add_sidecar(&root, true);
        install(&root, &["sprite"], sprite(), &png());
        for source in [json!({"Region":1}), json!({"Clip":"idle"})] {
            change_json(root.join("view.json"), |d| {
                d["version"] = json!(1);
                d.as_object_mut().unwrap().remove("camera_follow");
                d["bindings"]["e_00000001"]["source"] = source;
            });
            let prepared = PreparedProject::open(&root).unwrap();
            let (bindings, assets) = prepared.sprites.unwrap();
            assert_eq!(bindings.document().version, 1);
            assert!(!bindings.dirty());
            assert_eq!(assets.len(), 1);
        }
    }

    #[test]
    fn missing_and_malformed_locks_and_missing_atlas_fail_admission() {
        for missing in ["lock", "malformed-lock", "atlas"] {
            let dir = fixture();
            let root = dir.path().canonicalize().unwrap();
            add_sidecar(&root, true);
            let object = install(&root, &["sprite"], sprite(), &png());
            match missing {
                "lock" => fs::remove_file(root.join("orr.packages.lock.json")).unwrap(),
                "malformed-lock" => {
                    fs::write(root.join("orr.packages.lock.json"), b"{invalid lock}").unwrap()
                }
                _ => fs::remove_file(object.join("atlas.png")).unwrap(),
            }
            let message = error(&root);
            if missing == "lock" {
                assert!(message.contains("missing package"), "{message}");
            } else {
                assert!(message.contains("package verification"), "{message}");
            }
        }
    }
}
