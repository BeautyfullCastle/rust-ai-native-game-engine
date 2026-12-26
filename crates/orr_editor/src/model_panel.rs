//! Yard3D static and animated model bindings. Sidecar history/save is explicitly
//! separate from the host document; animation samples only the host snapshot.
use crate::{
    editor::Editor,
    game::EditorGame,
    model::Mode,
    model_bindings::{self, Binding, Bindings, LoadedAsset, LocalTransform, ModelKind},
    viewport3d::ModelPlacement,
};
#[cfg(feature = "animated-models")]
use crate::{
    model_bindings::{AnimationDescriptor, PlaybackMode},
    viewport3d::AnimatedPlacement,
};
use egui::Ui;
use std::{collections::BTreeMap, path::PathBuf};

mod draft_preview;
pub(crate) use draft_preview::DraftPlacement;
mod batch;
mod file_drop;
pub(crate) use file_drop::FileModel;
mod fit;
mod rotation;
mod scene_check;

#[cfg(feature = "room-character")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CharacterClip {
    pub index: u32,
    pub name: String,
    pub seconds: f32,
}

pub struct ModelPanel {
    batch: batch::Targets,
    draft_preview: draft_preview::State,
    pub blockout: crate::blockout_panel::BlockoutPanel,
    pub bindings: Option<Bindings>,
    pub project: String,
    pub package: String,
    pub asset: String,
    pub transform: LocalTransform,
    /// Explicit requested model kind; animation support is selected only when
    /// the `animated-models` feature is compiled.
    pub kind: ModelKind,
    #[cfg(feature = "animated-models")]
    /// Persisted clip choice and once/loop policy for animated bindings.
    pub animation: AnimationDescriptor,
    #[cfg(feature = "animated-models")]
    sample_seconds: String,
    loaded: BTreeMap<String, LoadedAsset>,
    candidate: Option<(String, String, ModelKind, LoadedAsset)>,
    confirm_discard: bool,
    seen_scene: Option<String>,
    error: Option<String>,
    reserved_scene_models: usize,
    room_identity: Option<(PathBuf, String)>,
    scene_check: std::cell::RefCell<Option<scene_check::SceneCheck>>,
    #[cfg(feature = "animated-models")]
    room_character_enabled: bool,
    #[cfg(feature = "room-character")]
    room_character_playback: std::cell::RefCell<(Option<std::sync::Arc<()>>, orr_sample::room_character::PlaybackCursor)>,
}
impl Default for ModelPanel {
    fn default() -> Self {
        Self {
            batch: Default::default(),
            draft_preview: Default::default(),
            blockout: crate::blockout_panel::BlockoutPanel::default(),
            bindings: None,
            project: ".".into(),
            package: String::new(),
            asset: String::new(),
            transform: LocalTransform::default(),
            kind: ModelKind::Static,
            #[cfg(feature = "animated-models")]
            animation: AnimationDescriptor {
                clip_index: 0,
                playback: PlaybackMode::Once,
            },
            #[cfg(feature = "animated-models")]
            sample_seconds: "0".into(),
            loaded: BTreeMap::new(),
            candidate: None,
            confirm_discard: false,
            seen_scene: None,
            error: None,
            reserved_scene_models: 0,
            room_identity: None,
            scene_check: Default::default(),
            #[cfg(feature = "animated-models")]
            room_character_enabled: false,
            #[cfg(feature = "room-character")]
            room_character_playback: Default::default(),
        }
    }
}
impl ModelPanel {
    /// Retire observed assets only after a replacement transaction commits.
    fn retire_character_playback(&mut self) {
        #[cfg(feature = "room-character")]
        { *self.room_character_playback.get_mut() = Default::default(); }
    }
    /// Install an admitted immutable room presentation without reopening files.
    #[cfg(feature = "room-project")]
    pub fn install_room(
        &mut self,
        prepared: orr_sample::room_project::PreparedModels,
    ) -> Result<(), String> {
        if prepared.has_character() && !cfg!(feature="room-character") {
            return Err("Room character requires explicit editor room-character support".into());
        }
        let mut loaded = BTreeMap::new();
        for (guid, binding) in &prepared.document.bindings {
            let asset = prepared
                .assets
                .get(&(binding.package.clone(), binding.asset.clone()))
                .ok_or("admitted model missing")?;
            binding.validate(asset)?;
            loaded.insert(guid.clone(), asset.clone());
        }
        orr_sample::room_project::validate_decoded_model_budget(loaded.values())?;
        #[cfg(feature = "room-character")]
        if let Some(character) = &prepared.character {
            character.validate()?;
            if character.crossfade_ticks.unwrap_or(0) > 0 {
                let model = loaded.get(&character.player)
                    .and_then(LoadedAsset::animated_model)
                    .ok_or("Room character animated model missing")?;
                orr_sample::room_project::validate_decoded_model_budget_with_extra(
                    loaded.values(), orr_sample::room_character::crossfade_extra_pose_bytes(model)?,
                )?;
            }
        }
        if prepared.document.project != "." {
            return Err("Room sidecar project must be exactly '.'".into());
        }
        let identity = (prepared.path.clone(), prepared.document.scene.clone());
        #[cfg(feature = "animated-models")]
        let character_enabled = prepared.has_character();
        let bindings = Bindings::from_document(prepared.path, prepared.document)?;
        #[cfg(feature = "animated-models")]
        { self.room_character_enabled = character_enabled; }
        self.room_identity = Some(identity);
        self.project = bindings
            .path
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .display()
            .to_string();
        self.batch = Default::default();
        self.bindings = Some(bindings);
        self.loaded = loaded;
        self.retire_character_playback();
        self.error = None;
        Ok(())
    }
    /// Reserve the bounded scene-owned terrain slot before model mutations.
    pub fn reserve_scene_models(&mut self, count: usize) {
        self.reserved_scene_models = count;
    }
    pub fn terrain_admission_error(&self) -> Option<String> {
        let bindings = self.bindings.as_ref()?;
        let mut identities = std::collections::BTreeSet::new();
        let mut draws = 7usize; // Five procedural kinds plus terrain and query marker.
        for (guid, binding) in &bindings.document().bindings {
            identities.insert((
                binding.kind == ModelKind::Animated,
                &binding.package,
                &binding.asset,
                &binding.package_digest,
                &binding.source_hash,
            ));
            let Some(asset) = self.loaded.get(guid) else {
                return Some("Wait for verified model assets before editing terrain".into());
            };
            let count = match binding.kind {
                ModelKind::Static => asset
                    .static_model()
                    .map_or(0, |model| model.source().primitives.len()),
                ModelKind::Animated => {
                    #[cfg(feature = "animated-models")]
                    {
                        asset
                            .animated_model()
                            .map_or(0, |model| model.source().primitives.len())
                    }
                    #[cfg(not(feature = "animated-models"))]
                    {
                        0
                    }
                }
            };
            draws = draws.saturating_add(count);
        }
        if bindings.document().bindings.len() >= 256
            || identities.len() >= 8
            || draws > orr_render::imported_scene::MAX_IMPORTED_DRAWS
        {
            Some("Terrain needs one shared viewport asset/instance slot and up to two draws; remove an entity model binding first".into())
        } else {
            None
        }
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn scene_matches(&self, editor: &Editor) -> bool {
        self.scene_paths(editor)
            .is_some_and(|(bindings, local, reported)| self.ask_scene(bindings, local, reported))
    }
    /// What [`ModelPanel::scene_matches`] compares, without touching the file system.
    fn scene_paths<'a>(&'a self, editor: &'a Editor) -> Option<(&'a Bindings, &'a std::path::Path, &'a str)> {
        if !editor.spec().is_local() || (editor.game() != EditorGame::Yard3D && !editor.game().is_room()) {
            return None;
        }
        let bindings = self.bindings.as_ref()?;
        let local_path: &std::path::Path = match editor.spec() {
            crate::backend::HostSpec::Local { scene, .. }
            | crate::backend::HostSpec::LocalGame { scene, .. } => scene,
            #[cfg(feature = "sprites")]
            crate::backend::HostSpec::PreparedArena { scene, .. } => scene.path(),
            #[cfg(feature = "collect-dodge")]
            crate::backend::HostSpec::PreparedCollect { .. } => return None,
            #[cfg(feature = "room-project")]
            crate::backend::HostSpec::PreparedRoom { scene, .. } => scene,
            #[cfg(feature = "static-gameplay")]
            crate::backend::HostSpec::PreparedRegistered { .. } => return None,
            crate::backend::HostSpec::Remote { .. } => return None,
        };
        Some((bindings, local_path, editor.sim().scene_path.as_deref()?))
    }
    fn editable(&self, editor: &Editor) -> bool {
        self.scene_matches(editor) && Self::can_edit(editor)
    }
    /// [`ModelPanel::editable`] for enabling widgets; the action behind a widget checks again.
    fn editable_in_view(&self, editor: &Editor) -> bool {
        self.scene_matches_in_view(editor) && Self::can_edit(editor)
    }
    fn can_edit(editor: &Editor) -> bool {
        editor.yard_rows_coherent()
            && editor.mode() == Mode::Edit
            && editor.can_mutate()
            && editor.previewing().is_none()
    }
    fn local_scene(editor: &Editor) -> Result<PathBuf, String> {
        if !editor.spec().is_local()
            || (editor.game() != EditorGame::Yard3D && !editor.game().is_room())
        {
            return Err("Model bindings require a local Yard3D scene".into());
        }
        let expected: &std::path::Path = match editor.spec() {
            crate::backend::HostSpec::Local { scene, .. }
            | crate::backend::HostSpec::LocalGame { scene, .. } => scene,
            #[cfg(feature = "sprites")]
            crate::backend::HostSpec::PreparedArena { scene, .. } => scene.path(),
            #[cfg(feature = "collect-dodge")]
            crate::backend::HostSpec::PreparedCollect { .. } => {
                return Err("CollectDodge does not support local 3D asset authoring".into())
            }
            #[cfg(feature = "room-project")]
            crate::backend::HostSpec::PreparedRoom { scene, .. } => scene,
            #[cfg(feature = "static-gameplay")]
            crate::backend::HostSpec::PreparedRegistered { .. } => return Err("Registered gameplay does not provide local model authoring authority".into()),
            crate::backend::HostSpec::Remote { .. } => {
                return Err("Remote scene paths are not local authority".into())
            }
        };
        let reported = editor
            .sim()
            .scene_path
            .as_ref()
            .map(PathBuf::from)
            .ok_or("Save the local scene first")?;
        if reported.as_path() != expected {
            return Err(
                "Wait for the local scene path to synchronize before opening bindings".into(),
            );
        }
        Ok(expected.to_path_buf())
    }
    fn sidecar(scene: &std::path::Path) -> PathBuf {
        let mut path = scene.as_os_str().to_os_string();
        path.push(".models.json");
        PathBuf::from(path)
    }
    /// Atomic opening: invalid sidecars/assets leave the current document/cache intact.
    pub fn open_for_editor(&mut self, editor: &Editor, create: bool) -> Result<(), String> {
        let scene = Self::local_scene(editor)?;
        if editor.mode() != Mode::Edit {
            return Err("Stop Play before opening model bindings".into());
        }
        if self.bindings.as_ref().is_some_and(Bindings::dirty) {
            return Err(
                "Save model bindings or explicitly discard them before opening another sidecar"
                    .into(),
            );
        }
        let path = if editor.game().is_room() {
            if create {
                return Err(
                    "Room model sidecar is declared by its project; edit the admitted bindings"
                        .into(),
                );
            }
            self.room_identity
                .as_ref()
                .ok_or("Open the room project first")?
                .0
                .clone()
        } else {
            Self::sidecar(&scene)
        };
        let candidate = if create {
            if path.exists() {
                return Err("Bindings already exist; use Open model bindings".into());
            }
            let name = scene
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("Invalid local scene filename")?;
            Bindings::create(path, name.into(), self.project.clone())?
        } else {
            Bindings::open(path)?
        };
        if !candidate.matches_scene(&scene.to_string_lossy()) {
            return Err("Model sidecar names another scene".into());
        }
        let loaded = Self::load_all(&candidate, self.room_identity.as_ref())?;
        Self::validate_candidate(
            editor,
            candidate.document(),
            &loaded,
            self.reserved_scene_models,
        )?;
        self.batch = Default::default();
        self.bindings = Some(candidate);
        self.loaded = loaded;
        self.retire_character_playback();
        self.candidate = None;
        self.error = None;
        Ok(())
    }
    fn validate_room_identity(
        bindings: &Bindings,
        identity: &(PathBuf, String),
    ) -> Result<(), String> {
        if bindings.path != identity.0
            || bindings.document().project != "."
            || bindings.document().scene != identity.1
        {
            return Err(
                "Room model sidecar must name the exact admitted project and entry scene".into(),
            );
        }
        Ok(())
    }
    fn load_all(
        bindings: &Bindings,
        room_identity: Option<&(PathBuf, String)>,
    ) -> Result<BTreeMap<String, LoadedAsset>, String> {
        #[cfg(feature = "room-project")]
        if let Some(identity) = room_identity {
            Self::validate_room_identity(bindings, identity)?;
            let root = identity.0.parent().ok_or("Room project root missing")?;
            let project =
                orr_package::Project::open(root, orr_sample::room_project::compiled_runtime())
                    .map_err(|e| e.to_string())?;
            let before = project.verify().map_err(|e| e.to_string())?;
            let mut out = BTreeMap::new();
            let mut unique = BTreeMap::new();
            for (guid, binding) in &bindings.document().bindings {
                if binding.kind == ModelKind::Animated {
                    #[cfg(not(feature = "room-animated-models"))]
                    return Err("Room supports static model bindings only in this build".into());
                }
                if (binding.kind == ModelKind::Static && binding.animation.is_some())
                    || (binding.kind == ModelKind::Animated && binding.animation.is_none())
                {
                    return Err("Room model kind and animation descriptor do not match".into());
                }
                let key = (binding.package.clone(), binding.asset.clone());
                if !unique.contains_key(&key) {
                    let asset = model_bindings::load_binding_from_project(&project, binding)?;
                    unique.insert(key.clone(), asset);
                    orr_sample::room_project::validate_decoded_model_budget(unique.values())?;
                }
                binding.validate(&unique[&key])?;
                out.insert(guid.clone(), unique[&key].clone());
            }
            let animation_bindings = bindings
                .document()
                .bindings
                .iter()
                .map(|(guid, binding)| {
                    out.get(guid)
                        .map(|asset| (binding, asset))
                        .ok_or_else(|| "Room model binding asset missing after load".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            orr_sample::room_project::validate_animation_workload(animation_bindings)?;
            if before != project.verify().map_err(|e| e.to_string())? {
                return Err("Room active lock changed during model load; retry".into());
            }
            return Ok(out);
        }
        #[cfg(not(feature = "room-project"))]
        let _ = room_identity;
        if bindings.document().bindings.len() > 256 {
            return Err("Viewport supports at most 256 model-bound entities".into());
        }
        let mut out = BTreeMap::new();
        let mut assets: BTreeMap<(bool, String, String, String, String), LoadedAsset> =
            BTreeMap::new();
        let root = bindings.project_root()?;
        for (guid, binding) in &bindings.document().bindings {
            let key = (
                binding.kind == ModelKind::Animated,
                binding.package.clone(),
                binding.asset.clone(),
                binding.package_digest.clone(),
                binding.source_hash.clone(),
            );
            if !assets.contains_key(&key) {
                if assets.len() >= 8 {
                    return Err(
                        "Viewport supports at most eight distinct verified model assets".into(),
                    );
                }
                assets.insert(key.clone(), model_bindings::load_binding(&root, binding)?);
            }
            out.insert(guid.clone(), assets[&key].clone());
        }
        Ok(out)
    }
    pub fn reload(&mut self, editor: &Editor) -> Result<(), String> {
        if !self.editable(editor) {
            return Err(
                "Reload model assets is disabled during Play, previews and remote sessions".into(),
            );
        }
        let bindings = self.bindings.as_ref().ok_or("Open model bindings first")?;
        let loaded = Self::load_all(bindings, self.room_identity.as_ref())?;
        Self::validate_candidate(
            editor,
            bindings.document(),
            &loaded,
            self.reserved_scene_models,
        )?;
        self.loaded = loaded;
        self.retire_character_playback();
        Ok(())
    }
    /// Loads exactly the currently selected kind/package/path into a transient
    /// candidate. A failed replacement drops the previous candidate so stale
    /// content cannot be assigned accidentally.
    pub fn load_candidate(&mut self, editor: &Editor) -> Result<(), String> {
        if !self.editable(editor) {
            return Err(
                "Loading model assets is disabled during Play, previews and remote sessions".into(),
            );
        }
        self.candidate = None;
        if editor.game().is_room() && self.kind == ModelKind::Animated {
            #[cfg(not(feature = "room-animated-models"))]
            return Err("Room supports static model bindings only in this build".into());
        }
        let loaded = self.load_requested()?;
        self.candidate = Some((self.package.clone(), self.asset.clone(), self.kind, loaded));
        Ok(())
    }
    fn load_requested(&self) -> Result<LoadedAsset, String> {
        let bindings = self.bindings.as_ref().ok_or("Open model bindings first")?;
        #[cfg(feature = "room-project")]
        if let Some(identity) = &self.room_identity {
            Self::validate_room_identity(bindings, identity)?;
            if self.kind == ModelKind::Animated {
                #[cfg(not(feature = "room-animated-models"))]
                return Err("Room supports static model bindings only in this build".into());
            }
            let project = orr_package::Project::open(
                identity.0.parent().ok_or("Room root missing")?,
                orr_sample::room_project::compiled_runtime(),
            )
            .map_err(|e| e.to_string())?;
            let before = project.verify().map_err(|e| e.to_string())?;
            // Validate all retained identities against this same consuming project/lock.
            for binding in bindings.document().bindings.values() {
                model_bindings::load_binding_from_project(&project, binding)?;
            }
            let loaded = model_bindings::load_asset_from_project(
                &project,
                &self.package,
                &self.asset,
                self.kind,
            )?;
            if before != project.verify().map_err(|e| e.to_string())? {
                return Err("Room active lock changed during assignment; retry".into());
            }
            return Ok(loaded);
        }
        model_bindings::load_asset_for_kind(
            &bindings.project_root()?,
            &self.package,
            &self.asset,
            self.kind,
        )
    }
    /// Fill the authoring form from one coherent assigned binding. Assignment
    /// still reloads/revalidates installed bytes; this cached candidate is not
    /// permission to apply stale package content.
    pub fn use_selected_settings(&mut self, editor: &Editor) -> Result<(), String> {
        if !self.editable(editor) {
            return Err("Reading selected model settings requires coherent local Edit mode".into());
        }
        let guid = editor.selected_guid().ok_or("Select an assigned model")?;
        if !editor.rows().iter().any(|row| row.guid.as_ref() == Some(&guid)) {
            return Err("Selected GUID no longer exists".into());
        }
        let key = guid.to_string();
        let binding = self.bindings.as_ref().and_then(|bindings| {
            bindings.document().bindings.get(&key)
        }).ok_or("Selected entity has no model binding")?.clone();
        let loaded = self.loaded.get(&key).ok_or("Reload the selected model before reading its settings")?.clone();
        binding.validate(&loaded)?;
        // Commit all form values only after identity/kind validation succeeds.
        self.package = binding.package.clone();
        self.asset = binding.asset.clone();
        self.kind = binding.kind;
        self.transform = binding.transform;
        #[cfg(feature = "animated-models")]
        {
            self.animation = binding.animation.unwrap_or(AnimationDescriptor {
                clip_index: 0,
                playback: PlaybackMode::Once,
            });
        }
        self.candidate = Some((binding.package, binding.asset, binding.kind, loaded));
        Ok(())
    }

    /// Center and uniformly fit verified rest geometry inside the selected box.
    /// Only the authoring draft changes; Assign and Save remain explicit.
    pub fn fit_selected_box(&mut self, editor: &Editor) -> Result<(), String> {
        self.fit_selected_collider(editor, false, None)
    }
    /// Fit the rest bounding box inside the selected sphere, as a draft only.
    pub fn fit_selected_sphere(&mut self, editor: &Editor) -> Result<(), String> {
        self.fit_selected_collider(editor, true, None)
    }
    fn fit_selected_collider(
        &mut self,
        editor: &Editor,
        sphere: bool,
        pose_seconds: Option<&str>,
    ) -> Result<(), String> {
        if !self.editable(editor) {
            return Err("Fitting a model requires coherent local Edit mode".into());
        }
        let guid = editor.selected_guid().ok_or("Select a collider first")?;
        let row = editor
            .rows()
            .iter()
            .find(|row| row.guid.as_ref() == Some(&guid))
            .ok_or("Selected GUID no longer exists")?;
        let snapshot = editor.snapshot().ok_or("Current snapshot is unavailable")?;
        let dimensions = if sphere {
            let radius =
                orr_sample::yard3d_view::editor_sphere_radius(snapshot.predicted(), row.entity)
                    .ok_or(
                        "Fit rest model to sphere requires a current sphere collider and body",
                    )?;
            [radius; 3]
        } else {
            orr_sample::yard3d_view::editor_box_half(snapshot.predicted(), row.entity)
                .ok_or("Fit rest model to box requires a current box collider and body")?
        };
        let (_, _, _, candidate) = self
            .candidate
            .as_ref()
            .filter(|(package, asset, kind, _)| {
                package == &self.package && asset == &self.asset && *kind == self.kind
            })
            .ok_or("Load the current model asset before fitting")?;
        // A form candidate does not authorize stale installed bytes. Keep the
        // draft and cache unchanged on any freshness or arithmetic failure.
        let loaded = self.load_requested()?;
        if loaded.package_digest() != candidate.package_digest()
            || loaded.source_hash() != candidate.source_hash()
        {
            return Err("Model asset changed; load it again before fitting".into());
        }
        let fitted = match pose_seconds {
            None => {
                if sphere {
                    fit::loaded_sphere(&loaded, f64::from(dimensions[0]))?
                } else {
                    fit::loaded(&loaded, dimensions.map(f64::from))?
                }
            }
            Some(seconds) => {
                #[cfg(feature = "animated-models")]
                {
                    let model = loaded
                        .animated_model()
                        .ok_or("Sampled pose fitting requires an animated model")?;
                    let clip = model
                        .source()
                        .clips
                        .get(self.animation.clip_index as usize)
                        .ok_or("Select a valid animation clip before fitting")?;
                    let seconds = parse_pose_seconds(seconds, clip.duration())?;
                    if sphere {
                        fit::loaded_pose_sphere(
                            &loaded,
                            self.animation.clip_index,
                            seconds,
                            f64::from(dimensions[0]),
                        )?
                    } else {
                        fit::loaded_pose(
                            &loaded,
                            self.animation.clip_index,
                            seconds,
                            dimensions.map(f64::from),
                        )?
                    }
                }
                #[cfg(not(feature = "animated-models"))]
                {
                    let _ = seconds;
                    return Err("Sampled pose fitting requires animated-models".into());
                }
            }
        };
        self.transform = fitted;
        Ok(())
    }
    #[cfg(feature = "animated-models")]
    pub fn fit_selected_pose_box(&mut self, editor: &Editor) -> Result<(), String> {
        let seconds = self.sample_seconds.clone();
        self.fit_selected_collider(editor, false, Some(&seconds))
    }
    #[cfg(feature = "animated-models")]
    pub fn fit_selected_pose_sphere(&mut self, editor: &Editor) -> Result<(), String> {
        let seconds = self.sample_seconds.clone();
        self.fit_selected_collider(editor, true, Some(&seconds))
    }
    #[cfg(feature = "animated-models")]
    fn pose_fit_candidate_matches(&self) -> bool {
        self.kind == ModelKind::Animated
            && self
                .candidate
                .as_ref()
                .is_some_and(|(package, asset, kind, loaded)| {
                    package == &self.package
                        && asset == &self.asset
                        && *kind == self.kind
                        && loaded.animated_model().is_some_and(|model| {
                            model
                                .source()
                                .clips
                                .get(self.animation.clip_index as usize)
                                .is_some()
                        })
                })
    }
    #[cfg(feature = "animated-models")]
    fn show_pose_fit_controls(
        &mut self,
        ui: &mut Ui,
        eligible: bool,
        editable: bool,
    ) -> Option<bool> {
        let mut requested = None;
        ui.add_enabled_ui(editable,|ui| {
            let label=ui.label("Fit pose seconds");
            ui.add(egui::TextEdit::singleline(&mut self.sample_seconds).char_limit(64)).labelled_by(label.id);
            ui.weak("Fits only the selected clip at one sampled time, not an envelope for the whole animation. Resets local rotation; changes only the transform draft.");
            if ui.add_enabled(eligible,egui::Button::new("Fit sampled pose to box")).clicked() {requested=Some(false);}
            if ui.add_enabled(eligible,egui::Button::new("Fit sampled pose to sphere")).clicked() {requested=Some(true);}
        });
        requested
    }
    /// Postmultiply the form quaternion: rotate about the model's local axis.
    pub fn rotate_local_quarter(&mut self, editor: &Editor, axis: usize, direction: i8) -> Result<(), String> {
        if !self.editable(editor) { return Err("Model rotation requires coherent local Edit mode".into()); }
        let next = rotation::quarter_turn(self.transform.rotation, axis, direction)?;
        self.transform.rotation = next;
        Ok(())
    }
    /// Recover an invalid quaternion without altering offset, scale or history.
    pub fn reset_local_rotation(&mut self, editor: &Editor) -> Result<(), String> {
        if !self.editable(editor) { return Err("Model rotation requires coherent local Edit mode".into()); }
        self.transform.rotation = [0.0, 0.0, 0.0, 1.0];
        Ok(())
    }
    pub fn assign(&mut self, editor: &Editor) -> Result<(), String> {
        let guid = editor.selected_guid().ok_or("Select a persistent body GUID")?;
        self.assign_targets(editor, &[guid])
    }
    /// Apply one verified model draft to explicit persistent body GUIDs as one
    /// model-history edit. Every target and the complete result admit together.
    pub fn assign_targets(&mut self, editor: &Editor, guids: &[orr_reflect::Guid]) -> Result<(), String> {
        if !self.editable(editor) {
            return Err("Model assignment is disabled during Play, previews and remote sessions".into());
        }
        batch::validate_targets(editor, guids)?;
        let loaded = self.load_requested()?;
        if self
            .candidate
            .as_ref()
            .is_some_and(|(package, asset, kind, candidate)| {
                package == &self.package
                    && asset == &self.asset
                    && *kind == self.kind
                    && (candidate.package_digest() != loaded.package_digest()
                        || candidate.source_hash() != loaded.source_hash())
            })
        {
            self.candidate = None;
            return Err("Installed model asset changed since it was loaded; reload it and confirm the clip selection before assigning".into());
        }
        let loaded = self
            .loaded
            .values()
            .find(|old| {
                old.kind() == loaded.kind()
                    && old.package() == loaded.package()
                    && old.asset() == loaded.asset()
                    && old.package_digest() == loaded.package_digest()
                    && old.source_hash() == loaded.source_hash()
            })
            .cloned()
            .unwrap_or(loaded);
        let binding = match self.kind {
            ModelKind::Static => Binding::from_asset(
                self.package.clone(),
                self.asset.clone(),
                &loaded,
                self.transform,
            )?,
            ModelKind::Animated => {
                #[cfg(feature = "animated-models")]
                {
                    Binding::from_animated_asset(
                        self.package.clone(),
                        self.asset.clone(),
                        &loaded,
                        self.animation,
                        self.transform,
                    )?
                }
                #[cfg(not(feature = "animated-models"))]
                {
                    return Err(
                        "Animated model bindings require the animated-models feature".into(),
                    );
                }
            }
        };
        let bindings = self.bindings.as_mut().ok_or("Open model bindings first")?;
        let mut candidate = bindings.document().clone();
        let mut candidate_loaded = self.loaded.clone();
        for guid in guids {
            candidate.bindings.insert(guid.to_string(), binding.clone());
            candidate_loaded.insert(guid.to_string(), loaded.clone());
        }
        candidate_loaded.retain(|guid, _| candidate.bindings.contains_key(guid));
        Self::validate_candidate(
            editor,
            &candidate,
            &candidate_loaded,
            self.reserved_scene_models,
        )?;
        bindings.assign_validated(guids, &binding, &loaded)?;
        self.loaded = candidate_loaded;
        self.retire_character_playback();
        Ok(())
    }
    fn orphaned_guids(&self, editor: &Editor) -> Result<Vec<orr_reflect::Guid>, String> {
        if !self.scene_matches_in_view(editor) || !editor.yard_rows_coherent() {
            return Err("Orphan cleanup requires matching bindings and a coherent GUID snapshot".into());
        }
        let bindings = self.bindings.as_ref().ok_or("Open model bindings first")?;
        let present: std::collections::BTreeSet<_> = editor.rows().iter()
            .filter_map(|row| row.guid.as_ref()).map(ToString::to_string).collect();
        bindings.document().bindings.keys().filter(|guid| !present.contains(*guid))
            .map(|guid| orr_reflect::Guid::parse(guid)).collect()
    }
    /// Remove only absent persistent GUIDs as one explicit model-history edit.
    /// The scene, installed assets and surviving cached model objects stay intact.
    pub fn remove_orphaned(&mut self, editor: &Editor) -> Result<usize, String> {
        if !self.editable(editor) { return Err("Orphan cleanup requires coherent local Edit mode".into()); }
        let orphaned = self.orphaned_guids(editor)?;
        if orphaned.is_empty() { return Ok(0); }
        let mut candidate = self.bindings.as_ref().ok_or("Open model bindings first")?.document().clone();
        for guid in &orphaned { candidate.bindings.remove(&guid.to_string()); }
        let mut loaded = self.loaded.clone(); loaded.retain(|guid, _| candidate.bindings.contains_key(guid));
        Self::validate_candidate(editor, &candidate, &loaded, self.reserved_scene_models)?;
        self.bindings.as_mut().ok_or("Open model bindings first")?.remove(&orphaned)?;
        self.loaded = loaded; self.retire_character_playback();
        Ok(orphaned.len())
    }
    /// Validate the complete proposed state before touching document or history.
    pub fn remove(&mut self, editor: &Editor) -> Result<(), String> {
        if !self.editable(editor) {
            return Err("Model removal requires local Edit mode".into());
        }
        let guid = editor.selected_guid().ok_or("Select a model binding")?;
        let bindings = self.bindings.as_mut().ok_or("Open model bindings first")?;
        let mut candidate = bindings.document().clone();
        candidate.bindings.remove(&guid.to_string());
        let mut loaded = self.loaded.clone();
        loaded.retain(|key, _| candidate.bindings.contains_key(key));
        if editor.game().is_room() {
            Self::validate_candidate(editor, &candidate, &loaded, self.reserved_scene_models)?;
        }
        bindings.remove(&[guid])?;
        self.loaded = loaded;
        self.retire_character_playback();
        Ok(())
    }
    pub(crate) fn validate_save(&self, editor: &Editor) -> Result<(), String> {
        if editor.game().is_room() {
            if !self.editable(editor) {
                return Err("Room model save requires the admitted scene in Edit mode".into());
            }
            let bindings = self.bindings.as_ref().ok_or("Open model bindings first")?;
            let identity = self
                .room_identity
                .as_ref()
                .ok_or("Open the room project first")?;
            Self::validate_room_identity(bindings, identity)?;
            let loaded = Self::load_all(bindings, Some(identity))?;
            Self::validate_candidate(
                editor,
                bindings.document(),
                &loaded,
                self.reserved_scene_models,
            )?;
        }
        Ok(())
    }
    pub fn save(&mut self, editor: &Editor) -> Result<(), String> {
        self.validate_save(editor)?;
        #[cfg(feature="room-character")]
        if let Some(character) = editor.room_character() {
            let identity=self.room_identity.as_ref().ok_or("Room identity missing")?;
            let root=identity.0.parent().ok_or("Room root missing")?;
            let prepared=orr_sample::room_project::PreparedProject::open_with_capabilities(root, orr_sample::room_project::RoomProjectCapabilities { character: true })?;
            if prepared.character().map(|c| &c.document) != Some(character) {
                return Err("Use Save character and model bindings for changed character clips".into());
            }
        }
        self.bindings.as_mut().ok_or("Open model bindings first")?.save()
    }
    /// Sidecar undo/redo is independent of scene undo and preserves the previous
    /// valid binding/cache if restored content cannot be verified.
    pub fn undo(&mut self, editor: &Editor) -> Result<(), String> {
        if !self.editable(editor) {
            return Err(
                "Model binding undo is disabled during Play, previews and remote sessions".into(),
            );
        }
        let bindings = self.bindings.as_mut().ok_or("Open model bindings first")?;
        let previous = bindings.document().clone();
        bindings.undo();
        match Self::load_all(bindings, self.room_identity.as_ref()).and_then(|loaded| {
            Self::validate_candidate(
                editor,
                bindings.document(),
                &loaded,
                self.reserved_scene_models,
            )?;
            Ok(loaded)
        }) {
            Ok(loaded) => {
                self.loaded = loaded;
                self.retire_character_playback();
                Ok(())
            }
            Err(error) => {
                if bindings.document() != &previous {
                    bindings.redo();
                }
                Err(error)
            }
        }
    }
    pub fn redo(&mut self, editor: &Editor) -> Result<(), String> {
        if !self.editable(editor) {
            return Err(
                "Model binding redo is disabled during Play, previews and remote sessions".into(),
            );
        }
        let bindings = self.bindings.as_mut().ok_or("Open model bindings first")?;
        let previous = bindings.document().clone();
        bindings.redo();
        match Self::load_all(bindings, self.room_identity.as_ref()).and_then(|loaded| {
            Self::validate_candidate(
                editor,
                bindings.document(),
                &loaded,
                self.reserved_scene_models,
            )?;
            Ok(loaded)
        }) {
            Ok(loaded) => {
                self.loaded = loaded;
                self.retire_character_playback();
                Ok(())
            }
            Err(error) => {
                if bindings.document() != &previous {
                    bindings.undo();
                }
                Err(error)
            }
        }
    }
    fn instance(pose: orr_view::Transform3, local: LocalTransform) -> orr_render::StaticInstance {
        let offset = pose.rot.rotate(orr_view::Vec3::new(
            local.translation[0],
            local.translation[1],
            local.translation[2],
        ));
        let q = orr_view::Quat::new(
            local.rotation[0],
            local.rotation[1],
            local.rotation[2],
            local.rotation[3],
        );
        orr_render::StaticInstance {
            translation: (pose.pos + offset).to_array(),
            rotation: (pose.rot * q).normalize().to_array(),
            scale: local.scale,
        }
    }
    #[cfg(feature = "animated-models")]
    fn animated_instance(
        body: orr_view::Transform3,
        local: LocalTransform,
    ) -> orr_model::animation::Matrix4 {
        let offset = body.rot.rotate(orr_view::Vec3::new(
            local.translation[0],
            local.translation[1],
            local.translation[2],
        ));
        let rotation = orr_view::Quat::new(
            local.rotation[0],
            local.rotation[1],
            local.rotation[2],
            local.rotation[3],
        );
        orr_model::animation::Trs {
            translation: (body.pos + offset).to_array(),
            rotation: (body.rot * rotation).normalize().to_array(),
            scale: local.scale,
        }
        .matrix()
    }
    /// Bound-content preflight also runs without a GPU. Reserve five procedural
    /// draw kinds so all accepted sidecars fit the composed viewport contract.
    fn validate_candidate(
        editor: &Editor,
        document: &model_bindings::Document,
        loaded: &BTreeMap<String, LoadedAsset>,
        reserved_scene_models: usize,
    ) -> Result<(), String> {
        if !editor.yard_rows_coherent() {
            return Err("Wait for the current host GUID map before changing model bindings".into());
        }
        if document
            .bindings
            .len()
            .saturating_add(reserved_scene_models)
            > 256
        {
            return Err("Viewport model binding limit reached".into());
        }
        if editor.game().is_room()
            && (document.bindings.is_empty()
                || document.bindings.len() > 68
                || document.bindings.values().any(|binding| {
                    (binding.kind == ModelKind::Static && binding.animation.is_some())
                        || (binding.kind == ModelKind::Animated && binding.animation.is_none())
                        || (binding.kind == ModelKind::Animated
                            && !cfg!(feature = "room-animated-models"))
                }))
        {
            return Err("Room requires1..=68 supported, kind-consistent model bindings".into());
        }
        #[cfg(feature = "room-project")]
        if editor.game().is_room() {
            orr_sample::room_project::validate_decoded_model_budget(loaded.values())?;
        }
        let mut identities = std::collections::BTreeSet::new();
        #[cfg(feature="room-character")]
        if let Some(character) = editor.room_character() {
            Self::validate_room_character(editor, character, document, loaded)?;
        }
        let mut draws = 5_usize.saturating_add(reserved_scene_models.saturating_mul(2));
        for (guid, binding) in &document.bindings {
            identities.insert((
                binding.kind == ModelKind::Animated,
                &binding.package,
                &binding.asset,
                &binding.package_digest,
                &binding.source_hash,
            ));
            if identities.len().saturating_add(reserved_scene_models) > 8 {
                return Err(
                    "Viewport supports at most eight distinct verified model identities".into(),
                );
            }
            let asset = loaded
                .get(guid)
                .ok_or("Missing verified model cache entry")?;
            binding.validate(asset)?;
            let local = binding.transform;
            let row = editor
                .rows()
                .iter()
                .find(|row| row.guid.as_ref().is_some_and(|g| g.to_string() == *guid));
            if editor.game().is_room() {
                let row = row.ok_or("Room model binding GUID is absent from the current scene")?;
                let frame = editor
                    .snapshot()
                    .ok_or("Room snapshot missing")?
                    .predicted();
                // Presentation may hide a collected key. Admission instead checks
                // the coherent GUID map against the actual entity generation/body.
                if !frame.exists(row.entity)
                    || !row
                        .components
                        .iter()
                        .any(|component| component == "orr_physics3d::Body")
                {
                    return Err("Room model binding has no current scene body".into());
                }
            }
            let row_pose = row.and_then(|row| {
                editor
                    .yard_frame()
                    .poses
                    .iter()
                    .find(|(e, _)| *e == row.entity)
                    .map(|(_, pose)| *pose)
            });
            let draw_count = match binding.kind {
                ModelKind::Static => {
                    let model = asset
                        .static_model()
                        .ok_or("Static binding has no verified static model")?;
                    orr_render::StaticInstance {
                        translation: local.translation,
                        rotation: local.rotation,
                        scale: local.scale,
                    }
                    .validate_for(model)
                    .map_err(|e| e.to_string())?;
                    if editor.game().is_room() {
                        for x_position in [-16.0, 16.0] {
                            for y_position in [-4.0, 4.0] {
                                for z_position in [-16.0, 16.0] {
                                    let body_pose = orr_view::Transform3 {
                                        pos: orr_view::Vec3::new(
                                            x_position, y_position, z_position,
                                        ),
                                        rot: orr_view::Quat::IDENTITY,
                                    };
                                    Self::instance(body_pose, local)
                                        .validate_for(model)
                                        .map_err(|error| {
                                            format!("room reachable model placement: {error}")
                                        })?;
                                }
                            }
                        }
                    }
                    if let Some(pose) = row_pose {
                        Self::instance(pose, local)
                            .validate_for(model)
                            .map_err(|e| e.to_string())?;
                    }
                    model.source().primitives.len()
                }
                ModelKind::Animated => {
                    #[cfg(feature = "animated-models")]
                    {
                        let model = asset
                            .animated_model()
                            .ok_or("Animated binding has no verified animated model")?;
                        let animation = binding
                            .animation
                            .ok_or("Animated binding has no clip descriptor")?;
                        let clip = model
                            .source()
                            .clips
                            .get(animation.clip_index as usize)
                            .ok_or("Animated binding clip is out of range")?;
                        let clip_zero_pose = model
                            .sample_clip(animation.clip_index, 0.0)
                            .map_err(|e| e.to_string())?;
                        let clip_end_pose = model
                            .sample_clip(animation.clip_index, clip.duration())
                            .map_err(|error| error.to_string())?;
                        let rest_pose = model.rest_pose().map_err(|error| error.to_string())?;
                        let transform = row_pose.map_or_else(
                            || {
                                orr_model::animation::Trs {
                                    translation: local.translation,
                                    rotation: local.rotation,
                                    scale: local.scale,
                                }
                                .matrix()
                            },
                            |body| Self::animated_instance(body, local),
                        );
                        for sampled_pose in [&rest_pose, &clip_zero_pose, &clip_end_pose] {
                            orr_render::SkinnedInstance {
                                pose: sampled_pose,
                                transform,
                            }
                            .validate_for(model)
                            .map_err(|error| error.to_string())?;
                        }
                        if editor.game().is_room() {
                            for x_position in [-16.0, 16.0] {
                                for y_position in [-4.0, 4.0] {
                                    for z_position in [-16.0, 16.0] {
                                        let body_pose = orr_view::Transform3 {
                                            pos: orr_view::Vec3::new(
                                                x_position, y_position, z_position,
                                            ),
                                            rot: orr_view::Quat::IDENTITY,
                                        };
                                        let instance_transform =
                                            Self::animated_instance(body_pose, local);
                                        for sampled_pose in
                                            [&rest_pose, &clip_zero_pose, &clip_end_pose]
                                        {
                                            orr_render::SkinnedInstance {
                                                pose: sampled_pose,
                                                transform: instance_transform,
                                            }
                                            .validate_for(model)
                                            .map_err(|error| {
                                                format!("room reachable animated placement: {error}")
                                            })?;
                                        }
                                    }
                                }
                            }
                            if let Some(body_pose) = row_pose {
                                let instance_transform = Self::animated_instance(body_pose, local);
                                for sampled_pose in [&rest_pose, &clip_zero_pose, &clip_end_pose] {
                                    orr_render::SkinnedInstance {
                                        pose: sampled_pose,
                                        transform: instance_transform,
                                    }
                                    .validate_for(model)
                                    .map_err(|error| {
                                        format!("room current animated placement: {error}")
                                    })?;
                                }
                            }
                        }
                        model.source().primitives.len()
                    }
                    #[cfg(not(feature = "animated-models"))]
                    {
                        return Err(
                            "Animated model bindings require the animated-models feature".into(),
                        );
                    }
                }
            };
            draws = draws
                .checked_add(draw_count)
                .ok_or("Model draw count overflow")?;
            if draws > orr_render::imported_scene::MAX_IMPORTED_DRAWS {
                return Err("Viewport model draw limit exceeded".into());
            }
        }
        #[cfg(feature = "room-project")]
        if editor.game().is_room() {
            let animation_bindings = document
                .bindings
                .iter()
                .map(|(guid, binding)| {
                    loaded
                        .get(guid)
                        .map(|asset| (binding, asset))
                        .ok_or_else(|| "Missing verified Room animation asset".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            orr_sample::room_project::validate_animation_workload(animation_bindings)?;
        }
        Ok(())
    }
    pub fn placements(&self, editor: &Editor) -> Vec<ModelPlacement> {
        if !self.scene_matches_in_view(editor) {
            return Vec::new();
        }
        let Some(bindings) = &self.bindings else {
            return Vec::new();
        };
        let Some(rows) = editor.bound_rows() else {
            return Vec::new();
        };
        bindings
            .document()
            .bindings
            .iter()
            .filter(|(_, binding)| binding.kind == ModelKind::Static)
            .filter_map(|(guid, binding)| {
                let entity = rows.entity(guid)?;
                let pose = rows.pose(entity)?;
                let loaded = self.loaded.get(guid)?;
                binding.validate(loaded).ok()?;
                Some(ModelPlacement {
                    entity,
                    model: loaded.static_model()?.clone(),
                    instance: Self::instance(pose, binding.transform),
                })
            })
            .collect()
    }
    /// Read clip metadata from the currently admitted character binding/cache.
    /// This is not a filesystem reload or a mutation of the authoring draft.
    #[cfg(feature = "room-character")]
    pub(crate) fn character_clips(&self, editor: &Editor) -> Result<Vec<CharacterClip>, String> {
        if !editor.game().is_room() || !editor.spec().is_local()
            || !self.scene_matches(editor) || !editor.yard_rows_coherent()
        { return Err("Character clips require the coherent local Room model source".into()); }
        let character = editor.room_character().ok_or("Room character is unavailable")?;
        let binding = self.bindings.as_ref().and_then(|bindings| bindings.document().bindings.get(&character.player))
            .ok_or("Character model binding is unavailable")?;
        let loaded = self.loaded.get(&character.player).ok_or("Reload verified character model assets")?;
        binding.validate(loaded)?;
        if binding.animation != Some(AnimationDescriptor { clip_index: character.searching, playback: PlaybackMode::Loop }) {
            return Err("Character searching clip and model binding differ".into());
        }
        let model = loaded.animated_model().ok_or("Character model is not animated")?;
        if character.mapped_clips().any(|index| model.source().clips.get(index as usize).is_none()) {
            return Err("Character mapping refers to an unavailable clip".into());
        }
        model.source().clips.iter().enumerate().map(|(index, clip)| {
            Ok(CharacterClip { index: u32::try_from(index).map_err(|_| "Character clip index exceeds u32")?,
                name: clip.name.clone(), seconds: clip.duration() })
        }).collect()
    }

    /// Validate both presentation documents before committing a character edit.
    #[cfg(feature="room-character")]
    pub fn apply_character_mapping(&mut self, editor: &mut Editor, character: &orr_sample::room_character::Document) -> Result<(), String> {
        if !self.editable(editor) { return Err("Character authoring requires coherent local Edit mode".into()); }
        if !self.room_character_enabled || editor.room_character().is_none() { return Err("Character authoring requires an admitted character project".into()); }
        let bindings = self.bindings.as_ref().ok_or("Room model bindings missing")?;
        let mut candidate = bindings.document().clone();
        let binding = candidate.bindings.get_mut(&character.player).ok_or("Character player model missing")?;
        binding.animation = Some(AnimationDescriptor { clip_index: character.searching, playback: PlaybackMode::Loop });
        let animation = binding.animation.unwrap();
        Self::validate_room_character(editor, character, &candidate, &self.loaded)?;
        self.bindings.as_mut().unwrap().set_character_animation(&character.player, animation)?;
        editor.install_room_character(character.clone())?;
        self.retire_character_playback();
        Ok(())
    }
    #[cfg(feature = "room-character")]
    pub fn validate_room_character(
        editor: &Editor,
        character: &orr_sample::room_character::Document,
        document: &model_bindings::Document,
        loaded: &BTreeMap<String, LoadedAsset>,
    ) -> Result<(), String> {
        if !editor.game().is_room() || !editor.spec().is_local() || !editor.yard_rows_coherent() {
            return Err("Room character requires a coherent local Room snapshot".into());
        }
        let snapshot = editor.snapshot().ok_or("Room character requires a coherent snapshot")?;
        let mut index = orr_reflect::SceneIndex::default();
        for row in editor.rows() {
            if let Some(guid) = &row.guid {
                index.insert(guid.clone(), row.entity);
            }
        }
        let assets = loaded.values().map(|asset| {
            ((asset.package().to_owned(), asset.asset().to_owned()), asset.clone())
        }).collect();
        let models = orr_sample::room_project::PreparedModels {
            // This admission is CPU-only; no filesystem path is read or written.
            path: PathBuf::new(),
            document: document.clone(),
            assets,
            character: Some(character.clone()),
        };
        // Use the exact runtime closure, aggregate budget and composed placement
        // checks, including all three clips at reachable room corners. Clip edits
        // must not save a document which the native consumer rejects on reopen.
        orr_sample::room_view::admit_presentation(snapshot.predicted(), &index, &models)
    }
    /// Animated bindings are sampled at an absolute time from the same
    /// immutable Yard snapshot used for body poses. Edit/Stop returns the
    /// asset's rest pose; Play tick 0 and Seek 0 sample clip time zero.
    #[cfg(feature = "animated-models")]
    pub fn animated_placements(&self, editor: &Editor) -> Result<Vec<AnimatedPlacement>, String> {
        if !self.scene_matches_in_view(editor) {
            return Ok(Vec::new());
        }
        let Some(bindings) = &self.bindings else {
            return Ok(Vec::new());
        };
        let Some(rows) = editor.bound_rows() else {
            return Ok(Vec::new());
        };
        let Some(snapshot) = editor.snapshot() else {
            return Ok(Vec::new());
        };
        let room_animation = editor.game().is_room() && self.room_character_enabled;
        #[cfg(not(feature="room-character"))]
        if room_animation { return Err("Room animated rendering requires explicit editor room-character support".into()); }
        #[cfg(feature="room-character")]
        let room_character = if room_animation {
            Some(editor.room_character().ok_or("Room animated rendering requires an installed character descriptor; reopen the project")?)
        } else { None };
        let mut placements = Vec::new();
        for (guid, binding) in &bindings.document().bindings {
            if binding.kind != ModelKind::Animated {
                continue;
            }
            #[cfg(feature="room-character")]
            if room_character.is_some_and(|character| character.player != *guid) {
                return Err("Room animated binding differs from admitted player".into());
            }
            let Some(entity) = rows.entity(guid) else {
                if room_animation { return Err("Room character GUID is absent from the coherent scene".into()); }
                continue;
            };
            #[cfg(feature="room-character")]
            if room_character.is_some()
                && !snapshot.predicted().get::<orr_sample::room_game::RoomActor>(entity)
                    .is_some_and(|actor| actor.kind == orr_sample::room_game::PLAYER) {
                return Err("Room character GUID no longer names the current PLAYER; reopen or repair the project".into());
            }
            let Some(body_pose) = rows.pose(entity) else {
                if room_animation { return Err("Room character has no current generation-bearing body pose".into()); }
                continue;
            };
            let Some(loaded) = self.loaded.get(guid) else {
                if room_animation { return Err("Room character verified asset cache is missing".into()); }
                continue;
            };
            if let Err(error) = binding.validate(loaded) {
                if room_animation { return Err(format!("Room character binding/cache mismatch: {error}")); }
                continue;
            }
            let Some(model) = loaded.animated_model().cloned() else {
                if room_animation { return Err("Room character cache is not animated".into()); }
                continue;
            };
            let animation = binding
                .animation
                .ok_or_else(|| format!("{guid}: animated binding has no clip descriptor"))?;
            #[cfg(feature="room-character")]
            let animation = if let Some(character) = room_character {
                if animation.clip_index != character.searching || animation.playback != PlaybackMode::Loop {
                    return Err("Room character searching default no longer matches the model binding".into());
                }
                AnimationDescriptor { clip_index: character.clip(orr_sample::room_character::state(snapshot.predicted())), playback: PlaybackMode::Loop }
            } else { animation };
            let duration = model
                .source()
                .clips
                .get(animation.clip_index as usize)
                .ok_or_else(|| {
                    format!(
                        "{guid}: animation clip {} is unavailable",
                        animation.clip_index
                    )
                })?
                .duration();
            let absolute_time =
                crate::yard_animation::snapshot_clip_time(snapshot, duration, animation.playback)?;
            let playback_time = match (editor.mode(), absolute_time) {
                (Mode::Play, Some(time)) => Some(time),
                (Mode::Play, None) => {
                    return Err(format!("{guid}: Play mode has no host timeline"))
                }
                (Mode::Edit, Some(_)) => {
                    return Err(format!("{guid}: Edit mode has a stale Play snapshot"))
                }
                // Stopped and Edit scenes deliberately show the bind/rest pose.
                (Mode::Edit, None) => None,
            };
            let sample_generic = || match playback_time {
                Some(time) => model
                    .sample_clip(animation.clip_index, time)
                    .map_err(|e| format!("{guid}: sample animation clip: {e}")),
                None => model
                    .rest_pose()
                    .map_err(|e| format!("{guid}: sample rest pose: {e}")),
            };
            #[cfg(feature="room-character")]
            let (pose, facing_yaw) = if let Some(character) = room_character {
                let mut playback = self.room_character_playback.borrow_mut();
                if playback.0.as_ref().is_none_or(|revision| !std::sync::Arc::ptr_eq(revision, editor.room_character_revision())) {
                    playback.1.reset();
                    playback.0 = Some(editor.room_character_revision().clone());
                }
                let context = orr_sample::room_character::PlaybackContext {
                    entity,
                    tick_rate: snapshot.tick_rate(),
                    rest: playback_time.is_none(),
                    revision: snapshot.timeline().map_or(0, |timeline| timeline.epoch),
                };
                let pose = playback.1.observe(character, &model, snapshot.predicted(), context)?.clone();
                let yaw = playback.1.facing_yaw(character, &model, snapshot.predicted(), context)?;
                (pose, yaw)
            } else { (sample_generic()?, 0.0) };
            #[cfg(not(feature="room-character"))]
            let pose = sample_generic()?;
            #[cfg(feature="room-character")]
            let instance = if room_character.is_some_and(|character|character.motion.and_then(|motion|motion.facing).is_some()) {
                orr_sample::room_view::facing_world_matrix(body_pose, binding.transform, facing_yaw)?
            } else { Self::animated_instance(body_pose, binding.transform) };
            #[cfg(not(feature="room-character"))]
            let instance = Self::animated_instance(body_pose, binding.transform);
            placements.push(AnimatedPlacement {
                entity,
                instance,
                model,
                pose,
            });
        }
        Ok(placements)
    }
    /// Loads an existing local sidecar once per scene identity, never a remote host path.
    fn sync_scene(&mut self, editor: &Editor) {
        if !editor.yard_rows_coherent() {
            return;
        }
        let Ok(scene) = Self::local_scene(editor) else {
            return;
        };
        let key = scene.to_string_lossy().into_owned();
        if self.seen_scene.as_ref() == Some(&key) {
            return;
        }
        self.seen_scene = Some(key);
        if Self::sidecar(&scene).exists() {
            if let Err(e) = self.open_for_editor(editor, false) {
                self.error = Some(e);
            }
        }
    }
    fn discard_bindings(&mut self) {
        self.cancel_draft_preview();
        self.batch = Default::default();
        self.bindings = None;
        self.loaded.clear();
        self.retire_character_playback();
        self.candidate = None;
        self.confirm_discard = false;
        self.error = None;
    }

    pub fn show(&mut self, ui: &mut Ui, editor: &Editor) {
        // Cancellation is safe even when the host is read-only or has changed game.
        if draft_preview_cancel_button(ui,self.draft_preview_active()) {self.cancel_draft_preview();}
        if editor.game() != EditorGame::Yard3D && !editor.game().is_room() {
            return;
        }
        self.sync_scene(editor);
        let preview_eligible = self.editable_in_view(editor) && editor.selected_guid().is_some()
            && self.bindings.is_some() && self.candidate.as_ref().is_some_and(|(package,asset,kind,_)|package==&self.package && asset==&self.asset && *kind==self.kind);
        let blockout_editable = self.editable_in_view(editor);
        let blockout_root = if self.scene_matches_in_view(editor) {
            self.bindings
                .as_ref()
                .ok_or_else(|| "Open model bindings before authoring a box".to_owned())
                .and_then(Bindings::project_root)
        } else {
            Err("Open model bindings for the admitted local scene before authoring a box".into())
        };
        if let Some(baked) = self.blockout.show(ui, blockout_root, blockout_editable) {
            self.package = baked.package;
            self.asset = baked.asset;
            self.kind = ModelKind::Static;
            self.candidate = None;
        }
        let orphaned = self.orphaned_guids(editor).map_or(0, |guids| guids.len());
        crate::theme::collapsing(ui, "Static model binding", |ui| {
            ui.weak("Presentation only · scene and model saves/undo are separate");
            if draft_preview_start_button(ui,preview_eligible) {self.error=self.begin_draft_preview(editor).err();}
            ui.weak("Model draft preview is temporary. Assign and Save remain explicit; colliders and game state are unchanged.");
            if !editor.spec().is_local() { ui.label("Remote host paths are not local asset authority"); return; }
            ui.add_enabled_ui(editor.mode() == Mode::Edit && editor.can_mutate(), |ui| {
                ui.horizontal(|ui| { ui.label("Project"); ui.text_edit_singleline(&mut self.project); });
                ui.horizontal(|ui| {
                    if ui.button("Create model bindings").clicked() { self.error = self.open_for_editor(editor, true).err(); }
                    if ui.button("Open model bindings").clicked() { self.error = self.open_for_editor(editor, false).err(); }
                });
                if self.bindings.is_some() {
                    if let Some(bindings) = &self.bindings {
                        if let Some(current) = editor.selected_guid().and_then(|guid| bindings.document().bindings.get(&guid.to_string())) {
                            let label = current.animation.map_or_else(
                                || format!("Assigned static model: {}/{}", current.package, current.asset),
                                |a| format!("Assigned animated model: {}/{} · clip {} ({:?})", current.package, current.asset, a.clip_index, a.playback),
                            );
                            ui.label(label);
                        }
                        if orphaned > 0 { ui.colored_label(egui::Color32::YELLOW, format!("{orphaned} orphan GUID binding(s); no handle rebinding")); }
                    }
                    if !self.scene_matches_in_view(editor) { ui.colored_label(egui::Color32::YELLOW, "Bindings belong to a different scene; save/discard before opening this scene's bindings"); }
                    let editable = self.editable_in_view(editor);
                    ui.add_enabled_ui(editable, |ui| {
                        let has_binding = editor.selected_guid().is_some_and(|guid| {
                            self.bindings.as_ref().is_some_and(|bindings| {
                                bindings.document().bindings.contains_key(&guid.to_string())
                            })
                        });
                        if ui.add_enabled(orphaned > 0, egui::Button::new("Remove orphan model bindings")).clicked() {
                            self.error = self.remove_orphaned(editor).map(|_| ()).err();
                        }
                        if ui.add_enabled(has_binding, egui::Button::new("Use selected model settings")).clicked() {
                            self.error = self.use_selected_settings(editor).err();
                        }
                        ui.horizontal(|ui| {
                            ui.label("Model kind");
                            ui.selectable_value(&mut self.kind, ModelKind::Static, "Static");
                            #[cfg(feature = "animated-models")]
                            if !editor.game().is_room() || cfg!(feature = "room-animated-models") {
                                ui.selectable_value(&mut self.kind, ModelKind::Animated, "Animated");
                            }
                        });
                        ui.horizontal(|ui| { ui.label("Package"); ui.text_edit_singleline(&mut self.package); });
                        ui.horizontal(|ui| { ui.label("Asset"); ui.text_edit_singleline(&mut self.asset); });
                        if ui.button("Load model asset").clicked() { self.error = self.load_candidate(editor).err(); }
                        #[cfg(feature = "animated-models")]
                        if let Some((package, asset, kind, loaded)) = self.candidate.as_ref().filter(|(p, a, k, _)| p == &self.package && a == &self.asset && *k == self.kind) {
                            if *kind == ModelKind::Animated {
                                if let Some(model) = loaded.animated_model() {
                                    let clips = &model.source().clips;
                                    let label = clips.get(self.animation.clip_index as usize).map_or_else(
                                        || "Select a clip".to_owned(),
                                        |clip| format!("{}: {} ({:.2}s)", self.animation.clip_index, clip.name, clip.duration()),
                                    );
                                    egui::ComboBox::from_label("Animation clip").selected_text(label).show_ui(ui, |ui| {
                                        for (index, clip) in clips.iter().enumerate() {
                                            let Ok(index) = u32::try_from(index) else { continue };
                                            ui.selectable_value(&mut self.animation.clip_index, index, format!("{index}: {} ({:.2}s)", clip.name, clip.duration()));
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label("Playback");
                                        ui.selectable_value(&mut self.animation.playback, PlaybackMode::Once, "Once");
                                        ui.selectable_value(&mut self.animation.playback, PlaybackMode::Loop, "Loop");
                                    });
                                    ui.weak(format!("Loaded animated asset: {package}/{asset}"));
                                }
                            }
                        }
                        #[cfg(feature="animated-models")]
                        {
                            let eligible=editor.selected_guid().is_some() && self.pose_fit_candidate_matches();
                            if let Some(sphere)=self.show_pose_fit_controls(ui,eligible,self.editable_in_view(editor)) {
                                self.error=if sphere {self.fit_selected_pose_sphere(editor)} else {self.fit_selected_pose_box(editor)}.err();
                            }
                        }
                        if ui.add_enabled(editor.selected_guid().is_some(), egui::Button::new("Fit rest model to box"))
                            .on_hover_text("Center verified rest geometry and scale uniformly with 1% space. Resets local rotation; changes the draft only.")
                            .clicked() { self.error = self.fit_selected_box(editor).err(); }
                        if ui.add_enabled(editor.selected_guid().is_some(), egui::Button::new("Fit rest model to sphere"))
                            .on_hover_text("Center the rest bounds inside a sphere with uniform scale and 1% space. Resets local rotation; draft only.")
                            .clicked() { self.error = self.fit_selected_sphere(editor).err(); }
                        for (label, values) in [("Offset", &mut self.transform.translation), ("Scale", &mut self.transform.scale)] {
                            ui.horizontal(|ui| { ui.label(label); for value in values { ui.add(egui::DragValue::new(value).speed(0.05)); } });
                        }
                        ui.weak("Local axis quarter turns (degrees); draft only");
                        for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                            ui.horizontal_wrapped(|ui| {
                                for direction in [-1_i8, 1] {
                                    let label = format!("Rotate {name} {:+}", i16::from(direction) * 90);
                                    if ui.button(label).clicked() { self.error = self.rotate_local_quarter(editor, axis, direction).err(); }
                                }
                            });
                        }
                        if ui.button("Reset model rotation").clicked() { self.error = self.reset_local_rotation(editor).err(); }
                        ui.horizontal(|ui| { ui.label("Local quaternion xyzw"); for value in &mut self.transform.rotation { ui.add(egui::DragValue::new(value).speed(0.01)); } });
                        let assign_label = if self.kind == ModelKind::Static { "Assign static model" } else { "Assign animated model" };
                        if ui.add_enabled(editor.selected_guid().is_some(), egui::Button::new(assign_label)).clicked() { self.error = self.assign(editor).err(); }
                        self.show_batch(ui, editor);
                        ui.horizontal(|ui| {
                            if ui.button("Remove model").clicked() {
                                self.error = self.remove(editor).err();
                            }
                            if ui.button("Undo model").clicked() { self.error = self.undo(editor).err(); }
                            if ui.button("Redo model").clicked() { self.error = self.redo(editor).err(); }
                            if ui.button("Reload verified models").clicked() { self.error = self.reload(editor).err(); }
                        });
                    });
                    // An old sidecar remains saveable after Save As changes scene identity.
                    if ui.button("Save model bindings").clicked() { self.error = self.save(editor).err(); }
                    if self.bindings.as_ref().is_some_and(Bindings::dirty) { ui.colored_label(egui::Color32::YELLOW, "Model bindings have unsaved changes (scene Save does not save these)"); }
                    if self.confirm_discard {
                        ui.colored_label(egui::Color32::YELLOW, "Discard unsaved model bindings?");
                        ui.horizontal(|ui| {
                            if ui.button("Discard model changes and close").clicked() { self.discard_bindings(); }
                            if ui.button("Keep model bindings open").clicked() { self.confirm_discard = false; }
                        });
                    } else if ui.button("Discard model bindings").clicked() {
                        if self.bindings.as_ref().is_some_and(Bindings::dirty) { self.confirm_discard = true; }
                        else { self.discard_bindings(); }
                    }
                }
                if let Some(error) = &self.error { ui.colored_label(egui::Color32::RED, error); }
            });
        });
    }
}

#[cfg(feature = "animated-models")]
fn parse_pose_seconds(text: &str, duration: f32) -> Result<f32, String> {
    let seconds = text.trim().parse::<f64>().map_err(|_| {
        "Fit pose seconds must be a finite time within the selected clip".to_owned()
    })?;
    if !seconds.is_finite()
        || seconds < 0.0
        || !duration.is_finite()
        || seconds > f64::from(duration)
    {
        return Err("Fit pose seconds must be finite and within 0..selected clip duration".into());
    }
    Ok(seconds as f32)
}
#[cfg(all(test, feature = "animated-models"))]
#[path = "model_panel/pose_fit_panel_tests.rs"]
mod pose_fit_panel_tests;
#[cfg(all(test,target_os="linux",feature="animated-models"))]
#[path="model_panel/pose_fit_integration_tests.rs"]
mod pose_fit_integration_tests;

fn draft_preview_start_button(ui:&mut Ui,enabled:bool)->bool {
    ui.add_enabled(enabled,egui::Button::new("Preview model draft on selected object")).clicked()
}
fn draft_preview_cancel_button(ui:&mut Ui,active:bool)->bool {
    active && ui.button("Cancel model draft preview").clicked()
}
#[cfg(test)]
#[path="model_panel/draft_preview_panel_tests.rs"]
mod draft_preview_panel_tests;

#[cfg(all(test,target_os="linux",feature="animated-models"))]
#[path="model_panel/draft_preview_integration_tests.rs"]
mod draft_preview_integration_tests;
