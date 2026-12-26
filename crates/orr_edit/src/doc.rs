//! [`EditorDoc`]: the edit-mode document.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::sync::Arc;

use orr_ecs::{ComponentRegistry, Frame};
use orr_fp::FrameRng;
use orr_reflect::{Guid, Scene, SceneIndex, TypeKind, TypeRegistry, Value};
use orr_session::PlayConfig;
use orr_sim::{Game, Simulation};

use crate::error::EditError;
use crate::op::{Applied, HistoryEntry, Op, Origin};
use crate::query::View;
use crate::scene_ops::{self, Effect, Refs};

/// Host-owned, fallible admission after ordinary scene baking.
///
/// Implementations resolve pinned external assets only while baking, then put
/// all authoritative content in the candidate frame. They must not retain a
/// mutable simulation authority outside that frame. Failure discards the
/// candidate and preserves the live document and preview.
pub trait BakeAdmission: Send + Sync {
    /// Validate raw source text before parsing or preserving it for a future save.
    /// The default preserves existing host admission behavior.
    fn admit_source(&self, _text: &str) -> Result<(), EditError> { Ok(()) }

    /// Admit and validate the fully baked candidate before publication.
    fn admit(&self, scene: &Scene, frame: &mut Frame, index: &SceneIndex) -> Result<(), EditError>;

    /// Whether reflected debug edits during play are supported. Asset-backed
    /// hosts may prohibit them until they have a runtime validation contract.
    fn allow_play_edits(&self) -> bool {
        true
    }
}

#[cfg(feature = "linked-prefabs")]
type PrefabMetadata = std::collections::BTreeMap<orr_reflect::Guid, orr_reflect::PrefabLink>;

/// One applied op with what is needed to run it again and to take it back.
#[derive(Clone, Debug)]
struct Step {
    forward: Op,
    inverse: Op,
}

#[derive(Clone, Debug)]
struct Entry {
    #[cfg(feature = "linked-prefabs")]
    prefab_metadata: Option<(PrefabMetadata, PrefabMetadata)>,
    id: u64,
    label: String,
    origin: Origin,
    steps: Vec<Step>,
}

struct Tx {
    label: String,
    origin: Origin,
    steps: Vec<Step>,
    snapshot: Option<TxSnapshot>,
}

// Asset-backed rollback must not re-read a file which can disappear between
// begin and rollback. This is edit-mode state, not simulation authority.
struct TxSnapshot {
    scene: Scene,
    frame: Frame,
    index: SceneIndex,
    next_guid: u32,
    revision: u64,
    redo: Vec<Entry>,
}

/// The document an editor (or an agent) edits: a [`Scene`] with a baked
/// preview `Frame`, kept in sync after every edit, and one undo history.
///
/// Every change goes through [`apply`](Self::apply), whoever makes it, so a
/// person and an agent share one undo stack. The preview frame is baked from
/// the scene with the same code a play session uses, so the frame you see
/// while editing is the frame play starts from (checksum included).
///
/// Nothing here touches a window, a socket or a clock.
pub struct EditorDoc {
    /// Opaque identity for optimistic concurrency guards. Not scene or
    /// simulation state: never serialized into a frame or its checksum.
    pub(crate) instance_id: u128,
    pub(crate) scene: Scene,
    pub(crate) types: Arc<TypeRegistry>,
    pub(crate) frame_registry: Arc<ComponentRegistry>,
    pub(crate) seed: u64,
    pub(crate) admission: Option<Arc<dyn BakeAdmission>>,
    pub(crate) frame: Frame,
    pub(crate) index: SceneIndex,
    /// Text the document was loaded from or last saved as.
    source: Option<String>,
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    /// History id at the last load or save (0 = start).
    clean_id: u64,
    /// History ids in effect at the last load or save.
    saved: Vec<u64>,
    /// The loaded text is not what the scene file holds.
    detached: bool,
    next_id: u64,
    pub(crate) next_guid: u32,
    tx: Option<Tx>,
    pub(crate) proposals: crate::proposal::Proposals,
    /// Counts every change of the preview frame (see [`EditorDoc::revision`]).
    revision: u64,
}

impl EditorDoc {
    // ---- creation and loading ----

    /// An empty scene. `frame_registry` must be the one the game's
    /// `Simulation` uses (see [`for_game`](Self::for_game)); `seed` seeds the
    /// `FrameRng` of the preview frame (and so of a play session).
    pub fn new(
        types: TypeRegistry,
        frame_registry: Arc<ComponentRegistry>,
        seed: u64,
    ) -> Result<Self, EditError> {
        Self::from_scene(Scene::default(), types, frame_registry, seed)
    }

    /// An empty scene for game `G` (registry from `Simulation::<G>::build_registry()`).
    pub fn for_game<G: Game>(types: TypeRegistry, seed: u64) -> Result<Self, EditError> {
        Self::new(types, Simulation::<G>::build_registry(), seed)
    }

    /// Loads scene text. Comments are kept. The document is not dirty, and
    /// [`to_yaml`](Self::to_yaml) returns `text` byte for byte until the first edit.
    pub fn from_yaml(
        text: &str,
        types: TypeRegistry,
        frame_registry: Arc<ComponentRegistry>,
        seed: u64,
    ) -> Result<Self, EditError> {
        let scene = Scene::parse(text, &types)?;
        let mut doc = Self::from_scene(scene, types, frame_registry, seed)?;
        doc.source = Some(text.to_string());
        Ok(doc)
    }

    /// Wraps a scene (already valid for `types`).
    pub fn from_scene(
        scene: Scene,
        types: TypeRegistry,
        frame_registry: Arc<ComponentRegistry>,
        seed: u64,
    ) -> Result<Self, EditError> {
        Self::from_scene_with_admission(scene, types, frame_registry, seed, None)
    }

    /// Loads text through the same fallible admission used by every rebake.
    pub fn from_yaml_with_admission(
        text: &str,
        types: TypeRegistry,
        frame_registry: Arc<ComponentRegistry>,
        seed: u64,
        admission: Option<Arc<dyn BakeAdmission>>,
    ) -> Result<Self, EditError> {
        if let Some(policy) = admission.as_deref() { policy.admit_source(text)?; }
        let scene = Scene::parse(text, &types)?;
        let mut doc =
            Self::from_scene_with_admission(scene, types, frame_registry, seed, admission)?;
        doc.source = Some(text.to_string());
        Ok(doc)
    }

    /// Creates a document with a host-owned asset admission policy. All edits,
    /// staging, undo/redo and loads preserve this policy; play copies its frame.
    pub fn from_scene_with_admission(
        scene: Scene,
        types: TypeRegistry,
        frame_registry: Arc<ComponentRegistry>,
        seed: u64,
        admission: Option<Arc<dyn BakeAdmission>>,
    ) -> Result<Self, EditError> {
        let mismatch = types.check_against(&frame_registry);
        if !mismatch.is_empty() {
            return Err(EditError::RegistryMismatch(mismatch));
        }
        let types = Arc::new(types);
        let scene = canonicalize(scene, &types)?;
        let (frame, index) = bake(&scene, &types, &frame_registry, seed, admission.as_deref())?;
        let next_guid = next_free_guid(&scene, 1);
        Ok(Self {
            instance_id: new_instance_id(),
            scene,
            types,
            frame_registry,
            seed,
            admission,
            frame,
            index,
            source: None,
            undo: Vec::new(),
            redo: Vec::new(),
            clean_id: 0,
            saved: Vec::new(),
            detached: false,
            next_id: 1,
            next_guid,
            tx: None,
            proposals: Default::default(),
            revision: 0,
        })
    }

    /// Replaces the whole document with scene text. History is cleared and
    /// the document is clean. Refused (and nothing changes) if the text is
    /// invalid or a transaction is open.
    pub fn load_yaml(&mut self, text: &str) -> Result<(), EditError> {
        if self.tx.is_some() {
            return Err(EditError::TxOpen);
        }
        if let Some(policy) = self.admission.as_deref() { policy.admit_source(text)?; }
        let scene = canonicalize(Scene::parse(text, &self.types)?, &self.types)?;
        let (frame, index) = bake(
            &scene,
            &self.types,
            &self.frame_registry,
            self.seed,
            self.admission.as_deref(),
        )?;
        self.next_guid = next_free_guid(&scene, self.next_guid);
        self.scene = scene;
        self.frame = frame;
        self.index = index;
        self.source = Some(text.to_string());
        self.undo.clear();
        self.redo.clear();
        self.clean_id = 0;
        self.saved.clear();
        self.detached = false;
        self.proposals.clear();
        self.revision += 1;
        Ok(())
    }

    /// A copy for staging: same scene, frame (same entity handles), index and
    /// GUID counter; empty history, no proposals.
    pub(crate) fn fork(&self) -> Result<EditorDoc, EditError> {
        let frame = Frame::from_bytes(self.frame_registry.clone(), &self.frame.to_bytes())
            .map_err(|e| EditError::Invalid(format!("cannot copy the preview frame: {e}")))?;
        Ok(EditorDoc {
            instance_id: new_instance_id(),
            scene: self.scene.clone(),
            types: self.types.clone(),
            frame_registry: self.frame_registry.clone(),
            seed: self.seed,
            admission: self.admission.clone(),
            frame,
            index: self.index.clone(),
            source: None,
            undo: Vec::new(),
            redo: Vec::new(),
            clean_id: 0,
            saved: Vec::new(),
            detached: false,
            next_id: 1,
            next_guid: self.next_guid,
            tx: None,
            proposals: Default::default(),
            revision: 0,
        })
    }

    // ---- saving ----

    /// The document as scene text. Unedited since load or save: the exact
    /// text of that load or save. Otherwise regenerated, with the comments
    /// of the entities and components that still exist.
    pub fn to_yaml(&self) -> String {
        if !self.has_history_changes() {
            if let Some(s) = &self.source {
                return s.clone();
            }
        }
        let mut out = Scene {
            singletons: self.scene.singletons.clone(),
            entities: self.scene.entities.clone(),
            #[cfg(feature = "linked-prefabs")]
            prefab_links: self.scene.prefab_links.clone(),
            ..Scene::default()
        };
        out.carry_comments_from(&self.scene);
        out.to_yaml()
    }

    /// [`to_yaml`](Self::to_yaml), and marks the document clean (as saved).
    pub fn save_yaml(&mut self) -> String {
        let text = self.to_yaml();
        self.source = Some(text.clone());
        self.clean_id = self.top_id();
        self.saved = self.undo.iter().map(|e| e.id).collect();
        self.detached = false;
        text
    }

    /// True if the document differs from the last load or save, or is
    /// [detached](Self::is_detached). Undoing back to the saved state makes it clean again.
    pub fn is_dirty(&self) -> bool {
        self.detached || self.has_history_changes()
    }

    /// True while the document was loaded from something other than its scene file.
    pub fn is_detached(&self) -> bool {
        self.detached
    }

    /// Records that the last load did not come from the scene file, until the next load or save.
    pub fn mark_detached(&mut self) {
        self.detached = true;
    }

    fn has_history_changes(&self) -> bool {
        self.top_id() != self.clean_id || self.tx.as_ref().is_some_and(|t| !t.steps.is_empty())
    }

    /// How many history entries separate the document from the last load or
    /// save: the ones made since, plus the saved ones taken back. 0 when clean.
    pub fn unsaved_edits(&self) -> usize {
        let added = self.undo.iter().filter(|e| !self.saved.contains(&e.id)).count();
        let removed = self.saved.iter().filter(|id| !self.undo.iter().any(|e| e.id == **id)).count();
        let open = usize::from(self.tx.as_ref().is_some_and(|t| !t.steps.is_empty()));
        added + removed + open
    }

    fn top_id(&self) -> u64 {
        self.undo.last().map_or(0, |e| e.id)
    }

    // ---- reads ----

    /// The scene document (GUID form values).
    pub fn scene(&self) -> &Scene {
        &self.scene
    }
    /// The type registry (shared with play controllers).
    pub fn types(&self) -> &Arc<TypeRegistry> {
        &self.types
    }
    /// The component registry of the preview frame.
    pub fn frame_registry(&self) -> &Arc<ComponentRegistry> {
        &self.frame_registry
    }
    /// The baked preview frame, always in sync with the scene.
    pub fn frame(&self) -> &Frame {
        &self.frame
    }
    /// GUID to preview-frame entity map.
    pub fn index(&self) -> &SceneIndex {
        &self.index
    }
    /// Counts the changes of the preview frame (and its GUID map): it grows
    /// with every edit, undo, redo, rollback and load that touched the scene.
    /// A host compares it to know whether the frame it published is stale
    /// without hashing the frame.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Checksum of the preview frame.
    pub fn checksum(&self) -> u64 {
        self.frame.checksum()
    }
    /// The `FrameRng` seed of the preview frame.
    pub fn seed(&self) -> u64 {
        self.seed
    }
    /// Read-only queries on the preview frame.
    pub fn view(&self) -> View<'_> {
        View {
            types: &self.types,
            frame: &self.frame,
            index: &self.index,
        }
    }
    /// A paused [`PlayConfig`] with this document's seed, to pass to
    /// [`PlayController::start_play`](crate::PlayController::start_play).
    pub fn play_config(&self, player_count: u8, tick_rate: u32) -> PlayConfig {
        let mut cfg = PlayConfig::new(player_count, self.seed, tick_rate);
        cfg.start_paused = true;
        cfg
    }

    // ---- editing ----

    /// Applies one edit. Outside a transaction it is one undo step. Inside
    /// one it joins the transaction (consecutive `SetField`s on the same
    /// field are merged into one op). An invalid edit returns `Err` and
    /// changes nothing.
    ///
    /// If a transaction of another origin is open, returns [`EditError::TxBusy`].
    pub fn apply(&mut self, op: Op, origin: Origin) -> Result<Applied, EditError> {
        if let Some(tx) = &self.tx {
            if tx.origin != origin {
                return Err(EditError::TxBusy {
                    owner: tx.origin.to_string(),
                });
            }
        }
        let old_guid = self.next_guid;
        let backup = (self.admission.is_some() || self.scene.has_prefab_links()).then(|| self.scene.clone());
        let op = self.with_guid(op);
        let done = match scene_ops::apply(&mut self.scene, &self.types, &op) {
            Ok(done) => done,
            Err(error) => {
                self.next_guid = old_guid;
                return Err(error);
            }
        };
        if !done.changed {
            return Ok(Applied {
                guid: done.guid,
                changed: false,
            });
        }
        if let Err(e) = self.sync(std::slice::from_ref(&done.effect)) {
            self.next_guid = old_guid;
            if let Some(scene) = backup {
                // Admission used an isolated frame; restore the scene without
                // resolving the now potentially unavailable external asset.
                self.scene = scene;
            } else {
                let _ = scene_ops::apply(&mut self.scene, &self.types, &done.inverse);
                let _ = self.rebake();
            }
            return Err(e);
        }
        self.redo.clear();
        let mut steps = vec![Step {
            forward: done.forward,
            inverse: done.inverse,
        }];
        for op in self.follow_ups(&steps[0]) {
            let applied = scene_ops::apply(&mut self.scene, &self.types, &op).and_then(|next| {
                // Kept when unchanged too, so that each edit of a drag has the same steps to merge.
                steps.push(Step { forward: next.forward, inverse: next.inverse });
                self.sync(std::slice::from_ref(&next.effect))
            });
            if let Err(error) = applied {
                self.revert(&steps)?;
                return Err(error);
            }
        }
        match &mut self.tx {
            Some(tx) => push_coalescing(&mut tx.steps, steps),
            None => {
                let id = self.next_id;
                self.next_id += 1;
                self.undo.push(Entry {
                #[cfg(feature = "linked-prefabs")]
                prefab_metadata: None,
                    id,
                    label: steps[0].forward.describe(),
                    origin,
                    steps,
                });
            }
        }
        Ok(Applied {
            guid: done.guid,
            changed: true,
        })
    }

    /// The edits that [`orr_reflect::FollowUp`] adds to a just applied field edit.
    fn follow_ups(&self, step: &Step) -> Vec<Op> {
        let (Op::SetField { guid, component, .. }, Op::SetField { value: old, .. }) = (&step.forward, &step.inverse) else {
            return Vec::new();
        };
        let Some(follow_up) = self.types.get(component).and_then(|t| t.follow_up()) else {
            return Vec::new();
        };
        let Some(entity) = self.scene.entities.get(guid) else {
            return Vec::new();
        };
        let Some((_, new)) = entity.components.iter().find(|(name, _)| name == component) else {
            return Vec::new();
        };
        follow_up(old, new)
            .into_iter()
            .filter(|(other, _, _)| entity.components.iter().any(|(name, _)| name == other))
            .map(|(other, path, value)| Op::SetField { guid: guid.clone(), component: other.into(), path: path.into(), value })
            .collect()
    }

    /// Applies several ops as one transaction: all or nothing, one undo step.
    pub fn apply_batch(
        &mut self,
        label: &str,
        ops: Vec<Op>,
        origin: Origin,
    ) -> Result<Vec<Applied>, EditError> {
        // Preserve the existing transaction/rollback semantics, including
        // conservative revision invalidation on a rejected proposal preview.
        if self.admission.is_some() || self.scene.has_prefab_links() {
            self.apply_atomic_batch(label, ops, origin)
        } else {
            self.apply_batch_in_place(label, ops, origin)
        }
    }

    /// Applies a batch on an isolated copy, preserving all live document state
    /// on rejection or when every operation is a no-op. A successful changed
    /// batch becomes one undo entry. Existing transactional callers continue
    /// to use [`apply_batch`](Self::apply_batch).
    pub fn apply_atomic_batch(
        &mut self,
        label: &str,
        ops: Vec<Op>,
        origin: Origin,
    ) -> Result<Vec<Applied>, EditError> {
        self.stage_atomically(|staged| staged.apply_batch_in_place(label, ops, origin))
    }

    /// Linked authoring transaction: individual op type/reference checks, then
    /// one final metadata + scene bake/admission and a single undo entry.
    #[cfg(feature = "linked-prefabs")]
    pub(crate) fn apply_linked_batch(
        &mut self,
        label: &str,
        ops: Vec<Op>,
        links: PrefabMetadata,
        origin: Origin,
    ) -> Result<(), EditError> {
        self.stage_atomically(|staged| {
            let before = staged.scene.prefab_links.clone();
            let mut steps = Vec::new();
            for op in ops {
                let op = staged.with_guid(op);
                let done = scene_ops::apply(&mut staged.scene, &staged.types, &op)?;
                if done.changed { steps.push(Step { forward: done.forward, inverse: done.inverse }); }
            }
            if steps.is_empty() && before == links { return Ok(()); }
            staged.scene.prefab_links = links.clone();
            staged.rebake()?;
            let id = staged.next_id;
            staged.next_id += 1;
            staged.undo.push(Entry {
                id, label: label.into(), origin, steps,
                prefab_metadata: Some((before, links)),
            });
            staged.redo.clear();
            Ok(())
        })
    }

    /// Stages edits while retaining live document identity and proposal state.
    pub(crate) fn stage_atomically<T>(
        &mut self,
        action: impl FnOnce(&mut EditorDoc) -> Result<T, EditError>,
    ) -> Result<T, EditError> {
        // Never let a rejected suffix invalidate history or consume GUIDs.
        if self.tx.is_some() {
            return Err(EditError::TxOpen);
        }
        let mut staged = self.fork()?;
        staged.source = self.source.clone();
        staged.undo = self.undo.clone();
        staged.redo = self.redo.clone();
        staged.clean_id = self.clean_id;
        staged.saved = self.saved.clone();
        staged.next_id = self.next_id;
        staged.revision = self.revision;

        let out = action(&mut staged)?;
        if staged.revision != self.revision {
            // Preserve this document's identity and proposals; transfer only
            // state that a successful batch can change.
            self.scene = staged.scene;
            self.frame = staged.frame;
            self.index = staged.index;
            self.source = staged.source;
            self.undo = staged.undo;
            self.redo = staged.redo;
            self.clean_id = staged.clean_id;
            self.saved = staged.saved;
            self.next_id = staged.next_id;
            self.next_guid = staged.next_guid;
            self.revision = staged.revision;
        }
        Ok(out)
    }

    fn apply_batch_in_place(
        &mut self,
        label: &str,
        ops: Vec<Op>,
        origin: Origin,
    ) -> Result<Vec<Applied>, EditError> {
        self.begin_tx(label, origin.clone())?;
        let mut out = Vec::with_capacity(ops.len());
        for op in ops {
            match self.apply(op, origin.clone()) {
                Ok(a) => out.push(a),
                Err(e) => {
                    self.rollback_tx()?;
                    return Err(e);
                }
            }
        }
        self.commit_tx()?;
        Ok(out)
    }

    fn with_guid(&mut self, op: Op) -> Op {
        match op {
            Op::SpawnEntity {
                guid: None,
                name,
                components,
            } => {
                // A GUID that a prefab link still maps (a deleted member) is
                // not reused: the new entity would silently join that instance.
                let linked = linked_guids(&self.scene);
                let guid = loop {
                    let g = Guid::from_u32(self.next_guid);
                    self.next_guid = self.next_guid.wrapping_add(1);
                    if !self.scene.entities.contains_key(&g) && !linked.contains(&g) {
                        break g;
                    }
                };
                Op::SpawnEntity {
                    guid: Some(guid),
                    name,
                    components,
                }
            }
            other => other,
        }
    }

    // ---- transactions ----

    /// Starts a transaction: the ops applied until [`commit_tx`](Self::commit_tx)
    /// become one history entry, undone as one. Ops of another origin are
    /// refused meanwhile.
    pub fn begin_tx(&mut self, label: &str, origin: Origin) -> Result<(), EditError> {
        if self.tx.is_some() {
            return Err(EditError::TxOpen);
        }
        let snapshot = (self.admission.is_some() || self.scene.has_prefab_links()).then(|| TxSnapshot {
            scene: self.scene.clone(), frame: self.frame.clone(), index: self.index.clone(),
            next_guid: self.next_guid, revision: self.revision, redo: self.redo.clone(),
        });
        self.tx = Some(Tx {
            label: label.to_string(),
            origin,
            steps: Vec::new(),
            snapshot,
        });
        Ok(())
    }

    /// Ends the transaction and records it. An empty transaction records nothing.
    pub fn commit_tx(&mut self) -> Result<(), EditError> {
        let tx = self.tx.take().ok_or(EditError::NoTx)?;
        if !tx.steps.is_empty() {
            let id = self.next_id;
            self.next_id += 1;
            self.undo.push(Entry {
                #[cfg(feature = "linked-prefabs")]
                prefab_metadata: None,
                id,
                label: tx.label,
                origin: tx.origin,
                steps: tx.steps,
            });
            self.redo.clear();
        }
        Ok(())
    }

    /// Ends the transaction and takes back everything it did.
    pub fn rollback_tx(&mut self) -> Result<(), EditError> {
        let mut tx = self.tx.take().ok_or(EditError::NoTx)?;
        if let Some(snapshot) = tx.snapshot.take() {
            self.scene = snapshot.scene;
            self.frame = snapshot.frame;
            self.index = snapshot.index;
            self.next_guid = snapshot.next_guid;
            self.revision = snapshot.revision;
            self.redo = snapshot.redo;
            return Ok(());
        }
        if let Err(error) = self.revert(&tx.steps) {
            self.tx = Some(tx);
            return Err(error);
        }
        Ok(())
    }

    /// True while a transaction is open.
    pub fn in_tx(&self) -> bool {
        self.tx.is_some()
    }

    // ---- undo / redo ----

    /// Takes back the last history entry (a whole transaction at once).
    pub fn undo(&mut self) -> Result<(), EditError> {
        if self.tx.is_some() {
            return Err(EditError::TxOpen);
        }
        let entry = self.undo.pop().ok_or(EditError::NothingToUndo)?;
        #[cfg(feature = "linked-prefabs")]
        let old_links = self.scene.prefab_links.clone();
        #[cfg(feature = "linked-prefabs")]
        if let Some((before, _)) = &entry.prefab_metadata { self.scene.prefab_links = before.clone(); }
        match self.revert(&entry.steps) {
            Ok(()) => {
                self.redo.push(entry);
                Ok(())
            }
            Err(e) => {
                #[cfg(feature = "linked-prefabs")]
                { self.scene.prefab_links = old_links; }
                self.undo.push(entry);
                Err(e)
            }
        }
    }

    /// Repeats the last undone entry.
    pub fn redo(&mut self) -> Result<(), EditError> {
        if self.tx.is_some() {
            return Err(EditError::TxOpen);
        }
        let entry = self.redo.pop().ok_or(EditError::NothingToRedo)?;
        #[cfg(feature = "linked-prefabs")]
        let old_links = self.scene.prefab_links.clone();
        #[cfg(feature = "linked-prefabs")]
        if let Some((_, after)) = &entry.prefab_metadata { self.scene.prefab_links = after.clone(); }
        let ops: Vec<&Op> = entry.steps.iter().map(|s| &s.forward).collect();
        match self.run_all(ops) {
            Ok(()) => {
                self.undo.push(entry);
                Ok(())
            }
            Err(e) => {
                #[cfg(feature = "linked-prefabs")]
                { self.scene.prefab_links = old_links; }
                self.redo.push(entry);
                Err(e)
            }
        }
    }

    /// True if [`undo`](Self::undo) has something to take back.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    /// True if [`redo`](Self::redo) has something to repeat.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The history, oldest first: entries that are in effect, then the undone
    /// ones (`undone: true`) in the order redo would repeat them reversed.
    /// An open transaction is not listed until it is committed.
    pub fn history(&self) -> Vec<HistoryEntry> {
        let info = |e: &Entry, undone: bool| HistoryEntry {
            id: e.id,
            label: e.label.clone(),
            origin: e.origin.clone(),
            op_count: e.steps.len(),
            undone,
        };
        self.undo
            .iter()
            .map(|e| info(e, false))
            .chain(self.redo.iter().rev().map(|e| info(e, true)))
            .collect()
    }

    /// Undoes `steps` (in reverse) as a unit: on failure the scene is restored.
    fn revert(&mut self, steps: &[Step]) -> Result<(), EditError> {
        let ops: Vec<&Op> = steps.iter().rev().map(|s| &s.inverse).collect();
        self.run_all(ops)
    }

    /// Applies ops in order with one preview sync at the end; all or nothing.
    fn run_all(&mut self, ops: Vec<&Op>) -> Result<(), EditError> {
        let backup = self.scene.clone();
        #[cfg(feature = "linked-prefabs")]
        let preview = (self.frame.clone(), self.index.clone(), self.revision);
        let mut effects = Vec::with_capacity(ops.len());
        for op in ops {
            match scene_ops::apply(&mut self.scene, &self.types, op) {
                Ok(d) => effects.push(d.effect),
                Err(e) => {
                    self.scene = backup;
                    return Err(e);
                }
            }
        }
        if let Err(e) = self.sync(&effects) {
            self.scene = backup;
            #[cfg(feature = "linked-prefabs")]
            { self.frame = preview.0; self.index = preview.1; self.revision = preview.2; }
            #[cfg(not(feature = "linked-prefabs"))]
            if self.admission.is_none() {
                let _ = self.rebake();
            }
            return Err(e);
        }
        Ok(())
    }

    // ---- preview frame ----

    /// Brings the preview frame in line with the scene after ops with these
    /// effects: patches single fields and names in place, rebakes otherwise.
    fn sync(&mut self, effects: &[Effect]) -> Result<(), EditError> {
        // Even a field-only edit may change an asset pin or violate its
        // numerical profile. Never patch around host admission.
        if self.admission.is_some() {
            return self.rebake();
        }
        #[cfg(feature = "linked-prefabs")]
        if self.scene.prefab_links.values().any(|l| l.profile == orr_reflect::LinkProfile::CollectActorsV1) { return self.rebake(); }
        self.revision += 1;
        if effects.iter().any(|e| matches!(e, Effect::Structural)) {
            return self.rebake();
        }
        for e in effects {
            match e {
                Effect::None => {}
                Effect::Rename { guid } => {
                    let name = self.scene.entities.get(guid).and_then(|e| e.name.clone());
                    self.index.set_name(guid, name);
                }
                Effect::Field { guid, component } => {
                    if !self.patch_field(guid, component)? {
                        return self.rebake();
                    }
                }
                Effect::Structural => unreachable!("handled above"),
            }
        }
        Ok(())
    }

    /// Writes the scene's value of one component into the preview frame.
    /// `false` if the frame does not have it (caller rebakes).
    fn patch_field(&mut self, guid: &Guid, component: &str) -> Result<bool, EditError> {
        let Some(entity) = self.index.entity(guid) else {
            return Ok(false);
        };
        let Some((_, value)) = self
            .scene
            .entities
            .get(guid)
            .and_then(|e| e.components.iter().find(|(n, _)| n == component))
        else {
            return Ok(false);
        };
        let index = &self.index;
        let resolved = crate::refs::map_refs(value, &mut |r| match r {
            Value::EntityGuid(None) => Ok(Value::Entity(orr_ecs::Entity::NONE)),
            Value::EntityGuid(Some(g)) => {
                let target = Guid::parse(g).ok().and_then(|g| index.entity(&g));
                target
                    .map(Value::Entity)
                    .ok_or_else(|| EditError::Invalid(format!("reference to unknown entity '{g}'")))
            }
            other => Ok(other.clone()),
        })?;
        self.types
            .add_component_value(&mut self.frame, entity, component, &resolved)?;
        Ok(true)
    }

    /// Bakes the scene into a fresh preview frame. Edits do this themselves
    /// (or patch in place); call it only to force a full rebuild.
    pub fn rebake(&mut self) -> Result<(), EditError> {
        let (frame, index) = bake(
            &self.scene,
            &self.types,
            &self.frame_registry,
            self.seed,
            self.admission.as_deref(),
        )?;
        self.frame = frame;
        self.index = index;
        self.revision += 1;
        Ok(())
    }
}

/// A per-document nonce, including across host restarts. The two hashes are
/// domain-separated under a fresh standard-library random hash seed. This
/// identifies concurrency state only; it is not an authentication secret.
fn new_instance_id() -> u128 {
    let seed = RandomState::new();
    (u128::from(seed.hash_one(0_u8)) << 64) | u128::from(seed.hash_one(1_u8))
}

/// Adds the steps of one edit, merging them into the last ones when both set the same fields.
fn push_coalescing(steps: &mut Vec<Step>, edit: Vec<Step>) {
    let start = steps.len().saturating_sub(edit.len());
    let last = &mut steps[start..];
    if last.len() == edit.len() && last.iter().zip(&edit).all(|(old, new)| sets_same_field(&old.forward, &new.forward)) {
        for (old, new) in last.iter_mut().zip(edit) {
            old.forward = new.forward;
        }
    } else {
        steps.extend(edit);
    }
}

fn sets_same_field(a: &Op, b: &Op) -> bool {
    match (a, b) {
        (Op::SetField { guid, component, path, .. }, Op::SetField { guid: g, component: c, path: p, .. }) => {
            (guid, component, path) == (g, c, p)
        }
        _ => false,
    }
}

fn bake(
    scene: &Scene,
    types: &TypeRegistry,
    registry: &Arc<ComponentRegistry>,
    seed: u64,
    admission: Option<&dyn BakeAdmission>,
) -> Result<(Frame, SceneIndex), EditError> {
    if scene.has_prefab_links() && !cfg!(feature = "linked-prefabs") {
        return Err(EditError::Invalid("this editor core was built without linked-prefabs support".into()));
    }
    let mut frame = Frame::new(registry.clone());
    if registry.singleton_id::<FrameRng>().is_some() {
        frame.set_singleton(FrameRng::new(seed));
    }
    let index = scene.bake(types, &mut frame)?;
    if let Some(admission) = admission {
        admission.admit(scene, &mut frame, &index)?;
    }
    Ok((frame, index))
}

/// Rewrites every value into its canonical form (all fields present, the
/// form a bake reads back), so later edits and undos compare exactly.
fn canonicalize(mut scene: Scene, types: &TypeRegistry) -> Result<Scene, EditError> {
    let entities = scene.entities.clone();
    let refs = Refs::new(&entities, None);
    for ent in scene.entities.values_mut() {
        for (name, value) in &mut ent.components {
            let t = scene_ops::type_of(types, name, TypeKind::Component)?;
            *value = scene_ops::normalize(t, value, &refs)?;
        }
    }
    for (name, value) in &mut scene.singletons {
        let t = scene_ops::type_of(types, name, TypeKind::Singleton)?;
        *value = scene_ops::normalize(t, value, &refs)?;
    }
    Ok(scene)
}

/// The first GUID counter value at or above `start` that no entity uses.
/// Every GUID a prefab link maps, including deleted members. New entities do
/// not take these ids.
pub(crate) fn linked_guids(scene: &Scene) -> std::collections::BTreeSet<Guid> {
    #[cfg(feature = "linked-prefabs")]
    {
        scene.prefab_links.values().flat_map(|l| l.guids.values().cloned()).collect()
    }
    #[cfg(not(feature = "linked-prefabs"))]
    {
        let _ = scene;
        std::collections::BTreeSet::new()
    }
}

fn next_free_guid(scene: &Scene, start: u32) -> u32 {
    let mut n = start;
    while scene.entities.contains_key(&Guid::from_u32(n)) {
        n = n.wrapping_add(1);
    }
    n
}
