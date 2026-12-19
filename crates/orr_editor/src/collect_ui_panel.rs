//! Editor-owned UI history. Saving atomically replaces only the admitted UI
//! document; it is not a transaction with the scene or project manifest.
use orr_sample::{
    authored_ui::{Action, Binding, Document, Kind, Node, Profile, Screen, MAX_BYTES, MAX_NODES},
    collect_ui::CollectUi,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAX_UNDO: usize = 32;

#[cfg(feature = "room-ui")]
struct RoomPin {
    scene: PathBuf,
    manifest: PathBuf,
    bytes: Vec<u8>,
    activation: Option<(std::sync::Arc<std::sync::atomic::AtomicU64>, u64)>,
    retired: bool,
}
pub struct Panel {
    #[cfg(feature = "room-ui")]
    room: Option<RoomPin>,
    profile: Profile,
    path: PathBuf,
    root: Result<RootPin, String>,
    document: Document,
    saved: Document,
    font: Vec<u8>,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    selected: Option<usize>,
    error: Option<String>,
}

/// One Undo/Redo step. Selection is kept by stable node id, not by index,
/// because a layer reorder moves the selected node to another index.
struct HistoryEntry {
    document: Document,
    selected: Option<String>,
}

#[derive(Clone, Copy)]
enum LayerEdge {
    Front,
    Back,
}

struct RootPin {
    path: PathBuf,
    /// Keep the admitted directory alive and compare its filesystem identity.
    directory: orr_fsid::PinnedDirectory,
}

impl RootPin {
    fn new(parent: &Path) -> Result<Self, String> {
        let path = checked_directory(parent)?;
        let directory = orr_fsid::PinnedDirectory::open(&path)
            .map_err(|_| "UI document root must be a regular non-reparse directory".to_string())?;
        Ok(Self { path, directory })
    }
    fn recheck(&self, parent: &Path) -> Result<(), String> {
        let current = checked_directory(parent)?;
        self.directory.verify_unchanged_at(&current).map_err(|_| {
            "UI document directory changed; reopen the project before saving".to_string()
        })
    }
}

fn checked_directory(path: &Path) -> Result<PathBuf, String> {
    crate::sprite_bindings::resolve_project(path, ".")
        .and_then(|path| std::fs::canonicalize(path).map_err(|e| e.to_string()))
}

fn checked_file(path: &Path) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > MAX_BYTES as u64
    {
        return Err("UI document must remain a regular, non-symlink file within 64 KiB".into());
    }
    Ok(())
}

impl Panel {
    #[cfg(feature = "collect-ui")]
    pub fn new(prepared: orr_sample::collect_project::PreparedCollectUi) -> Self {
        Self::new_for(
            prepared.path,
            prepared.document,
            prepared.font,
            Profile::Collect,
        )
    }
    #[cfg(feature = "room-ui")]
    pub fn new_room(prepared: orr_sample::room_project::PreparedRoomUi) -> Self {
        let mut panel = Self::new_for(
            prepared.path,
            prepared.document,
            prepared.font,
            Profile::Room,
        );
        panel.room = Some(RoomPin {
            scene: prepared.scene_path,
            manifest: prepared.manifest_path,
            bytes: prepared.manifest_bytes,
            activation: None,
            retired: false,
        });
        panel
    }
    #[cfg(feature = "room-ui")]
    pub fn bind_room(&mut self, editor: &crate::Editor) -> Result<(), String> {
        let room = self.room.as_mut().ok_or("Room UI source pin missing")?;
        if room.retired || room.activation.is_some() {
            return Err("Room UI cannot be rebound; reopen the project".into());
        }
        if !editor.game().is_room()
            || !editor.spec().is_local()
            || editor.path().as_ref() != Some(&room.scene)
        {
            return Err("Room UI requires its admitted local scene".into());
        }
        let token = editor.room_ui_source_token();
        let epoch = token.load(std::sync::atomic::Ordering::SeqCst);
        if epoch == u64::MAX {
            return Err("Room source generation exhausted; reopen editor".into());
        }
        room.activation = Some((token, epoch));
        self.check_room_active()
    }
    #[cfg(feature = "room-ui")]
    pub fn room_active(&mut self) -> bool {
        self.check_room_active().is_ok()
    }

    fn check_room_active(&mut self) -> Result<(), String> {
        #[cfg(feature = "room-ui")]
        if self.profile == Profile::Room {
            let room = self
                .room
                .as_mut()
                .ok_or("Room UI is not bound to an editor source")?;
            let active = room.activation.as_ref().is_some_and(|(token, epoch)| {
                *epoch != u64::MAX && token.load(std::sync::atomic::Ordering::SeqCst) == *epoch
            });
            if room.retired || !active {
                room.retired = true;
                return Err("Room UI source retired; reopen the project".into());
            }
        }
        Ok(())
    }
    fn check_room_manifest(&mut self) -> Result<(), String> {
        self.check_room_active()?;
        #[cfg(feature = "room-ui")]
        if let Some(room) = &self.room {
            let metadata = std::fs::symlink_metadata(&room.manifest).map_err(|e| e.to_string())?;
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.len() != room.bytes.len() as u64
            {
                return Err("Room UI manifest changed; reopen the project".into());
            }
            let mut bytes = Vec::new();
            File::open(&room.manifest)
                .map_err(|e| e.to_string())?
                .take(room.bytes.len() as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes != room.bytes {
                return Err("Room UI manifest changed; reopen the project".into());
            }
        }
        Ok(())
    }
    fn new_for(path: PathBuf, document: Document, font: Vec<u8>, profile: Profile) -> Self {
        let parent = path.parent().unwrap_or(Path::new("."));
        let root = RootPin::new(parent);
        let error = root.as_ref().err().cloned();
        Self {
            #[cfg(feature = "room-ui")]
            room: None,
            path,
            profile,
            root,
            saved: document.clone(),
            document,
            font,
            undo: Vec::new(),
            redo: Vec::new(),
            selected: None,
            error,
        }
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    /// Accepted UI edits are independent of the scene's save state.
    pub fn dirty(&self) -> bool {
        self.document != self.saved
    }

    pub fn apply_document(&mut self, candidate: Document) -> Result<(), String> {
        self.check_room_active()?;
        // Validate the entire candidate before changing the live document/history.
        CollectUi::validate_font_for(&self.font, &candidate, self.profile)?;
        candidate.to_bytes_for(self.profile)?;
        if candidate != self.document {
            if self.undo.len() == MAX_UNDO {
                self.undo.remove(0);
            }
            let previous = self.history_entry();
            self.document = candidate;
            self.undo.push(previous);
            // A new edit starts a new branch; a no-op or rejected edit keeps Redo.
            self.redo.clear();
            self.selected = self
                .selected
                .filter(|index| *index < self.document.nodes.len());
        }
        Ok(())
    }

    fn duplicate_selected(&mut self) -> Result<(), String> {
        let index = self.selected.ok_or("Select a UI node to duplicate")?;
        let (candidate, root) = duplicate_subtree(&self.document, index)?;
        // apply_document validates the complete document and its font before
        // changing history. Selection changes only after that atomic commit.
        self.apply_document(candidate)?;
        self.selected = Some(root);
        Ok(())
    }

    fn history_entry(&self) -> HistoryEntry {
        HistoryEntry {
            document: self.document.clone(),
            selected: self
                .selected
                .and_then(|index| self.document.nodes.get(index))
                .map(|node| node.id.clone()),
        }
    }

    fn restore_history(&mut self, entry: HistoryEntry) {
        self.document = entry.document;
        self.selected = entry
            .selected
            .and_then(|id| self.document.nodes.iter().position(|node| node.id == id));
    }

    pub fn undo(&mut self) -> bool {
        if self.check_room_active().is_err() {
            return false;
        }
        if let Some(previous) = self.undo.pop() {
            self.redo.push(self.history_entry());
            self.restore_history(previous);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.check_room_active().is_err() {
            return false;
        }
        if let Some(next) = self.redo.pop() {
            self.undo.push(self.history_entry());
            self.restore_history(next);
            true
        } else {
            false
        }
    }

    fn reorder_selected(&mut self, edge: LayerEdge) -> Result<(), String> {
        let index = self.selected.ok_or("Select a UI node to reorder")?;
        let (candidate, selected) = reorder_subtree(&self.document, index, edge)?;
        self.apply_document(candidate)?;
        self.selected = Some(selected);
        Ok(())
    }

    pub fn save(&mut self) -> Result<(), String> {
        self.check_room_manifest()?;
        CollectUi::validate_font_for(&self.font, &self.document, self.profile)?;
        let bytes = self.document.to_bytes_for(self.profile)?;
        let parent = self.path.parent().unwrap_or(Path::new("."));
        let pin = self.root.as_ref().map_err(Clone::clone)?;
        pin.recheck(parent)?;
        checked_file(&self.path)?;
        // Do not overwrite a separately edited document without reopening it.
        let mut current = Vec::new();
        File::open(&self.path)
            .map_err(|e| e.to_string())?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut current)
            .map_err(|e| e.to_string())?;
        if Document::parse_for(&current, self.profile)? != self.saved {
            return Err("UI document changed on disk; reopen the project before saving".into());
        }
        let mut temp = tempfile::NamedTempFile::new_in(&pin.path).map_err(|e| e.to_string())?;
        temp.write_all(&bytes)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        // Recheck after writing, before the single-file atomic replacement. These
        // checks detect changed paths; they do not claim hostile-race isolation.
        pin.recheck(parent)?;
        checked_file(&self.path)?;
        self.check_room_manifest()?;
        temp.persist(&self.path).map_err(|e| e.to_string())?;
        self.saved = self.document.clone();
        Ok(())
    }

    pub fn show(&mut self, ui: &mut egui::Ui, editable: bool) {
        if let Err(error) = self.check_room_active() {
            self.error = Some(error.clone());
            ui.label(error);
            return;
        }
        let title = if self.profile == Profile::Room { "Room UI document" } else { "Collect UI document" };
        let bindings: [Option<Binding>; 4] = if self.profile == Profile::Room {
            [None, Some(Binding::KeyAcquired), Some(Binding::RoomPhase), Some(Binding::ExitState)]
        } else {
            [None, Some(Binding::Score), Some(Binding::Phase), Some(Binding::Best)]
        };
        crate::theme::collapsing(ui, title, |ui| {
            ui.label(format!(
                "{} nodes{}",
                self.document.nodes.len(),
                if self.document != self.saved {
                    " (unsaved)"
                } else {
                    ""
                }
            ));
            if !editable {
                ui.label("UI authoring is read-only during Play");
            }
            ui.add_enabled_ui(editable, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.undo.is_empty(), egui::Button::new("Undo UI edit"))
                        .clicked()
                    {
                        self.undo();
                        self.error = None;
                    }
                    if ui
                        .add_enabled(!self.redo.is_empty(), egui::Button::new("Redo UI edit"))
                        .clicked()
                    {
                        self.redo();
                        self.error = None;
                    }
                    if ui.button("Save UI document").clicked() {
                        self.error = self.save().err();
                    }
                });
            });
            egui::ComboBox::new("collect_ui_selected", "UI node")
                .selected_text(
                    self.selected
                        .and_then(|i| self.document.nodes.get(i))
                        .map(|n| n.id.as_str())
                        .unwrap_or("Select node"),
                )
                .show_ui(ui, |ui| {
                    for (index, node) in self.document.nodes.iter().enumerate() {
                        ui.selectable_value(&mut self.selected, Some(index), &node.id);
                    }
                });
            ui.add_enabled_ui(editable, |ui| {
                if ui
                    .add_enabled(
                        self.selected.is_some_and(|i| i < self.document.nodes.len()),
                        egui::Button::new("Duplicate node and descendants"),
                    )
                    .clicked()
                {
                    self.error = self.duplicate_selected().err();
                }
                ui.horizontal(|ui| {
                    for (label, edge) in [
                        ("Bring subtree to front", LayerEdge::Front),
                        ("Send subtree to back", LayerEdge::Back),
                    ] {
                        if ui
                            .add_enabled(
                                self.selected.is_some_and(|i| i < self.document.nodes.len()),
                                egui::Button::new(label),
                            )
                            .on_hover_text(
                                "Changes this screen's draw order; children stay above their parents.",
                            )
                            .clicked()
                        {
                            self.error = self.reorder_selected(edge).err();
                        }
                    }
                });
                let mut candidate = self.document.clone();
                let mut changed = false;
                // Selection changes only after the candidate is admitted, so the
                // Undo entry records the selection before this edit.
                let mut candidate_selected = self.selected;
                if let Some(index) = self.selected.filter(|i| *i < candidate.nodes.len()) {
                    let node = &mut candidate.nodes[index];
                    ui.label(format!("Stable id: {}", node.id));
                    ui.label(format!(
                        "Parent: {}",
                        node.parent.as_deref().unwrap_or("viewport")
                    ));
                    changed |= choice(
                        ui,
                        "Screen",
                        &mut node.screen,
                        &[
                            Screen::Title,
                            Screen::Playing,
                            Screen::Menu,
                            Screen::Terminal,
                        ],
                    );
                    for (label, values) in [
                        ("Anchor (0..1000)", &mut node.anchor),
                        ("Size (1..4096)", &mut node.size),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(label);
                            for value in values {
                                changed |= ui.add(egui::DragValue::new(value)).changed();
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label("Offset (-4096..4096)");
                        for value in &mut node.offset {
                            changed |= ui.add(egui::DragValue::new(value)).changed();
                        }
                    });
                    match &mut node.kind {
                        Kind::Label { text, binding } => {
                            ui.label("Literal text (128 characters max)");
                            changed |= ui.text_edit_singleline(text).changed();
                            changed |= choice(
                                ui,
                                "Binding",
                                binding,
                                &bindings,
                            );
                        }
                        Kind::Button { text, action } => {
                            ui.label("Button text (128 characters max)");
                            changed |= ui.text_edit_singleline(text).changed();
                            changed |= choice(
                                ui,
                                "Action",
                                action,
                                &[
                                    Action::Play,
                                    Action::Menu,
                                    Action::Continue,
                                    Action::Restart,
                                    Action::Quit,
                                ],
                            );
                        }
                        Kind::Container => {
                            ui.label("Container: children inherit this coordinate space");
                        }
                    }
                    if ui.button("Remove node and descendants").clicked() {
                        remove_subtree(&mut candidate, index);
                        candidate_selected = None;
                        changed = true;
                    }
                }
                ui.horizontal(|ui| {
                    for (name, kind) in [
                        (
                            "Add label",
                            Kind::Label {
                                text: "Label".into(),
                                binding: None,
                            },
                        ),
                        (
                            "Add button",
                            Kind::Button {
                                text: "Play".into(),
                                action: Action::Play,
                            },
                        ),
                        ("Add container", Kind::Container),
                    ] {
                        if ui
                            .add_enabled(candidate.nodes.len() < MAX_NODES, egui::Button::new(name))
                            .clicked()
                        {
                            add_node(&mut candidate, self.selected, kind);
                            candidate_selected = Some(candidate.nodes.len() - 1);
                            changed = true;
                        }
                    }
                });
                if changed {
                    match self.apply_document(candidate) {
                        Ok(()) => {
                            self.selected = candidate_selected;
                            self.error = None;
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
            });
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::RED, error);
            }
            ui.label("Saves this UI file only. Scene and project metadata are unchanged.");
        });
    }
}

fn choice<T: Copy + PartialEq + std::fmt::Debug>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    options: &[T],
) -> bool {
    let before = *value;
    egui::ComboBox::from_id_salt(("collect_ui", label))
        .selected_text(format!("{label}: {value:?}"))
        .show_ui(ui, |ui| {
            for option in options {
                ui.selectable_value(value, *option, format!("{option:?}"));
            }
        });
    *value != before
}

fn add_node(document: &mut Document, selected: Option<usize>, kind: Kind) {
    let selected = selected.and_then(|index| document.nodes.get(index));
    let parent = selected
        .filter(|node| matches!(node.kind, Kind::Container))
        .map(|node| node.id.clone());
    let screen = selected.map(|node| node.screen).unwrap_or(Screen::Title);
    let id = (1..=MAX_NODES + 1)
        .map(|index| format!("ui_{index}"))
        .find(|id| document.nodes.iter().all(|node| node.id != *id))
        .expect("bounded nodes leave a free id");
    document.nodes.push(Node {
        id,
        parent,
        kind,
        screen,
        anchor: [0, 0],
        offset: [16, 16],
        size: [200, 36],
    });
}

/// Copy in draw order, including descendants separated by unrelated nodes.
/// The candidate owns all strings; only internal parent references are remapped.
fn duplicate_subtree(document: &Document, index: usize) -> Result<(Document, usize), String> {
    document.to_bytes()?;
    let root = document.nodes.get(index).ok_or("Select a UI node to duplicate")?;
    let mut included = BTreeSet::from([root.id.as_str()]);
    let mut copies = Vec::new();
    for node in &document.nodes {
        if included.contains(node.id.as_str())
            || node.parent.as_deref().is_some_and(|id| included.contains(id))
        {
            included.insert(node.id.as_str());
            copies.push(node.clone());
        }
    }
    if document.nodes.len() + copies.len() > MAX_NODES {
        return Err("Duplicating this subtree would exceed 32 UI nodes".into());
    }
    let mut used: BTreeSet<String> = document.nodes.iter().map(|node| node.id.clone()).collect();
    let mut remap = BTreeMap::new();
    for node in &copies {
        // At most 32 occupied IDs, so this bounded namespace always has a free
        // valid ID. Never append to a possibly already maximum-length source ID.
        let id = (1..=MAX_NODES + 1)
            .map(|number| format!("ui_copy_{number}"))
            .find(|id| !used.contains(id))
            .ok_or("No free UI copy ID")?;
        used.insert(id.clone());
        remap.insert(node.id.clone(), id);
    }
    for node in &mut copies {
        node.id = remap[&node.id].clone();
        if let Some(parent) = node.parent.as_ref().and_then(|id| remap.get(id)) {
            node.parent = Some(parent.clone());
        }
    }
    let new_root = document.nodes.len();
    let mut candidate = document.clone();
    candidate.nodes.extend(copies);
    candidate.to_bytes()?;
    Ok((candidate, new_root))
}

/// Moves the node and every descendant, including interleaved descendants, as one
/// group that keeps its internal order. Orrery draws UI nodes in flat document
/// order (later is on top) and requires parents before children, so Back stops
/// right after the parent and Front goes after the last node of the same screen.
/// Other nodes keep their relative order, including nodes of other screens.
fn reorder_subtree(
    document: &Document,
    index: usize,
    edge: LayerEdge,
) -> Result<(Document, usize), String> {
    document.to_bytes()?;
    let root = document
        .nodes
        .get(index)
        .ok_or("Select a UI node to reorder")?;
    let mut included = BTreeSet::from([root.id.as_str()]);
    let mut moved = Vec::new();
    let mut retained = Vec::new();
    for node in &document.nodes {
        if included.contains(node.id.as_str())
            || node
                .parent
                .as_deref()
                .is_some_and(|id| included.contains(id))
        {
            included.insert(node.id.as_str());
            moved.push(node.clone());
        } else {
            retained.push(node.clone());
        }
    }
    let insertion = match edge {
        LayerEdge::Front => retained
            .iter()
            .rposition(|node| node.screen == root.screen)
            .map_or(0, |position| position + 1),
        LayerEdge::Back => match &root.parent {
            Some(parent) => {
                retained
                    .iter()
                    .position(|node| node.id == *parent)
                    .ok_or("UI parent disappeared during reorder")?
                    + 1
            }
            None => retained
                .iter()
                .position(|node| node.screen == root.screen)
                .unwrap_or(0),
        },
    };
    retained.splice(insertion..insertion, moved);
    let candidate = Document {
        schema: document.schema,
        nodes: retained,
    };
    candidate.to_bytes()?;
    // Only the order within this screen matters for drawing. Do not add history
    // for a move that only shifts the group across other screens' nodes.
    if candidate
        .nodes
        .iter()
        .filter(|node| node.screen == root.screen)
        .eq(document
            .nodes
            .iter()
            .filter(|node| node.screen == root.screen))
    {
        return Ok((document.clone(), index));
    }
    Ok((candidate, insertion))
}

fn remove_subtree(document: &mut Document, index: usize) {
    let mut removed = BTreeSet::from([document.nodes[index].id.clone()]);
    // Validated order guarantees every parent is encountered before children.
    document.nodes.retain(|node| {
        if removed.contains(&node.id) || node.parent.as_ref().is_some_and(|id| removed.contains(id))
        {
            removed.insert(node.id.clone());
            false
        } else {
            true
        }
    });
}

#[cfg(all(test, feature = "collect-ui"))]
mod tests {
    use super::*;
    use orr_sample::collect_project::PreparedCollectUi;
    fn fixture() -> (tempfile::TempDir, PreparedCollectUi) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("collect.ui.json");
        let document = Document::default_collect();
        std::fs::write(&path, document.to_bytes().unwrap()).unwrap();
        let font = include_bytes!("../../../assets/game_ui_font/OrreryKoreanUI.otf").to_vec();
        (
            dir,
            PreparedCollectUi {
                path,
                document,
                font,
            },
        )
    }
    /// Acceptance through rendered widgets, not calls to apply_document/save.
    #[test]
    fn headless_widgets_edit_undo_save_reopen_and_share_runtime_document() {
        use egui::accesskit::Role;
        use egui_kittest::{kittest::Queryable, Harness};
        let (_dir, prepared) = fixture();
        let path = prepared.path.clone();
        let font = prepared.font.clone();
        let original = prepared.document.clone();
        let panel = Panel::new(prepared);
        assert!(panel.root.is_ok(), "{:?}", panel.error);
        assert!(panel.error.is_none(), "{:?}", panel.error);
        let mut installed = false;
        let installed_font = font.clone();
        let mut h = Harness::builder()
            .with_size([1000.0, 1000.0])
            .build_ui_state(
                move |ui, panel: &mut Panel| {
                    if !installed {
                        let mut definitions = egui::FontDefinitions::default();
                        definitions.font_data.insert(
                            "collect-editor-test".into(),
                            egui::FontData::from_owned(installed_font.clone()).into(),
                        );
                        definitions
                            .families
                            .entry(egui::FontFamily::Proportional)
                            .or_default()
                            .insert(0, "collect-editor-test".into());
                        ui.ctx().set_fonts(definitions);
                        installed = true;
                    }
                    panel.show(ui, true);
                },
                panel,
            );
        h.run_steps(3);
        h.get_by_label("Collect UI document").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::ComboBox, "UI node").click();
        h.run_steps(3);
        h.get_by_label("title").click();
        h.run_steps(3);

        // Select-all and type through the accessible TextInput. DragValue
        // controls have their own spin-button role, so this is the text field.
        h.get_by_role(Role::TextInput).focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(2);
        h.get_by_role(Role::TextInput)
            .type_text("Edited through UI");
        h.run_steps(3);
        let edited = h.state().document().clone();
        assert!(
            matches!(&edited.nodes[0].kind, Kind::Label { text, .. } if text == "Edited through UI")
        );
        assert_ne!(edited, original);
        assert!(h.state().error.is_none(), "{:?}", h.state().error);

        h.get_by_label("Undo UI edit").click();
        h.run_steps(3);
        assert_eq!(h.state().document(), &original);

        h.get_by_role(Role::TextInput).focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(2);
        h.get_by_role(Role::TextInput)
            .type_text("Edited through UI");
        h.run_steps(3);
        assert_eq!(h.state().document(), &edited);
        h.get_by_label("Save UI document").click();
        h.run_steps(3);
        assert!(h.state().error.is_none(), "{:?}", h.state().error);
        let reopened = Document::parse(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(reopened, edited);
        let runtime = CollectUi::new(reopened.clone(), font.clone()).unwrap();
        assert_eq!(runtime.document(), &edited);
        let reopened_panel = Panel::new(PreparedCollectUi {
            path,
            document: reopened,
            font,
        });
        assert_eq!(reopened_panel.document(), runtime.document());

        // Actual Add/Remove widgets maintain the same bounded history.
        h.get_by_label("Add label").click();
        h.run_steps(3);
        assert_eq!(h.state().document().nodes.len(), edited.nodes.len() + 1);
        h.get_by_label("Remove node and descendants").click();
        h.run_steps(3);
        assert_eq!(h.state().document(), &edited);
        h.get_by_label("Undo UI edit").click();
        h.run_steps(3);
        assert_eq!(h.state().document().nodes.len(), edited.nodes.len() + 1);
    }

    #[test]
    fn property_edit_undo_save_and_reopen() {
        let (_dir, prepared) = fixture();
        let path = prepared.path.clone();
        let mut panel = Panel::new(prepared.clone());
        assert!(panel.root.is_ok(), "{:?}", panel.error);
        assert!(panel.error.is_none(), "{:?}", panel.error);
        let mut edited = panel.document().clone();
        if let Kind::Label { text, .. } = &mut edited.nodes[0].kind {
            *text = "New title".into();
        }
        panel.apply_document(edited.clone()).unwrap();
        assert!(panel.undo());
        assert_eq!(panel.document(), &prepared.document);
        panel.apply_document(edited.clone()).unwrap();
        panel.save().unwrap();
        let reopened = Document::parse(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(reopened, edited);
        assert!(panel.undo());
        panel.save().unwrap();
    }
    #[test]
    fn invalid_or_missing_font_glyph_edit_is_atomic_and_history_bounded() {
        let (_dir, prepared) = fixture();
        let mut panel = Panel::new(prepared);
        let before = panel.document().clone();
        let mut invalid = before.clone();
        invalid.nodes[0].size = [0, 1];
        assert!(panel.apply_document(invalid).is_err());
        let mut unsupported = before.clone();
        unsupported.nodes[0].kind = Kind::Label {
            text: "🦄".into(),
            binding: None,
        };
        assert!(panel.apply_document(unsupported).is_err());
        assert_eq!(panel.document(), &before);
        assert!(!panel.undo());
        for index in 0..40 {
            let mut candidate = panel.document().clone();
            candidate.nodes[0].offset[0] = index;
            panel.apply_document(candidate).unwrap();
        }
        assert_eq!(panel.undo.len(), MAX_UNDO);
    }
    #[test]
    fn subtree_removal_and_bounded_add_are_validated() {
        let (_dir, prepared) = fixture();
        let mut panel = Panel::new(prepared);
        let mut document = Document {
            schema: 1,
            nodes: Vec::new(),
        };
        add_node(&mut document, None, Kind::Container);
        add_node(&mut document, Some(0), Kind::Container);
        add_node(
            &mut document,
            Some(1),
            Kind::Label {
                text: "child".into(),
                binding: None,
            },
        );
        panel.apply_document(document.clone()).unwrap();
        remove_subtree(&mut document, 0);
        assert!(document.nodes.is_empty());
        panel.apply_document(document).unwrap();
        assert!(panel.undo());
        assert_eq!(panel.document().nodes.len(), 3);
    }
    #[test]
    fn save_rejects_external_edit_and_nonregular_target() {
        let (_dir, prepared) = fixture();
        let path = prepared.path.clone();
        let mut panel = Panel::new(prepared);
        std::fs::write(&path, br#"{"schema":1,"nodes":[]}"#).unwrap();
        assert!(panel.save().is_err());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(panel.save().is_err());
    }
    #[cfg(unix)]
    #[test]
    fn save_rejects_symlink_and_replaced_directory() {
        let (dir, prepared) = fixture();
        let path = prepared.path.clone();
        let mut panel = Panel::new(prepared.clone());
        let other = dir.path().join("other.json");
        std::fs::rename(&path, &other).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert!(panel.save().is_err());
        std::fs::remove_file(&path).unwrap();
        std::fs::rename(&other, &path).unwrap();
        let moved = dir.path().with_extension("moved");
        std::fs::rename(dir.path(), &moved).unwrap();
        std::fs::create_dir(dir.path()).unwrap();
        std::fs::write(&path, prepared.document.to_bytes().unwrap()).unwrap();
        assert!(panel.save().is_err());
        std::fs::remove_dir_all(moved).unwrap();
    }
}

#[cfg(test)]
mod root_pin_tests {
    use super::*;

    #[test]
    fn pin_admits_a_project_folder_and_detects_a_replaced_one() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let pin = RootPin::new(&root).unwrap();
        pin.recheck(&root).unwrap();
        std::fs::rename(&root, temp.path().join("moved")).unwrap();
        std::fs::create_dir(&root).unwrap();
        assert!(pin.recheck(&root).is_err());
    }
}

#[cfg(all(test, feature = "collect-ui"))]
#[path = "collect_ui_layer_order_tests.rs"]
mod layer_order_tests;

#[cfg(all(test, feature = "room-ui", feature = "project-create"))]
mod room_panel_tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, orr_sample::room_project::PreparedRoomUi) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("room");
        orr_sample::project_create::create(&orr_sample::project_create::CreateOptions {
            output: root.clone(),
            template: orr_sample::project_create::ROOM_UI_TEMPLATE.into(),
            seed: "editor-ui".into(),
        })
        .unwrap();
        let mut project =
            orr_sample::room_project::PreparedProject::open_with_ui(&root, Default::default(), orr_sample::room_project::ProgressSupport::Unsupported, true).unwrap();
        (dir, project.take_ui().unwrap())
    }
    #[test]
    fn room_widgets_edit_undo_save_reopen_and_share_runtime_document() {
        use egui::accesskit::Role;
        use egui_kittest::{kittest::Queryable, Harness};
        let (_dir, prepared) = fixture();
        let path = prepared.path.clone();
        let font = prepared.font.clone();
        let original = prepared.document.clone();
        let scene = prepared.scene_path.clone();
        let editor = crate::Editor::start(&crate::HostSpec::PreparedRoom {
            scene: scene.clone(),
            text: std::fs::read_to_string(&scene).unwrap(),
            listen: None,
            debug_hooks: false,
        })
        .unwrap();
        let mut panel = Panel::new_room(prepared);
        panel.bind_room(&editor).unwrap();
        let mut installed = false;
        let installed_font = font.clone();
        let mut h = Harness::builder()
            .with_size([1000.0, 1000.0])
            .build_ui_state(
                move |ui, panel: &mut Panel| {
                    if !installed {
                        let mut definitions = egui::FontDefinitions::default();
                        definitions.font_data.insert(
                            "collect-editor-test".into(),
                            egui::FontData::from_owned(installed_font.clone()).into(),
                        );
                        definitions
                            .families
                            .entry(egui::FontFamily::Proportional)
                            .or_default()
                            .insert(0, "collect-editor-test".into());
                        ui.ctx().set_fonts(definitions);
                        installed = true;
                    }
                    panel.show(ui, true);
                },
                panel,
            );
        h.run_steps(3);
        h.get_by_label("Room UI document").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::ComboBox, "UI node").click();
        h.run_steps(3);
        h.get_by_label("title").click();
        h.run_steps(3);

        // Select-all and type through the accessible TextInput. DragValue
        // controls have their own spin-button role, so this is the text field.
        h.get_by_role(Role::TextInput).focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(2);
        h.get_by_role(Role::TextInput)
            .type_text("Edited through UI");
        h.run_steps(3);
        let edited = h.state().document().clone();
        assert!(
            matches!(&edited.nodes.iter().find(|node| node.id == "title").unwrap().kind, Kind::Label { text, .. } if text == "Edited through UI")
        );
        assert_ne!(edited, original);
        assert!(h.state().error.is_none(), "{:?}", h.state().error);

        h.get_by_label("Undo UI edit").click();
        h.run_steps(3);
        assert_eq!(h.state().document(), &original);

        h.get_by_role(Role::TextInput).focus();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(2);
        h.get_by_role(Role::TextInput)
            .type_text("Edited through UI");
        h.run_steps(3);
        assert_eq!(h.state().document(), &edited);
        h.get_by_label("Save UI document").click();
        h.run_steps(3);
        assert!(h.state().error.is_none(), "{:?}", h.state().error);
        let reopened = Document::parse_for(&std::fs::read(&path).unwrap(), Profile::Room).unwrap();
        assert_eq!(reopened, edited);
        let runtime = CollectUi::new_for(reopened.clone(), font.clone(), Profile::Room).unwrap();
        assert_eq!(runtime.document(), &edited);
        let mut reloaded =
            orr_sample::room_project::PreparedProject::open_with_ui(path.parent().unwrap(), Default::default(), orr_sample::room_project::ProgressSupport::Unsupported, true)
                .unwrap();
        let mut reopened_panel = Panel::new_room(reloaded.take_ui().unwrap());
        reopened_panel.bind_room(&editor).unwrap();
        assert_eq!(reopened_panel.document(), runtime.document());

        // Actual Add/Remove widgets maintain the same bounded history.
        h.get_by_label("Add label").click();
        h.run_steps(3);
        assert_eq!(h.state().document().nodes.len(), edited.nodes.len() + 1);
        h.get_by_label("Remove node and descendants").click();
        h.run_steps(3);
        assert_eq!(h.state().document(), &edited);
        h.get_by_label("Undo UI edit").click();
        h.run_steps(3);
        assert_eq!(h.state().document().nodes.len(), edited.nodes.len() + 1);
    }
}
