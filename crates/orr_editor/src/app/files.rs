//! The Files tab: a read-only list of the project's asset files.

use std::borrow::Cow;
use std::path::PathBuf;

use egui::{Align, Layout, Response, Sense, TextWrapMode, Ui};

use super::close_review::SCENE_ITEM;
use super::{Dialog, DialogKind, EditorApp};
use crate::asset_files::{
    reveal_in_explorer, Asset, Kind, PackageAsset, ScanContext, SceneUse, CAN_REVEAL,
};
use crate::theme::{self, space};

const LBL_FILTER: &str = "Filter";
const LBL_ALL_KINDS: &str = "All kinds";
const LBL_REFRESH: &str = "Refresh files";
const BTN_OPEN: &str = "Open";
const LBL_COPY: &str = "Copy path";
const LBL_REVEAL: &str = "Show in File Explorer";
const FILTER_WIDTH: f32 = 180.0;
const DETAILS_WIDTH: f32 = 300.0;
const LEAST_LIST_WIDTH: f32 = 200.0;
const FILE_INDENT: f32 = 16.0;
const NO_MODEL: &str = "No installed model yet: drop a .glb on the 3D viewport.";

#[path = "files_state.rs"]
mod state;
pub(super) use state::State;

/// A listed file on its way from the list to a viewport.
#[derive(Clone, Debug)]
pub(super) struct FileDrag {
    pub(super) path: PathBuf,
    pub(super) name: String,
    pub(super) kind: Kind,
    #[cfg_attr(not(feature = "models"), allow(dead_code))]
    pub(super) installed: Option<PackageAsset>,
}
use state::{Picture, Row};

impl EditorApp {
    pub(super) fn files_tab(&mut self, ui: &mut Ui) {
        if !self.editor.lists_scene_files() {
            ui.weak(
                "Files are not listed for a remote host: its paths are not files on this computer.",
            );
            return;
        }
        let Some(scene) = self.editor.path() else {
            ui.weak("Save the scene to list the files of its project.");
            return;
        };
        let context = self.scan_context();
        let state = &mut self.ui.files;
        state.follow(scene, context, ui.ctx());
        state.receive(ui.ctx());
        toolbar(ui, state);
        ui.add_space(space::SM);
        if let Some(path) = self.list_and_details(ui) {
            self.open_scene_file(path, ui.ctx());
        }
    }

    fn scan_context(&self) -> ScanContext {
        ScanContext {
            game: Some(self.editor.game()),
            levels: self.editor.hosted_levels(),
            #[cfg(feature = "models")]
            bindings: self.models.bindings.as_ref().map(|bindings| {
                (bindings.base().to_path_buf(), bindings.document().project.clone())
            }),
            #[cfg(feature = "models")]
            project: self.models.project.clone(),
        }
    }

    /// The scene the user asked to open, if any.
    fn list_and_details(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let mut open = None;
        let list_width = (ui.available_width() - DETAILS_WIDTH).max(LEAST_LIST_WIDTH);
        let height = ui.available_height();
        let no_model = self.no_model_line();
        ui.horizontal_top(|ui| {
            let size = egui::vec2(list_width, height);
            ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
                open = list(ui, &mut self.ui.files, no_model);
            });
            ui.separator();
            ui.vertical(|ui| open = open.take().or(self.file_details(ui)));
        });
        open
    }

    /// How to get a usable model, shown by the Model filter when there is none.
    fn no_model_line(&self) -> Option<&'static str> {
        let files = &self.ui.files;
        let wanted = cfg!(feature = "package-manager")
            && self.editor.game().binds_models()
            && !self.editor.game().is_room()
            && files.kind == Some(Kind::Model)
            && files.scan.is_none()
            && !files.has_installed_model();
        wanted.then_some(NO_MODEL)
    }

    /// The scene whose Open button was pressed, if any.
    fn file_details(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let Some(asset) = self.ui.files.selected_asset().cloned() else {
            ui.weak("Select a file to see it.");
            return None;
        };
        let mut open = None;
        egui::ScrollArea::vertical()
            .id_salt("files_details")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.strong(&asset.name);
                ui.label(format!("Kind: {}", asset.kind.label()));
                ui.label(format!("Size: {}", size_text(asset.bytes)));
                if let Some(installed) = &asset.installed {
                    ui.label(format!("Package: {}", installed.package));
                    ui.label(format!("Asset: {}", installed.asset));
                }
                if asset.kind == Kind::Scene {
                    scene_details(ui, &asset);
                    if ui.button(BTN_OPEN).clicked() {
                        open = Some(asset.path.clone());
                    }
                }
                self.file_actions(ui, &asset);
                picture(ui, &self.ui.files.picture);
            });
        open
    }

    fn file_actions(&mut self, ui: &mut Ui, asset: &Asset) {
        ui.horizontal(|ui| {
            if ui.button(LBL_COPY).clicked() {
                ui.ctx().copy_text(asset.path.display().to_string());
            }
            if CAN_REVEAL && ui.button(LBL_REVEAL).clicked() {
                if let Err(error) = reveal_in_explorer(&asset.path) {
                    self.editor
                        .error(format!("cannot start File Explorer: {error}"));
                }
            }
        });
    }

    /// Whether the list still holds `path` and it is still a plain file inside the project.
    pub(super) fn file_is_listed(&self, path: &std::path::Path) -> bool {
        let listing = &self.ui.files.listing;
        let plain = std::fs::symlink_metadata(path).is_ok_and(|data| data.is_file());
        // An installed model may live in a project outside the listed folder.
        let installed = listing
            .assets
            .iter()
            .any(|asset| asset.path == path && asset.installed.is_some());
        let inside = || {
            Some(
                path.canonicalize()
                    .ok()?
                    .starts_with(listing.root.canonicalize().ok()?),
            )
        };
        listing.assets.iter().any(|asset| asset.path == path)
            && plain
            && (installed || inside() == Some(true))
    }

    /// What opening the listed scene at `path` means for this window.
    pub(super) fn scene_use(&self, path: &std::path::Path) -> Option<&SceneUse> {
        let assets = &self.ui.files.listing.assets;
        assets.iter().find(|asset| asset.path == path)?.scene_use.as_ref()
    }

    /// Opens through the File > Open scene dialog, so its checks and its
    /// question about unsaved scene edits apply. A scene of another game asks
    /// about a new window instead.
    pub(super) fn open_scene_file(&mut self, path: PathBuf, ctx: &egui::Context) {
        match self.scene_use(&path) {
            Some(SceneUse::Elsewhere(games)) => {
                let game = games[0];
                return self.ask_other_game(&path, game);
            }
            Some(SceneUse::Unreadable(error)) => {
                let message = format!("{} cannot be read: {error}", path.display());
                return self.editor.error(message);
            }
            Some(SceneUse::NotALevel(folder)) => {
                let message = format!("{} is not opened: {}", path.display(), not_a_level(folder));
                return self.editor.error(message);
            }
            None | Some(SceneUse::Here) => {}
        }
        if let Some(reason) = self.files_open_blocker() {
            self.editor.error(reason);
            return;
        }
        self.ui.dialog = Some(Dialog {
            kind: DialogKind::Open,
            text: path.display().to_string(),
        });
        self.ui.accept_dialog = true;
        ctx.request_repaint();
    }

    pub(super) fn files_open_blocker(&self) -> Option<&'static str> {
        if !self.editor.picks_scene_file() {
            return Some(crate::editor::ONE_LEVEL);
        }
        if !self.can_open_scene() || self.ui.dialog.is_some() {
            return Some("Finish the current operation before opening a scene from Files");
        }
        let other_work = self
            .close_review_items()
            .iter()
            .any(|item| !item.last_close && item.name != SCENE_ITEM);
        other_work.then_some("Not opened: there is unsaved or running work. Save or undo it first (see Unsaved work details)")
    }
}

/// Why a scene of the connected game cannot be opened.
pub(super) fn not_a_level(folder: &std::path::Path) -> String {
    format!("the connected game opens only *.scene.yaml files in {}", folder.display())
}

fn toolbar(ui: &mut Ui, state: &mut State) {
    ui.horizontal(|ui| {
        let label = ui.label(LBL_FILTER);
        let name = egui::TextEdit::singleline(&mut state.filter).desired_width(FILTER_WIDTH);
        let name_changed = ui.add(name).labelled_by(label.id).changed();
        if kind_box(ui, &mut state.kind) || name_changed {
            state.rebuild_rows();
        }
        if ui.button(LBL_REFRESH).clicked() {
            state.scan(ui.ctx());
        }
        if state.scan.is_some() {
            ui.spinner();
            ui.weak("Scanning");
        } else {
            let root = state.listing.root.display().to_string();
            ui.colored_label(theme::TEXT_WEAK, root);
        }
    });
    let others = state.other_scenes();
    if others > 0 {
        let label = format!("Other games' scenes ({others})");
        if ui.checkbox(&mut state.show_other, label).changed() {
            state.rebuild_rows();
        }
    }
    for note in state.error.iter().cloned().chain(state.listing.notes()) {
        ui.colored_label(theme::WARN, note);
    }
}

/// True when another kind was chosen.
fn kind_box(ui: &mut Ui, kind: &mut Option<Kind>) -> bool {
    let before = *kind;
    egui::ComboBox::from_id_salt("files_kind")
        .selected_text(kind.map_or(LBL_ALL_KINDS, Kind::label))
        .show_ui(ui, |ui| {
            ui.selectable_value(kind, None, LBL_ALL_KINDS);
            for choice in Kind::ALL {
                ui.selectable_value(kind, Some(choice), choice.label());
            }
        });
    before != *kind
}

/// The scene the user double-clicked, if any.
fn list(ui: &mut Ui, state: &mut State, no_model: Option<&str>) -> Option<PathBuf> {
    if let Some(line) = no_model {
        ui.label(line);
    }
    if state.rows.is_empty() && state.scan.is_none() {
        ui.weak("No matching files.");
    }
    let mut clicked = None;
    let mut open = None;
    let height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .id_salt("files_list")
        .auto_shrink([false, false])
        .show_rows(ui, height, state.rows.len(), |ui, visible| {
            // A wrapped name would break the fixed row height.
            ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
            for row in &state.rows[visible] {
                let index = match row {
                    Row::Folder(folder) => {
                        folder_row(ui, folder);
                        continue;
                    }
                    Row::Asset(index) => *index,
                };
                let asset = &state.listing.assets[index];
                let selected = state.selected.as_ref() == Some(&asset.path);
                let response = file_row(ui, asset, selected);
                if response.drag_started_by(egui::PointerButton::Primary) {
                    response.dnd_set_drag_payload(FileDrag {
                        path: asset.path.clone(),
                        name: asset.name.clone(),
                        kind: asset.kind,
                        installed: asset.installed.clone(),
                    });
                }
                if response.clicked() && !selected {
                    clicked = Some(index);
                }
                if opens(&response, asset) {
                    open = Some(asset.path.clone());
                }
            }
        });
    if let Some(asset) = clicked.map(|index| state.listing.assets[index].clone()) {
        state.select(&asset, ui.ctx());
    }
    open
}

fn opens(response: &Response, asset: &Asset) -> bool {
    // A click just before a double click makes egui count three.
    asset.kind == Kind::Scene && (response.double_clicked() || response.triple_clicked())
}

fn folder_row(ui: &mut Ui, folder: &str) {
    let text = if folder.is_empty() {
        "Project folder"
    } else {
        folder
    };
    ui.horizontal(|ui| ui.colored_label(theme::TEXT_WEAK, text));
}

fn file_row(ui: &mut Ui, asset: &Asset, selected: bool) -> Response {
    ui.horizontal(|ui| {
        ui.add_space(FILE_INDENT);
        let response = ui.selectable_label(selected, row_label(asset));
        let response = response.interact(Sense::click_and_drag());
        ui.weak(asset.kind.label());
        response
    })
    .inner
}

fn row_label(asset: &Asset) -> Cow<'_, str> {
    match &asset.scene_use {
        Some(SceneUse::Elsewhere(games)) => format!("{}, {}", asset.name, games[0].name()).into(),
        Some(SceneUse::Unreadable(_)) => format!("{}, cannot be read", asset.name).into(),
        Some(SceneUse::NotALevel(_)) => format!("{}, not a level", asset.name).into(),
        None | Some(SceneUse::Here) => Cow::Borrowed(&asset.name),
    }
}

fn scene_details(ui: &mut Ui, asset: &Asset) {
    match &asset.scene_use {
        Some(SceneUse::Elsewhere(games)) => {
            let names: Vec<_> = games.iter().map(|game| game.name()).collect();
            ui.label(format!("Opens in: {}", names.join(", ")));
        }
        Some(SceneUse::Unreadable(error)) => {
            ui.colored_label(theme::WARN, format!("Cannot be read: {error}"));
        }
        Some(SceneUse::NotALevel(folder)) => {
            ui.colored_label(theme::WARN, format!("Cannot be opened: {}", not_a_level(folder)));
        }
        None | Some(SceneUse::Here) => {
            ui.weak("Double-click to open it.");
        }
    }
}

fn picture(ui: &mut Ui, picture: &Picture) {
    match picture {
        Picture::None => {}
        Picture::Loading(_) => {
            ui.spinner();
        }
        Picture::Ready(handle, [width, height]) => {
            ui.label(format!("{width} x {height} pixels"));
            ui.add(egui::Image::new(handle).max_size(egui::vec2(DETAILS_WIDTH, DETAILS_WIDTH)));
        }
        Picture::Failed(message) => {
            ui.colored_label(theme::WARN, message);
        }
    }
}

fn size_text(bytes: u64) -> String {
    const KIBIBYTE: u64 = 1024;
    const MEBIBYTE: u64 = 1024 * KIBIBYTE;
    match bytes {
        _ if bytes >= MEBIBYTE => format!("{:.1} MiB", bytes as f64 / MEBIBYTE as f64),
        _ if bytes >= KIBIBYTE => format!("{:.1} KiB", bytes as f64 / KIBIBYTE as f64),
        _ => format!("{bytes} bytes"),
    }
}
