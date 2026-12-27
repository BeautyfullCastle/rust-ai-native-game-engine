//! The asset files of the project folder that holds a scene: what they are,
//! how the folder is scanned, and image previews. Nothing here draws.

#[cfg(all(windows, feature = "package-manager"))]
mod choose;
mod games;
#[cfg(feature = "models")]
mod installed;
mod job;
mod preview;
mod reveal;
mod scan;

#[cfg(all(windows, feature = "package-manager"))]
pub(crate) use choose::{active_window, choose_text_file};
pub(crate) use games::{window_args, Levels, SceneUse};
pub(crate) use job::Job;
pub(crate) use preview::{load_preview, Preview};
pub(crate) use reveal::{reveal_in_explorer, CAN_REVEAL};
pub(crate) use scan::{scan_project, Listing, ScanContext};

use std::path::{Path, PathBuf};

/// The file that marks the root folder of a saved project.
const PROJECT_MANIFEST: &str = "orr.project.json";
/// How many folders above the scene are searched for the manifest.
const MANIFEST_SEARCH_DEPTH: usize = 16;

/// The nearest folder above `scene` that has a project manifest.
pub(crate) fn find_project_root(scene: &Path) -> Option<PathBuf> {
    scene
        .parent()?
        .ancestors()
        .take(MANIFEST_SEARCH_DEPTH)
        .find(|folder| folder.join(PROJECT_MANIFEST).is_file())
        .map(Path::to_path_buf)
}

/// What an asset file is, as the Files tab shows and filters it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Scene,
    Model,
    Image,
    Shader,
    Sound,
    Font,
    Data,
}

impl Kind {
    pub(crate) const ALL: [Kind; 7] = [
        Kind::Scene,
        Kind::Model,
        Kind::Image,
        Kind::Shader,
        Kind::Sound,
        Kind::Font,
        Kind::Data,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Scene => "Scene",
            Kind::Model => "Model",
            Kind::Image => "Image",
            Kind::Shader => "Shader",
            Kind::Sound => "Sound",
            Kind::Font => "Font",
            Kind::Data => "Data",
        }
    }

    /// The kind by file name alone. `None` for files that are not listed.
    pub(crate) fn from_name(name: &str) -> Option<Kind> {
        let name = name.to_ascii_lowercase();
        if name.ends_with(".scene.yaml") || name.ends_with(".scene.yml") {
            return Some(Kind::Scene);
        }
        let (_, extension) = name.rsplit_once('.')?;
        Some(match extension {
            "glb" | "gltf" | "orrmodel" | "orrmesh" | "obj" | "fbx" => Kind::Model,
            "png" | "jpg" | "jpeg" | "bmp" | "tga" | "hdr" | "exr" => Kind::Image,
            "wgsl" | "glsl" | "vert" | "frag" | "hlsl" => Kind::Shader,
            "wav" | "ogg" | "mp3" | "flac" | "pcm" => Kind::Sound,
            "ttf" | "otf" => Kind::Font,
            "json" | "yaml" | "yml" | "toml" | "ron" => Kind::Data,
            // The engine's own documents, such as .orrcam or .orrsurf.
            other if other.starts_with("orr") => Kind::Data,
            _ => return None,
        })
    }
}

/// One listed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Asset {
    /// Folder below the root with `/` separators, empty for the root itself.
    pub(crate) folder: String,
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) kind: Kind,
    pub(crate) bytes: u64,
    /// Set for a model inside an installed package, which is listed from the lock.
    pub(crate) installed: Option<PackageAsset>,
    /// Set for a scene that was checked against the games of this build.
    pub(crate) scene_use: Option<SceneUse>,
}

/// An asset of an installed package, as a model binding names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PackageAsset {
    pub(crate) package: String,
    pub(crate) asset: String,
}

#[cfg(test)]
mod tests;
