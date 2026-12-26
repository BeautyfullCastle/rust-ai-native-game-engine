//! Connecting a cooked model file of the project to a body, through the normal assignment.

use std::path::{Path, PathBuf};

use orr_reflect::Guid;

use super::{Bindings, Editor, LocalTransform, ModelKind, ModelPanel};
use crate::model_bindings;

/// The largest dropped file that is compared with installed packages.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) use crate::asset_files::PackageAsset as FileModel;

impl ModelPanel {
    /// The cheap part of [`ModelPanel::drop_root`], for every frame of a drag.
    pub(crate) fn can_bind(&self, editor: &Editor) -> Result<(), String> {
        Self::local_scene(editor).map(drop)
    }

    /// The project whose packages a drop on this scene can bind.
    pub(crate) fn drop_root(&self, editor: &Editor) -> Result<PathBuf, String> {
        let scene = Self::local_scene(editor)?;
        let sidecar = Self::sidecar(&scene);
        match self
            .bindings
            .as_ref()
            .filter(|_| self.scene_matches(editor))
        {
            Some(bindings) => bindings.project_root(),
            None if sidecar.exists() => Bindings::open(sidecar)?.project_root(),
            None => {
                let name = scene.file_name().and_then(|name| name.to_str());
                let name = name.ok_or("Invalid local scene filename")?;
                Bindings::create(sidecar, name.into(), self.project.clone())?.project_root()
            }
        }
    }

    /// Bindings name installed package assets only, so a loose file is matched by content.
    pub(crate) fn file_model(&self, editor: &Editor, file: &Path) -> Result<FileModel, String> {
        let root = self.drop_root(editor)?;
        let size = std::fs::metadata(file).map_err(|error| error.to_string())?;
        if size.len() > MAX_FILE_BYTES {
            return Err("The model file is too large".into());
        }
        let bytes = std::fs::read(file).map_err(|error| error.to_string())?;
        let project = model_bindings::open_project(&root)?;
        let lock = project.verify().map_err(|error| error.to_string())?;
        for (package, locked) in &lock.packages {
            if !locked.manifest.capabilities.contains("models") {
                continue;
            }
            for asset in locked.files.keys() {
                if !asset.to_ascii_lowercase().ends_with(".orrmodel") {
                    continue;
                }
                let installed = project.read_asset(package, asset);
                if installed.map_err(|error| error.to_string())? == bytes {
                    return Ok(FileModel {
                        package: package.clone(),
                        asset: asset.clone(),
                    });
                }
            }
        }
        Err("Not in an installed package. Add it first: File > Content packages".into())
    }

    /// Opens or creates the bindings of this scene. True when that replaced what was open.
    pub(crate) fn open_for_drop(&mut self, editor: &Editor) -> Result<bool, String> {
        if self.scene_matches(editor) {
            return Ok(false);
        }
        let sidecar = Self::sidecar(&Self::local_scene(editor)?);
        self.open_for_editor(editor, !sidecar.exists())?;
        Ok(true)
    }

    /// Undoes [`ModelPanel::open_for_drop`] when nothing came of it.
    pub(crate) fn close_after_drop(&mut self) {
        self.bindings = None;
        self.loaded.clear();
    }

    /// One model-history step. The form then shows what was connected.
    pub(crate) fn connect_file(
        &mut self,
        editor: &Editor,
        guid: Guid,
        model: &FileModel,
    ) -> Result<(), String> {
        let form = (
            self.package.clone(),
            self.asset.clone(),
            self.kind,
            self.transform,
        );
        self.package = model.package.clone();
        self.asset = model.asset.clone();
        self.kind = ModelKind::Static;
        self.transform = LocalTransform::default();
        self.candidate = None;
        let result = self.assign_targets(editor, &[guid]);
        if result.is_err() {
            (self.package, self.asset, self.kind, self.transform) = form;
        }
        result
    }
}
