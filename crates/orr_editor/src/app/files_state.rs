//! What the Files tab holds between frames.

use std::path::PathBuf;
use std::sync::Arc;

use crate::asset_files::{
    load_preview, scan_project, Asset, Job, Kind, Listing, Preview, ScanContext, SceneUse,
};

/// One line of the list.
pub(super) enum Row {
    Folder(String),
    Asset(usize),
}

pub(super) enum Picture {
    None,
    Loading(Job<Result<Preview, String>>),
    Ready(egui::TextureHandle, [u32; 2]),
    Failed(String),
}

pub(in crate::app) struct State {
    /// The scene whose project was last scanned.
    pub(super) scene: Option<PathBuf>,
    pub(super) context: ScanContext,
    pub(super) scan: Option<Job<Result<Listing, String>>>,
    pub(super) listing: Listing,
    pub(super) error: Option<String>,
    pub(super) filter: String,
    pub(super) kind: Option<Kind>,
    /// Whether scenes this window cannot open are listed too.
    pub(super) show_other: bool,
    /// The filtered list, rebuilt only when the listing or a filter changes.
    pub(super) rows: Vec<Row>,
    pub(super) selected: Option<PathBuf>,
    pub(super) picture: Picture,
}

impl Default for State {
    fn default() -> State {
        State {
            scene: None,
            context: ScanContext::default(),
            scan: None,
            listing: Listing::default(),
            error: None,
            filter: String::new(),
            kind: None,
            show_other: false,
            rows: Vec::new(),
            selected: None,
            picture: Picture::None,
        }
    }
}

impl State {
    pub(in crate::app) fn scan(&mut self, ctx: &egui::Context) {
        let Some(scene) = self.scene.clone() else {
            return;
        };
        let ctx = ctx.clone();
        let context = self.context.clone();
        let job = Job::spawn(
            move |cancel| scan_project(&scene, &context, cancel),
            move || ctx.request_repaint(),
        );
        self.error = job.as_ref().err().map(ToString::to_string);
        // Replacing the job drops the old one, so its answer cannot arrive.
        self.scan = job.ok();
    }

    pub(super) fn follow(&mut self, scene: PathBuf, context: ScanContext, ctx: &egui::Context) {
        // A game that was built again may read other levels than before.
        let types = |context: &ScanContext| {
            context.levels.as_ref().map(|levels| levels.types.as_ref().map(Arc::as_ptr))
        };
        let same_types = types(&self.context) == types(&context);
        self.context = context;
        if self.scene.as_ref() == Some(&scene) && same_types {
            return;
        }
        self.scene = Some(scene);
        self.listing = Listing::default();
        self.rows.clear();
        self.scan(ctx);
    }

    /// Takes the answers of the background threads.
    pub(super) fn receive(&mut self, ctx: &egui::Context) {
        if let Some(answer) = self.scan.as_ref().and_then(Job::poll) {
            self.scan = None;
            self.show_listing(
                answer.map_err(String::from).and_then(|listing| listing),
                ctx,
            );
        }
        if let Picture::Loading(job) = &self.picture {
            if let Some(answer) = job.poll() {
                self.picture = match answer.map_err(String::from).and_then(|preview| preview) {
                    Ok(preview) => texture(ctx, preview),
                    Err(error) => Picture::Failed(error),
                };
            }
        }
    }

    fn show_listing(&mut self, answer: Result<Listing, String>, ctx: &egui::Context) {
        self.error = answer.as_ref().err().cloned();
        self.listing = answer.unwrap_or_default();
        self.rebuild_rows();
        // A refresh also reloads the selected picture.
        match self.selected_asset().cloned() {
            Some(asset) => self.select(&asset, ctx),
            None => self.selected = None,
        }
    }

    pub(super) fn rebuild_rows(&mut self) {
        let wanted = self.filter.to_lowercase();
        let mut group = None;
        self.rows.clear();
        for (index, asset) in self.listing.assets.iter().enumerate() {
            if self.kind.is_some_and(|kind| kind != asset.kind)
                || !asset.name.to_lowercase().contains(&wanted)
                || (is_other(asset) && !self.show_other)
            {
                continue;
            }
            let next = (asset.installed.is_some(), &asset.folder);
            if group != Some(next) {
                group = Some(next);
                self.rows.push(Row::Folder(asset.folder.clone()));
            }
            self.rows.push(Row::Asset(index));
        }
    }

    pub(super) fn other_scenes(&self) -> usize {
        self.listing.assets.iter().filter(|asset| is_other(asset)).count()
    }

    pub(super) fn has_installed_model(&self) -> bool {
        self.listing.assets.iter().any(|asset| asset.installed.is_some())
    }

    pub(super) fn selected_asset(&self) -> Option<&Asset> {
        let selected = self.selected.as_ref()?;
        self.listing
            .assets
            .iter()
            .find(|asset| &asset.path == selected)
    }

    pub(super) fn select(&mut self, asset: &Asset, ctx: &egui::Context) {
        self.selected = Some(asset.path.clone());
        self.picture = Picture::None;
        let is_png = asset
            .path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"));
        if asset.kind != Kind::Image || !is_png {
            return;
        }
        let path = asset.path.clone();
        let ctx = ctx.clone();
        let job = Job::spawn(move |_| load_preview(&path), move || ctx.request_repaint());
        self.picture = match job {
            Ok(job) => Picture::Loading(job),
            Err(error) => Picture::Failed(format!("No preview: {error}.")),
        };
    }
}

fn is_other(asset: &Asset) -> bool {
    matches!(asset.scene_use, Some(SceneUse::Elsewhere(_) | SceneUse::Unreadable(_)))
}

fn texture(ctx: &egui::Context, preview: Preview) -> Picture {
    let image = egui::ColorImage::from_rgba_unmultiplied(preview.size, &preview.rgba);
    let handle = ctx.load_texture("files_preview", image, egui::TextureOptions::LINEAR);
    Picture::Ready(handle, preview.source)
}
