//! Offline, content-only packages. No script execution, downloads or Cargo edits.
//! The application supplies its real compiled capabilities through [`Runtime`].
#[cfg(feature = "stormglass-embedded-distribution")]
pub mod stormglass_embedded_distribution;

#[cfg(all(windows, feature = "stormglass-windows-stage"))]
pub mod stormglass_windows_stage;

#[cfg(feature = "stormglass-windows-admission")]
pub mod stormglass_windows_admission;

#[cfg(all(windows, feature = "stormglass-windows-snapshot"))]
pub mod stormglass_windows_snapshot;

#[cfg(any(windows, target_os = "linux"))]
#[path = "source_authoring_core.rs"]
pub mod source_authoring;

#[cfg(all(feature = "model-authoring", any(target_os = "linux", windows)))]
pub mod assembled_package;

#[cfg(all(feature = "model-authoring", any(target_os = "linux", windows)))]
pub mod uv_model_package;

#[cfg(all(feature = "model-authoring", any(target_os = "linux", windows)))]
pub mod retexture_model_package;

mod preview;
pub use preview::{PackageChange, PackagePreview, PackageSelection};
mod explanation;
pub use explanation::PackageExplanation;
mod project_identity;
pub use project_identity::{format_game_id, ProgressProfile, ProjectProgress};
mod cached_revision;
mod checked_remove;
mod keep_dependency;
mod restore_removed;
mod source_export;
pub use source_export::{ExportedSource, SourceExportReport};
mod verification;
pub use verification::PackageVerification;

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MANIFEST: &str = "orr.package.json";
const LOCK: &str = "orr.packages.lock.json";
const MAX_JSON: u64 = 1024 * 1024;
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_TOTAL: u64 = 256 * 1024 * 1024;
const MAX_FILES: usize = 4096;
const MAX_PACKAGES: usize = 128;

#[derive(Debug)]
pub struct Error(String);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self(e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self(e.to_string())
    }
}
pub type Result<T> = std::result::Result<T, Error>;
fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(Error(message.into()))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub name: String,
    pub version: String,
    pub engine: String,
    #[serde(default)]
    pub capabilities: BTreeSet<String>,
    /// Exact versions, never ranges. Dependencies are resolved from supplied local sources
    /// or already installed immutable objects.
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    /// Explicit portable paths; no directory globs or implicit executable hooks.
    pub files: BTreeSet<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LockedPackage {
    pub manifest: Manifest,
    pub digest: String,
    pub files: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    pub schema: u32,
    pub direct: BTreeMap<String, String>,
    pub packages: BTreeMap<String, LockedPackage>,
}
impl Default for Lock {
    fn default() -> Self {
        Self {
            schema: 1,
            direct: BTreeMap::new(),
            packages: BTreeMap::new(),
        }
    }
}
/// Capabilities must come from the application's compiled feature inventory, never a
/// package/project JSON claim. An empty inventory supports generic content only.
#[derive(Clone, Debug)]
pub struct Runtime {
    pub engine_version: Version,
    pub capabilities: BTreeSet<String>,
}
impl Runtime {
    pub fn content_only() -> Self {
        Self {
            engine_version: Version::parse(env!("CARGO_PKG_VERSION")).expect("crate version"),
            capabilities: BTreeSet::new(),
        }
    }
}
/// Project metadata. Schema 1 remains metadata-only; schema 2 selects one
/// entry scene; schema 3 adds explicit CollectDodge progress identity; schema 4
/// adds explicit Room key-checkpoint identity. None
/// selects packages: the lock alone controls package activation and versions.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectManifest {
    pub schema: u32,
    pub engine: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<ProjectEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<ProjectProgress>,
}

// Project metadata is a JSON object. A positional array is refused. Duplicate and
// unknown keys are refused by the derived decoders, and no intermediate JSON
// value may collapse duplicate keys before validation.
struct ObjectOnly<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for ObjectOnly<T> {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Visitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
            type Value = ObjectOnly<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("project metadata object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(ObjectOnly)
            }
        }
        deserializer.deserialize_map(Visitor(std::marker::PhantomData))
    }
}

impl<'de> Deserialize<'de> for ProjectManifest {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            schema: u32,
            engine: String,
            #[serde(default, deserialize_with = "present_entry")]
            entry: Option<ProjectEntry>,
            #[serde(default, deserialize_with = "present_progress")]
            progress: Option<ProjectProgress>,
        }
        let Wire { schema, engine, entry, progress } = ObjectOnly::<Wire>::deserialize(deserializer)?.0;
        Ok(Self { schema, engine, entry, progress })
    }
}

/// Closed launch profiles supported by the project contract. This is metadata,
/// not permission to enable optional code in a consuming application.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProjectGame {
    #[serde(rename = "arena")]
    Arena,
    #[serde(rename = "collect-dodge-v1")]
    CollectDodgeV1,
    #[serde(rename = "room-escape-v1")]
    RoomEscapeV1,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ProjectEntry {
    /// Optional finite Arena background tilemap. Null is not omission.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present_sprites")]
    pub tilemap: Option<String>,
    /// Optional Room-only presentation camera document.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present_sprites")]
    pub camera: Option<String>,
    pub game: ProjectGame,
    /// Portable path relative to the project root.
    pub scene: String,
    /// Optional sprite sidecar, also relative to the project root.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_sprites"
    )]
    pub sprites: Option<String>,
    /// Existing model-binding sidecar, supported only by the closed 3D profile.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present_sprites")]
    pub models: Option<String>,
    /// Optional closed presentation preset. Assets are resolved only by the lock.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_ui"
    )]
    pub ui: Option<ProjectUi>,
    /// Optional Room state-selected character clips.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present_sprites")]
    pub character: Option<String>,
    /// Optional Room-only authored physical-key action map.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present_sprites")]
    pub controls: Option<String>,
    /// Optional Collect-only, presentation-only audio document.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present_sprites")]
    pub audio: Option<String>,
}

/// Refusal for a manifest written by an engine that kept Room lighting in a
/// separate document. The refusal names the conversion instead of leaving the
/// author with a bare "unknown field" error.
pub const REMOVED_ROOM_LIGHTING: &str = "entry.lighting is no longer supported: \
Room lighting now lives in the scene file as orr_gfx Environment, sun and point Light components. \
Opening this project is refused so that its former lighting is not silently dropped. \
This project cannot be opened while the field is there, so convert a working copy: \
1. Leave this project folder unchanged as the backup; it keeps orr.project.json and the former lighting document. \
2. Copy the whole project folder and remove only \"lighting\" from the copy's orr.project.json. \
The copy then opens, with default lighting. \
3. Open the copy in the editor and enter the values of the former lighting document in the scene \
with the field table in docs/room-lighting.md (\"Fields of the former lighting document\"), \
for example with the scene window (Edit the open scene) and the inspector. \
4. Save, reopen the copy and check its lights. \
Removing the field without step 3 leaves the Room with default lighting.";

impl<'de> Deserialize<'de> for ProjectEntry {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(default, deserialize_with = "present_sprites")]
            tilemap: Option<String>,
            #[serde(default, deserialize_with = "present_sprites")]
            camera: Option<String>,
            game: ProjectGame,
            scene: String,
            #[serde(default, deserialize_with = "present_sprites")]
            sprites: Option<String>,
            #[serde(default, deserialize_with = "present_sprites")]
            models: Option<String>,
            #[serde(default, deserialize_with = "present_ui")]
            ui: Option<ProjectUi>,
            #[serde(default, deserialize_with = "present_sprites")]
            character: Option<String>,
            #[serde(default, deserialize_with = "present_sprites")]
            controls: Option<String>,
            #[serde(default, deserialize_with = "present_sprites")]
            audio: Option<String>,
            /// Removed Room lighting document. Present only to name the refusal.
            #[serde(default, deserialize_with = "present_removed")]
            lighting: Option<serde::de::IgnoredAny>,
        }
        let Wire { tilemap, camera, game, scene, sprites, models, ui, character, controls, audio, lighting } =
            Wire::deserialize(deserializer)?;
        if lighting.is_some() {
            return Err(serde::de::Error::custom(REMOVED_ROOM_LIGHTING));
        }
        Ok(Self { tilemap, camera, game, scene, sprites, models, ui, character, controls, audio })
    }
}

fn present_removed<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<serde::de::IgnoredAny>, D::Error> {
    serde::de::IgnoredAny::deserialize(d).map(Some)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProjectUiProfile {
    #[serde(rename = "arena-korean-v1")]
    ArenaKoreanV1,
    #[serde(rename = "collect-authored-v1")]
    CollectAuthoredV1,
    #[serde(rename = "room-authored-v1")]
    RoomAuthoredV1,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectUi {
    pub profile: ProjectUiProfile,
    pub font: ProjectFont,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present_sprites")]
    pub document: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectFont {
    pub package: String,
    pub asset: String,
}

// A missing optional field is valid. An explicitly supplied null is not a
// second spelling of missing launch metadata (including on schema 1).
fn present_entry<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<ProjectEntry>, D::Error> {
    ObjectOnly::<ProjectEntry>::deserialize(d).map(|entry| Some(entry.0))
}
fn present_sprites<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}
fn present_ui<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<ProjectUi>, D::Error> {
    ProjectUi::deserialize(d).map(Some)
}

fn present_progress<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<ProjectProgress>, D::Error> {
    ProjectProgress::deserialize(d).map(Some)
}

impl ProjectManifest {
    fn validate(&self, runtime: &Runtime) -> Result<()> {
        match (self.schema, &self.progress) {
            (1 | 2, None) => {}
            (3 | 4, Some(progress)) => {
                if let Err(message) = progress.validate() {
                    return fail(&message);
                }
                let pair = (self.schema, self.entry.as_ref().map(|e| e.game), progress.profile);
                if !matches!(pair,
                    (3, Some(ProjectGame::CollectDodgeV1), ProgressProfile::CollectDodgeHighscoreV1) |
                    (3, Some(ProjectGame::RoomEscapeV1), ProgressProfile::RoomEscapeClearV1) |
                    (4, Some(ProjectGame::RoomEscapeV1), ProgressProfile::RoomKeyCheckpointV1)) {
                    return fail("progress profile/game does not match project schema");
                }
                if self.schema == 4
                    && !self.entry.as_ref().and_then(|e| e.ui.as_ref()).is_some_and(|ui| {
                        ui.profile == ProjectUiProfile::RoomAuthoredV1
                    })
                {
                    return fail("schema-4 Room checkpoint requires authored Room UI");
                }
            }
            _ => return fail("progress metadata requires schema 3 or 4, each with its matching profile"),
        }
        match (self.schema, &self.entry) {
            (1, None) => {}
            (2..=4, Some(entry)) => {
                portable(&entry.scene)?;
                if let Some(tilemap) = &entry.tilemap {
                    portable(tilemap)?;
                    if self.schema != 2 || entry.game != ProjectGame::Arena
                        || tilemap.contains('/') || tilemap.starts_with('.')
                        || [Some("orr.project.json"), Some("orr.packages.lock.json"), Some(entry.scene.as_str()), entry.sprites.as_deref(), entry.models.as_deref(), entry.camera.as_deref(), entry.ui.as_ref().and_then(|ui| ui.document.as_deref())]
                            .into_iter().flatten().any(|path| path.eq_ignore_ascii_case(tilemap))
                    { return fail("tilemap requires a distinct root-level schema-2 Arena sidecar"); }
                }
                if let Some(sprites) = &entry.sprites {
                    portable(sprites)?;
                    if sprites.eq_ignore_ascii_case(&entry.scene) {
                        return fail("entry scene and sprite sidecar must be different files");
                    }
                }
                if let Some(character) = &entry.character {
                    portable(character)?;
                    let aliases = [Some("orr.project.json"), Some("orr.packages.lock.json"), Some(entry.scene.as_str()),
                        entry.models.as_deref(), entry.camera.as_deref(), entry.tilemap.as_deref(),
                        entry.sprites.as_deref(),
                        entry.ui.as_ref().and_then(|ui| ui.document.as_deref()), entry.controls.as_deref()];
                    if entry.game != ProjectGame::RoomEscapeV1 || !matches!(self.schema, 2 | 3)
                        || character.contains('/') || character.starts_with('.')
                        || aliases.into_iter().flatten().any(|path| path.eq_ignore_ascii_case(character))
                    { return fail("character requires a distinct root-level Room presentation document"); }
                }
                if let Some(controls) = &entry.controls {
                    portable(controls)?;
                    let aliases = [Some("orr.project.json"), Some("orr.packages.lock.json"), Some(entry.scene.as_str()),
                        entry.models.as_deref(), entry.camera.as_deref(), entry.tilemap.as_deref(),
                        entry.character.as_deref(), entry.sprites.as_deref(),
                        entry.ui.as_ref().and_then(|ui| ui.document.as_deref())];
                    if entry.game != ProjectGame::RoomEscapeV1 || !matches!(self.schema, 2 | 3)
                        || controls.contains('/') || controls.starts_with('.')
                        || aliases.into_iter().flatten().any(|path| path.eq_ignore_ascii_case(controls))
                    { return fail("controls require a distinct root-level Room input document"); }
                }
                if let Some(camera) = &entry.camera {
                    portable(camera)?;
                    if entry.game != ProjectGame::RoomEscapeV1 || !matches!(self.schema, 2..=4)
                        || camera.contains('/') || camera.starts_with('.')
                        || camera.eq_ignore_ascii_case("orr.project.json")
                        || camera.eq_ignore_ascii_case("orr.packages.lock.json")
                        || camera.eq_ignore_ascii_case(&entry.scene)
                        || entry.models.as_ref().is_some_and(|p| p.eq_ignore_ascii_case(camera))
                    { return fail("camera requires a distinct root-level Room presentation document"); }
                }
                if let Some(models) = &entry.models {
                    portable(models)?;
                    if entry.game != ProjectGame::RoomEscapeV1 || models.eq_ignore_ascii_case(&entry.scene) {
                        return fail("model sidecar requires room-escape-v1 and must differ from scene");
                    }
                }
                if entry.game == ProjectGame::RoomEscapeV1
                    && (!matches!(self.schema, 2..=4) || entry.sprites.is_some() || entry.models.is_none())
                {
                    return fail("room-escape-v1 requires schema 2, progress schema 3 or checkpoint schema 4 and models, without sprites");
                }
                if let Some(audio) = &entry.audio {
                    portable(audio)?;
                    if entry.game != ProjectGame::CollectDodgeV1
                        || !matches!(self.schema, 2 | 3)
                        || audio.contains('/') || audio.starts_with('.')
                        || audio.eq_ignore_ascii_case("orr.project.json")
                        || audio.eq_ignore_ascii_case("orr.packages.lock.json")
                        || audio.eq_ignore_ascii_case(&entry.scene)
                        || entry.sprites.as_ref().is_some_and(|p| p.eq_ignore_ascii_case(audio))
                        || entry.models.as_ref().is_some_and(|p| p.eq_ignore_ascii_case(audio))
                        || entry.camera.as_ref().is_some_and(|p| p.eq_ignore_ascii_case(audio))
                        || entry.ui.as_ref().and_then(|ui| ui.document.as_ref())
                            .is_some_and(|p| p.eq_ignore_ascii_case(audio))
                    {
                        return fail("audio requires a distinct root-level Collect presentation document");
                    }
                }
                if let Some(ui) = &entry.ui {
                    match (entry.game, ui.profile, &ui.document) {
                        (ProjectGame::Arena, ProjectUiProfile::ArenaKoreanV1, None) => {},
                        (ProjectGame::RoomEscapeV1, ProjectUiProfile::RoomAuthoredV1, Some(document)) => {
                            portable(document)?;
                            if document.contains('/') || document.starts_with('.')
                                || document.eq_ignore_ascii_case("orr.project.json")
                                || document.eq_ignore_ascii_case("orr.packages.lock.json")
                                || document.eq_ignore_ascii_case(&entry.scene)
                                || entry.models.as_ref().is_some_and(|s| s.eq_ignore_ascii_case(document))
                                || [&entry.camera, &entry.character, &entry.controls].into_iter()
                                    .any(|sidecar| sidecar.as_ref().is_some_and(|s| s.eq_ignore_ascii_case(document))) {
                                return fail("Room UI requires a distinct root-level document");
                            }
                        },
                        (ProjectGame::CollectDodgeV1, ProjectUiProfile::CollectAuthoredV1, Some(document)) => {
                            portable(document)?;
                            if document.eq_ignore_ascii_case(&entry.scene) || entry.sprites.as_ref().is_some_and(|s| s.eq_ignore_ascii_case(document)) {
                                return fail("UI document must differ from scene and sprites");
                            }
                        },
                        _ => return fail("UI profile/document does not match project game"),
                    }
                    name(&ui.font.package)?;
                    portable(&ui.font.asset)?;
                }
            }
            (1, Some(_)) => return fail("schema-1 projects cannot contain entry metadata"),
            (2..=4, None) => return fail("schema-2/3/4 projects require an entry"),
            _ => return fail("unsupported project schema"),
        }
        compatible(&self.engine, runtime)
    }
}

/// Exact owned package bytes admitted against one authoritative lock snapshot.
/// Consumers retain this value rather than resolving paths again during playback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageSnapshot {
    /// Exact installed orr.package.json bytes, checked against the locked metadata.
    pub manifest_bytes: Vec<u8>,
    pub locked: LockedPackage,
    pub files: BTreeMap<String, Vec<u8>>,
}

pub struct Project {
    root: PathBuf,
    manifest: Option<ProjectManifest>,
    runtime: Runtime,
    enforce_capabilities: bool,
}
struct PreparedInstall {
    lock: Lock,
    snapshots: BTreeMap<String, BTreeMap<String, Vec<u8>>>,
}
impl Project {
    /// Opens an existing directory. Optional `orr.project.json` constrains the engine;
    /// the lock is the sole authority for direct selection and resolved package state.
    pub fn open(root: impl AsRef<Path>, runtime: Runtime) -> Result<Self> {
        no_links(root.as_ref())?;
        let root = fs::canonicalize(root)?;
        if !root.is_dir() {
            return fail("project root is not a directory");
        }
        let project = root.join("orr.project.json");
        let manifest = match fs::symlink_metadata(&project) {
            Ok(_) => {
                let p: ProjectManifest = json(&project)?;
                p.validate(&runtime)?;
                Some(p)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            root,
            manifest,
            runtime,
            enforce_capabilities: true,
        })
    }
    /// Canonical, symlink-free project root captured at open.
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Validated metadata captured at open, without rewriting it or the lock.
    pub fn manifest(&self) -> Option<&ProjectManifest> {
        self.manifest.as_ref()
    }
    /// Metadata-only installation tool. This cannot read assets: a consuming host must
    /// reopen with its compiled capability inventory before loading content.
    pub fn open_for_install(root: impl AsRef<Path>, engine_version: Version) -> Result<Self> {
        let mut project = Self::open(
            root,
            Runtime {
                engine_version,
                capabilities: BTreeSet::new(),
            },
        )?;
        project.enforce_capabilities = false;
        Ok(project)
    }
    pub fn list(&self) -> Result<Lock> {
        let path = self.root.join(LOCK);
        let lock: Lock = match fs::symlink_metadata(&path) {
            Ok(_) => json(&path)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Lock::default(),
            Err(e) => return Err(e.into()),
        };
        self.validate_lock(&lock)?;
        Ok(lock)
    }
    /// Explain activation from validated lock metadata without reading installed bytes.
    /// This is not an integrity check; use `verify` before consuming whole packages.
    pub fn explain(&self, name: &str) -> Result<PackageExplanation> {
        crate::name(name)?;
        explanation::explain(&self.list()?, name)
    }
    fn validate_lock(&self, lock: &Lock) -> Result<()> {
        if lock.schema != 1 || lock.packages.len() > MAX_PACKAGES {
            return fail("invalid lock schema or package limit");
        }
        for (name, p) in &lock.packages {
            validate_manifest(&p.manifest, &self.runtime, self.enforce_capabilities)?;
            if name != &p.manifest.name
                || p.files.keys().cloned().collect::<BTreeSet<_>>() != p.manifest.files
                || !hex_digest(&p.digest)
                || p.files.values().any(|s| !hex_digest(s))
                || identity(p)? != p.digest
            {
                return fail("invalid lock identity");
            }
        }
        let resolved = resolve(&lock.direct, &lock.packages)?;
        if resolved != lock.packages {
            return fail("lock contains unreachable packages");
        }
        Ok(())
    }
    /// Verify every installed byte against the authoritative lock before use.
    pub fn verify(&self) -> Result<Lock> {
        let lock = self.list()?;
        for p in lock.packages.values() {
            self.verify_object(p)?;
        }
        Ok(lock)
    }
    fn object(&self, p: &LockedPackage) -> PathBuf {
        self.root.join(".orr/packages/objects").join(&p.digest)
    }
    fn verify_object(&self, p: &LockedPackage) -> Result<()> {
        let root = self.object(p);
        no_links(&root)?;
        let stored: Manifest = json(&root.join(MANIFEST))?;
        if stored != p.manifest {
            return fail("installed manifest changed");
        }
        let mut total = 0;
        for (path, digest) in &p.files {
            let bytes = read_bounded(&root.join(path), MAX_FILE)?;
            total += bytes.len() as u64;
            if total > MAX_TOTAL || hash(&bytes) != *digest {
                return fail(format!("installed content changed: {path}"));
            }
        }
        Ok(())
    }
    /// Returns verified asset bytes, never an unchecked path vulnerable to later edits.
    pub fn read_asset(&self, package: &str, path: &str) -> Result<Vec<u8>> {
        if !self.enforce_capabilities {
            return fail("asset loading requires a compiled host capability inventory");
        }
        portable(path)?;
        let lock = self.list()?;
        let p = lock
            .packages
            .get(package)
            .ok_or_else(|| Error(format!("missing package: {package}")))?;
        let expected = p
            .files
            .get(path)
            .ok_or_else(|| Error(format!("asset not declared: {path}")))?;
        let bytes = read_bounded(&self.object(p).join(path), MAX_FILE)?;
        if hash(&bytes) != *expected {
            return fail(format!("installed content changed: {path}"));
        }
        Ok(bytes)
    }
    /// Read a portable project-relative regular file within a caller's tighter bound.
    /// Rejects symlink ancestors, FIFOs/devices and oversize inputs before opening.
    pub fn read_file_bounded(&self, path: &str, limit: u64) -> Result<Vec<u8>> {
        if !self.enforce_capabilities {
            return fail("file loading requires a compiled host capability inventory");
        }
        portable(path)?;
        if path.split('/').next().is_some_and(|part| part.eq_ignore_ascii_case(".orr")) {
            return fail("installed package files require checked package asset admission");
        }
        read_bounded(&self.root.join(path), limit.min(MAX_FILE))
    }

    /// Capture exact immutable package identity and all declared bytes using one lock
    /// read. Bounds are enforced before each allocation and cannot widen global limits.
    /// Concurrent hostile filesystem replacement remains outside the package boundary.
    pub fn read_package_bounded(
        &self,
        package: &str,
        max_files: usize,
        max_file_bytes: u64,
        max_total_bytes: u64,
    ) -> Result<PackageSnapshot> {
        if !self.enforce_capabilities {
            return fail("asset loading requires a compiled host capability inventory");
        }
        let lock = self.list()?;
        let locked = lock.packages.get(package)
            .ok_or_else(|| Error(format!("missing package: {package}")))?.clone();
        if locked.files.len() > max_files.min(MAX_FILES) {
            return fail("package exceeds consuming file-count bound");
        }
        let root = self.object(&locked);
        let max_total_bytes = max_total_bytes.min(MAX_TOTAL);
        let max_file_bytes = max_file_bytes.min(MAX_FILE);
        let manifest_bytes = read_bounded(
            &root.join(MANIFEST), MAX_JSON.min(max_file_bytes).min(max_total_bytes),
        )?;
        let stored: Manifest = serde_json::from_slice(&manifest_bytes)?;
        if stored != locked.manifest {
            return fail("installed manifest changed");
        }
        let mut total = manifest_bytes.len() as u64;
        let mut files = BTreeMap::new();
        for (path, expected) in &locked.files {
            let limit = max_file_bytes.min(max_total_bytes.saturating_sub(total));
            let bytes = read_bounded(&root.join(path), limit)?;
            total += bytes.len() as u64;
            if hash(&bytes) != *expected {
                return fail(format!("installed content changed: {path}"));
            }
            files.insert(path.clone(), bytes);
        }
        Ok(PackageSnapshot { manifest_bytes, locked, files })
    }

    /// Select each supplied source directly, resolving dependencies from active objects.
    pub fn install(&self, sources: &[PathBuf]) -> Result<Lock> {
        self.install_with_dependencies(sources, &[])
    }
    /// Candidate sources supply dependencies without adding direct selections. Only
    /// reachable candidates become active. One exact version per package name.
    pub fn install_with_dependencies(
        &self,
        sources: &[PathBuf],
        candidates: &[PathBuf],
    ) -> Result<Lock> {
        self.install_transaction(sources, candidates, None, None, || Ok(()))
    }
    /// Activate precisely a preflighted candidate, only while the complete old
    /// lock still matches. The callback runs under the writer guard immediately
    /// before publication; an error retains the old active lock. Object staging
    /// may leave unreachable immutable objects. No fallible work follows rename.
    pub fn install_checked(
        &self,
        sources: &[PathBuf],
        expected: &Lock,
        approved: &Lock,
        before_publish: impl FnOnce() -> std::result::Result<(), String>,
    ) -> Result<Lock> {
        self.install_transaction(sources, &[], Some(expected), Some(approved), before_publish)
    }
    /// Checked activation with explicit dependency candidates. Candidates do not
    /// become direct selections; the same writer, snapshots and publication
    /// ordering as `install_checked` apply, including its orphan-cache caveat.
    pub fn install_checked_with_dependencies(
        &self,
        sources: &[PathBuf],
        candidates: &[PathBuf],
        expected: &Lock,
        approved: &Lock,
        before_publish: impl FnOnce() -> std::result::Result<(), String>,
    ) -> Result<Lock> {
        self.install_transaction(sources, candidates, Some(expected), Some(approved), before_publish)
    }
    fn install_transaction(
        &self,
        sources: &[PathBuf],
        candidates: &[PathBuf],
        expected: Option<&Lock>,
        approved: Option<&Lock>,
        before_publish: impl FnOnce() -> std::result::Result<(), String>,
    ) -> Result<Lock> {
        self.require_mutable_presentation()?;
        if sources.is_empty() || sources.len() + candidates.len() > MAX_PACKAGES {
            return fail("supply 1..128 local package directories");
        }
        let _guard = self.writer()?;
        let previous = self.verify()?;
        if expected.is_some_and(|expected| expected != &previous) {
            return fail("active package lock changed since preparation");
        }
        let PreparedInstall { lock, snapshots } =
            self.prepare_install(previous, sources, candidates)?;
        if approved.is_some_and(|approved| approved != &lock) {
            return fail("candidate package lock differs from preflighted content");
        }
        for p in lock.packages.values() {
            if let Some(files) = snapshots.get(&p.digest) {
                self.store(p, files)?;
            }
        }
        before_publish().map_err(Error)?;
        self.require_mutable_presentation()?;
        self.publish(&lock)?;
        Ok(lock)
    }
    /// Preview verified content and graph changes without acquiring a writer,
    /// staging objects or publishing a lock. This is an observation, not a reservation.
    pub fn preview_install(&self, sources: &[PathBuf]) -> Result<PackagePreview> {
        self.preview_install_with_dependencies(sources, &[])
    }
    /// Dependency candidates do not become direct selections. Compiled capability
    /// validation follows this Project's existing host/install-only mode.
    pub fn preview_install_with_dependencies(
        &self,
        sources: &[PathBuf],
        candidates: &[PathBuf],
    ) -> Result<PackagePreview> {
        let previous = self.verify()?;
        let prepared = self.prepare_install(previous.clone(), sources, candidates)?;
        Ok(PackagePreview::between(previous, prepared.lock))
    }
    /// Preview removal of a direct selection. Stored objects are never deleted.
    pub fn preview_remove(&self, name: &str) -> Result<PackagePreview> {
        let previous = self.verify()?;
        let candidate = self.prepare_remove(previous.clone(), name)?;
        Ok(PackagePreview::between(previous, candidate))
    }
    fn prepare_install(
        &self,
        previous: Lock,
        sources: &[PathBuf],
        candidates: &[PathBuf],
    ) -> Result<PreparedInstall> {
        if sources.is_empty() || sources.len() + candidates.len() > MAX_PACKAGES {
            return fail("supply 1..128 local package directories");
        }
        let mut direct = previous.direct;
        let mut available = previous.packages;
        let mut snapshots = BTreeMap::new();
        let mut source_names = BTreeSet::new();
        let mut transaction_bytes = 0_u64;
        for (source, selected) in sources
            .iter()
            .map(|p| (p, true))
            .chain(candidates.iter().map(|p| (p, false)))
        {
            let (p, files) = snapshot(source, &self.runtime, self.enforce_capabilities)?;
            transaction_bytes += files.values().map(|b| b.len() as u64).sum::<u64>();
            if transaction_bytes > MAX_TOTAL {
                return fail("transaction byte limit exceeded");
            }
            if !source_names.insert(p.manifest.name.clone()) {
                return fail("duplicate package name in install");
            }
            if let Some(old) = available.get(&p.manifest.name) {
                if old.manifest.version == p.manifest.version && old.digest != p.digest {
                    return fail(
                        "same name/version has different content; bump the package version",
                    );
                }
            }
            if selected {
                direct.insert(p.manifest.name.clone(), p.manifest.version.clone());
            }
            snapshots.insert(p.digest.clone(), files);
            available.insert(p.manifest.name.clone(), p);
        }
        let packages = resolve(&direct, &available)?;
        let lock = Lock {
            schema: 1,
            direct,
            packages,
        };
        // Match publication validation and its encoded-byte limit before claiming
        // feasibility, or before storing any new immutable objects.
        self.encode_lock(&lock)?;
        Ok(PreparedInstall { lock, snapshots })
    }
    fn prepare_remove(&self, old: Lock, name: &str) -> Result<Lock> {
        crate::name(name)?;
        let mut direct = old.direct;
        if direct.remove(name).is_none() {
            return fail(format!("not a direct package: {name}"));
        }
        let packages = resolve(&direct, &old.packages)?;
        let lock = Lock { schema: 1, direct, packages };
        self.encode_lock(&lock)?;
        Ok(lock)
    }
    /// Remove a direct selection. A required transitive package remains active.
    /// Stored objects and all source files are retained.
    pub fn remove(&self, name: &str) -> Result<Lock> {
        self.require_mutable_presentation()?;
        let _guard = self.writer()?;
        let old = self.verify()?;
        let lock = self.prepare_remove(old, name)?;
        self.require_mutable_presentation()?;
        self.publish(&lock)?;
        Ok(lock)
    }
    /// Tilemap v1 cannot prove arbitrary package changes preserve all references.
    /// Re-read rather than trusting an old Project handle's manifest snapshot.
    fn require_mutable_presentation(&self) -> Result<()> {
        let path = self.root.join("orr.project.json");
        let current = match fs::symlink_metadata(&path) {
            Ok(_) => Some(json::<ProjectManifest>(&path)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if current != self.manifest {
            return fail("project manifest changed since package operation opened; reopen project");
        }
        if current.as_ref().and_then(|manifest| manifest.entry.as_ref()).is_some_and(|entry| entry.tilemap.is_some()) {
            return fail("tilemap projects do not support package installation, removal, revision changes or image reimport yet");
        }
        Ok(())
    }
    fn writer(&self) -> Result<Writer> {
        let dir = self.root.join(".orr/packages");
        safe_mkdir(&dir)?;
        let path = dir.join("writer.lock");
        // A stale guard after a crash is deliberately fail-closed. Never steal locks.
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| {
                Error(format!(
                    "package writer unavailable (stale guard requires manual recovery): {e}"
                ))
            })?;
        let guard = Writer(path);
        writeln!(f, "{}", std::process::id())?;
        f.sync_all()?;
        Ok(guard)
    }
    fn store(&self, p: &LockedPackage, files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
        let objects = self.root.join(".orr/packages/objects");
        safe_mkdir(&objects)?;
        let destination = self.object(p);
        if fs::symlink_metadata(&destination).is_ok() {
            return self.verify_object(p);
        }
        let stage = tempfile::Builder::new()
            .prefix("stage-")
            .tempdir_in(&objects)?;
        write_sync(
            &stage.path().join(MANIFEST),
            &serde_json::to_vec_pretty(&p.manifest)?,
        )?;
        for (path, bytes) in files {
            let target = stage.path().join(path);
            safe_mkdir(target.parent().expect("asset parent"))?;
            write_sync(&target, bytes)?;
        }
        #[cfg(test)]
        injected_failure("object-stage")?;
        // Publish an immutable object first; interrupted installs may leave unreachable
        // objects, but cannot expose a partial object through the active lock.
        fs::rename(stage.path(), &destination)?;
        Ok(())
    }
    fn encode_lock(&self, lock: &Lock) -> Result<Vec<u8>> {
        self.validate_lock(lock)?;
        let encoded = serde_json::to_vec_pretty(lock)?;
        if encoded.len() as u64 >= MAX_JSON {
            return fail("lock byte limit exceeded");
        }
        Ok(encoded)
    }
    fn publish(&self, lock: &Lock) -> Result<()> {
        let encoded = self.encode_lock(lock)?;
        let path = self.root.join(LOCK);
        if fs::symlink_metadata(&path).is_ok() {
            no_links(&path)?;
        }
        let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
        file.write_all(&encoded)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        #[cfg(test)]
        injected_failure("lock-publish")?;
        file.persist(&path)
            .map_err(|e| Error(format!("atomic lock publish failed: {}", e.error)))?;
        // Process-interruption atomicity is guaranteed by rename. Power-loss durability
        // of directory metadata is filesystem-specific and is not claimed by v1.
        Ok(())
    }
}
struct Writer(PathBuf);
impl Drop for Writer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn inspect(source: impl AsRef<Path>, runtime: &Runtime) -> Result<LockedPackage> {
    snapshot(source.as_ref(), runtime, true).map(|(p, _)| p)
}
/// Inspect bytes/engine compatibility without claiming host capability support.
pub fn inspect_for_install(
    source: impl AsRef<Path>,
    engine_version: Version,
) -> Result<LockedPackage> {
    snapshot(
        source.as_ref(),
        &Runtime {
            engine_version,
            capabilities: BTreeSet::new(),
        },
        false,
    )
    .map(|(p, _)| p)
}
fn snapshot(
    source: &Path,
    runtime: &Runtime,
    enforce_capabilities: bool,
) -> Result<(LockedPackage, BTreeMap<String, Vec<u8>>)> {
    no_links(source)?;
    let manifest: Manifest = json(&source.join(MANIFEST))?;
    validate_manifest(&manifest, runtime, enforce_capabilities)?;
    let mut files = BTreeMap::new();
    let mut hashes = BTreeMap::new();
    let mut total = 0;
    for path in &manifest.files {
        let bytes = read_bounded(&source.join(path), MAX_FILE)?;
        total += bytes.len() as u64;
        if total > MAX_TOTAL {
            return fail("package byte limit exceeded");
        }
        hashes.insert(path.clone(), hash(&bytes));
        files.insert(path.clone(), bytes);
    }
    let mut package = LockedPackage {
        manifest,
        digest: String::new(),
        files: hashes,
    };
    package.digest = identity(&package)?;
    Ok((package, files))
}
fn identity(p: &LockedPackage) -> Result<String> {
    // Struct field order and BTree collections give one canonical JSON encoding.
    let bytes = serde_json::to_vec(&("orr-package-v1", &p.manifest, &p.files))?;
    Ok(hash(&bytes))
}
fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn hex_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn compatible(engine: &str, runtime: &Runtime) -> Result<()> {
    let req =
        VersionReq::parse(engine).map_err(|e| Error(format!("invalid engine requirement: {e}")))?;
    if !req.matches(&runtime.engine_version) {
        return fail("incompatible engine version");
    }
    Ok(())
}
fn name(s: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 64
        || !s
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
    {
        return fail("invalid package/capability name");
    }
    Ok(())
}
fn exact(v: &str) -> Result<()> {
    let parsed =
        Version::parse(v).map_err(|e| Error(format!("exact semantic version required: {e}")))?;
    if parsed.to_string() != v {
        return fail("noncanonical version");
    }
    Ok(())
}
fn validate_manifest(m: &Manifest, runtime: &Runtime, enforce_capabilities: bool) -> Result<()> {
    if m.schema != 1
        || m.files.len() > MAX_FILES
        || m.dependencies.len() > MAX_PACKAGES
        || m.capabilities.len() > 128
    {
        return fail("unsupported manifest schema or bounds");
    }
    name(&m.name)?;
    exact(&m.version)?;
    compatible(&m.engine, runtime)?;
    for cap in &m.capabilities {
        name(cap)?;
        if enforce_capabilities && !runtime.capabilities.contains(cap) {
            return fail(format!("missing compiled capability: {cap}"));
        }
    }
    for (dep, version) in &m.dependencies {
        name(dep)?;
        exact(version)?;
    }
    let mut folded = BTreeSet::new();
    for path in &m.files {
        portable(path)?;
        if path
            .split('/')
            .next()
            .is_some_and(|part| part.eq_ignore_ascii_case(MANIFEST))
            || !folded.insert(path.to_ascii_lowercase())
        {
            return fail("reserved or case-colliding asset path");
        }
    }
    for path in &folded {
        for (index, _) in path.match_indices('/') {
            if folded.contains(&path[..index]) {
                return fail("file/directory path collision");
            }
        }
    }
    Ok(())
}
fn portable(path: &str) -> Result<()> {
    if path.is_empty() || path.len() > 240 || !path.is_ascii() || path.split('/').count() > 16 {
        return fail("invalid portable asset path");
    }
    for part in path.split('/') {
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with('.')
            || part.len() > 100
            || !part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit())
        {
            return fail(format!("nonportable asset path: {path}"));
        }
    }
    Ok(())
}
fn resolve(
    direct: &BTreeMap<String, String>,
    available: &BTreeMap<String, LockedPackage>,
) -> Result<BTreeMap<String, LockedPackage>> {
    fn visit(
        name: &str,
        version: &str,
        available: &BTreeMap<String, LockedPackage>,
        active: &mut BTreeSet<String>,
        path: &mut Vec<String>,
        output: &mut BTreeMap<String, LockedPackage>,
    ) -> Result<()> {
        let p = available
            .get(name)
            .ok_or_else(|| Error(format!("missing dependency/package: {name}@{version}")))?;
        if p.manifest.version != version {
            return fail(format!(
                "version conflict: {name} requires {version}, available {}",
                p.manifest.version
            ));
        }
        if active.contains(name) {
            // The DFS path contains exactly the active ancestors. Report only
            // the closed cycle, not the selecting prefix that led into it.
            // All path entries already passed exact-version admission above.
            let cycle = path
                .iter()
                .skip_while(|node| node.as_str() != name)
                .map(|node| format!("{node}@{}", available[node].manifest.version))
                .chain(std::iter::once(format!("{name}@{version}")))
                .collect::<Vec<_>>()
                .join(" -> ");
            return fail(format!("dependency cycle: {cycle}"));
        }
        if output.contains_key(name) {
            return Ok(());
        }
        if active.len() + output.len() >= MAX_PACKAGES {
            return fail("package graph limit exceeded");
        }
        active.insert(name.to_string());
        path.push(name.to_string());
        for (dep, version) in &p.manifest.dependencies {
            visit(dep, version, available, active, path, output)?;
        }
        path.pop();
        active.remove(name);
        output.insert(name.to_string(), p.clone());
        Ok(())
    }
    let mut output = BTreeMap::new();
    let mut active = BTreeSet::new();
    let mut path = Vec::new();
    for (name, version) in direct {
        visit(
            name,
            version,
            available,
            &mut active,
            &mut path,
            &mut output,
        )?;
    }
    Ok(output)
}
fn no_links(path: &Path) -> Result<()> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    if !absolute.is_absolute() {
        return fail("absolute path required after resolving current directory");
    }
    let mut current = PathBuf::new();
    let mut components = absolute.components().peekable();
    while let Some(component) = components.next() {
        if component == std::path::Component::ParentDir {
            return fail("parent traversal rejected");
        }
        current.push(component);
        // A Windows prefix is not a directory: canonicalize produces verbatim
        // paths whose bare prefix (e.g. \\?\C:) names a device, not its root.
        // Wait for RootDir, then check the root and every actual ancestor.
        // A verbatim UNC share can itself be the root with no RootDir component;
        // in that case the prefix must be checked rather than skipped.
        if matches!(component, std::path::Component::Prefix(_))
            && components.peek() == Some(&std::path::Component::RootDir)
        {
            continue;
        }
        let m = fs::symlink_metadata(&current)?;
        if m.file_type().is_symlink() {
            return fail(format!("symlink rejected: {}", current.display()));
        }
    }
    Ok(())
}
fn safe_mkdir(path: &Path) -> Result<()> {
    if path.exists() {
        no_links(path)?;
        if !path.is_dir() {
            return fail("directory expected");
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        safe_mkdir(parent)?;
    }
    fs::create_dir(path)?;
    no_links(path)
}
fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    no_links(path)?;
    // Reject FIFOs/devices before opening: opening a FIFO for reading can block
    // indefinitely even when we would reject its descriptor metadata afterward.
    // Concurrent hostile path replacement remains outside the documented boundary.
    let before_open = fs::symlink_metadata(path)?;
    if !before_open.is_file() || before_open.len() > limit {
        return fail("regular file required within size bound");
    }
    let mut file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return fail("regular file required within size bound");
    }
    let mut bytes = Vec::new();
    (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return fail("file grew beyond size limit");
    }
    Ok(bytes)
}
fn json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_slice(&read_bounded(path, MAX_JSON)?)?)
}
fn write_sync(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    static FAILURE_POINT: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}
#[cfg(test)]
fn injected_failure(point: &str) -> Result<()> {
    FAILURE_POINT.with(|current| {
        if current.get() == point {
            current.set("");
            fail(format!("injected failure: {point}"))
        } else {
            Ok(())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_dir() -> tempfile::TempDir {
        // Resolve only the trusted system-temp root before creating any fixture
        // content. macOS temp paths may traverse /var -> /private/var, while
        // production deliberately rejects symlinks in every input ancestor.
        let root = std::env::temp_dir();
        #[cfg(unix)]
        let root = fs::canonicalize(root).unwrap();
        tempfile::tempdir_in(root).unwrap()
    }

    #[test]
    fn project_metadata_is_an_object_not_a_positional_array() {
        let entry = serde_json::json!({"game":"room-escape-v1", "scene":"room.yaml",
            "camera":"room.camera.json"});
        for schema in [1, 2, 3] {
            let root_sequence = serde_json::json!([schema, "*", entry]);
            assert!(serde_json::from_value::<ProjectManifest>(root_sequence).is_err());
            let entry_sequence = serde_json::json!({"schema":schema,"engine":"*","entry":["room-escape-v1", "room.yaml"]});
            assert!(serde_json::from_value::<ProjectManifest>(entry_sequence).is_err());
        }
        for camera in ["null", "[1]", "42"] {
            let encoded = format!(r#"{{"schema":2,"engine":"*","entry":{{"game":"room-escape-v1","scene":"room.yaml","camera":{camera}}}}}"#);
            assert!(serde_json::from_str::<ProjectManifest>(&encoded).is_err());
        }
        // A manifest that still names a lighting document is refused: Room lighting lives in the scene now.
        let removed = r#"{"schema":2,"engine":"*","entry":{"game":"room-escape-v1","scene":"room.yaml","lighting":"room.lighting.json"}}"#;
        let refusal = serde_json::from_str::<ProjectManifest>(removed).unwrap_err().to_string();
        assert!(refusal.contains("entry.lighting is no longer supported"), "{refusal}");
        assert!(refusal.contains("backup") && refusal.contains("docs/room-lighting.md"), "{refusal}");
        // The steps can be followed in order: the key is removed from a copy, which then opens,
        // before the editor is needed.
        let copy = refusal.find("Copy the whole project folder").expect(&refusal);
        let editor = refusal.find("Open the copy in the editor").expect(&refusal);
        assert!(copy < editor, "{refusal}");
        // Null or any other value is the same removed field, not a second spelling of absence.
        for value in ["null", "{}", "42"] {
            let encoded = format!(r#"{{"schema":2,"engine":"*","entry":{{"game":"room-escape-v1","scene":"room.yaml","lighting":{value}}}}}"#);
            let refusal = serde_json::from_str::<ProjectManifest>(&encoded).unwrap_err().to_string();
            assert!(refusal.contains("entry.lighting is no longer supported"), "{value}: {refusal}");
        }
        for encoded in [
            r#"{"schema":2,"engine":"*","entry":{"game":"room-escape-v1","scene":"room.yaml","camera":"a.json","camera":"b.json"}}"#,
            r#"{"schema":2,"schema":2,"engine":"*"}"#,
            r#"{"schema":2,"engine":"*","unknown":0}"#,
            r#"{"schema":2,"engine":"*","entry":null}"#,
            r#"{"schema":2,"engine":"*","progress":null}"#,
        ] { assert!(serde_json::from_str::<ProjectManifest>(encoded).is_err()); }
    }

    #[test]
    fn room_ui_document_is_root_level_and_distinct_from_every_sidecar() {
        let manifest = |document: &str| -> ProjectManifest {
            serde_json::from_str(&format!(
                r#"{{"schema":2,"engine":"*","entry":{{"game":"room-escape-v1","scene":"room.yaml","models":"models.json","camera":"room.camera.json","character":"room.character.json","controls":"room.controls.json","ui":{{"profile":"room-authored-v1","document":"{document}","font":{{"package":"korean-game-ui","asset":"OrreryKoreanUI.otf"}}}}}}}}"#
            ))
            .unwrap()
        };
        manifest("room.ui.json").validate(&Runtime::content_only()).unwrap();
        for clash in [
            "room.yaml", "MODELS.json", "room.camera.json",
            "room.character.json", "Room.Controls.json", "orr.project.json",
            "ui/room.ui.json", ".room.ui.json",
        ] {
            assert!(manifest(clash).validate(&Runtime::content_only()).is_err(), "{clash}");
        }
    }

    #[test]
    fn room_controls_is_optional_non_null_and_root_distinct() {
        let legacy: ProjectEntry =
            serde_json::from_str(r#"{"game":"room-escape-v1","scene":"room.yaml"}"#).unwrap();
        let serialized = serde_json::to_value(&legacy).unwrap();
        assert!(serialized.get("controls").is_none());
        assert_eq!(
            serde_json::to_string(&legacy).unwrap(),
            r#"{"game":"room-escape-v1","scene":"room.yaml"}"#
        );
        assert_eq!(legacy.controls, None);
        let manifest: ProjectManifest = serde_json::from_str(
            r#"{"schema":2,"engine":"*","entry":{"game":"room-escape-v1","scene":"room.yaml","models":"models.json","controls":"room.controls.json"}}"#,
        )
        .unwrap();
        manifest.validate(&Runtime::content_only()).unwrap();
        let schema_three: ProjectManifest = serde_json::from_str(
            r#"{"schema":3,"engine":"*","entry":{"game":"room-escape-v1","scene":"room.yaml","models":"models.json","controls":"room.controls.json"},"progress":{"schema":1,"game_id":"12345678-1234-4234-8234-123456789abc","profile":"room-escape-clear-v1"}}"#,
        )
        .unwrap();
        schema_three.validate(&Runtime::content_only()).unwrap();
        assert_eq!(
            schema_three
                .entry
                .as_ref()
                .unwrap()
                .controls
                .as_deref(),
            Some("room.controls.json")
        );
        let null: serde_json::Result<ProjectManifest> = serde_json::from_str(
            r#"{"schema":2,"engine":"*","entry":{"game":"room-escape-v1","scene":"room.yaml","models":"models.json","controls":null}}"#,
        );
        assert!(null.is_err());
        for controls in [
            "\"room.yaml\"",
            "\"ORR.PROJECT.JSON\"",
            "\"sub/controls.json\"",
        ] {
            let raw = format!(
                r#"{{"schema":2,"engine":"*","entry":{{"game":"room-escape-v1","scene":"room.yaml","models":"models.json","controls":{controls}}}}}"#
            );
            let parsed: ProjectManifest = serde_json::from_str(&raw).unwrap();
            assert!(parsed.validate(&Runtime::content_only()).is_err());
        }
    }

    #[test]
    fn project_schemas_preserve_metadata_and_only_describe_entry_content() {
        let tmp = fixture_dir();
        let path = tmp.path().join("orr.project.json");
        let legacy = br#"{"schema":1,"engine":"^0.0.1"}"#;
        fs::write(&path, legacy).unwrap();
        let project = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        assert_eq!(project.manifest().unwrap().schema, 1);
        assert!(project.manifest().unwrap().entry.is_none());
        assert_eq!(fs::read(&path).unwrap(), legacy);
        assert_eq!(project.list().unwrap(), Lock::default());
        assert!(!tmp.path().join(LOCK).exists());

        let saved = br#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"scenes/arena.scene.yaml","sprites":"arena.sprites.json"}}"#;
        fs::write(&path, saved).unwrap();
        let project = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        let entry = project.manifest().unwrap().entry.as_ref().unwrap();
        assert_eq!(entry.game, ProjectGame::Arena);
        assert_eq!(entry.scene, "scenes/arena.scene.yaml");
        assert_eq!(entry.sprites.as_deref(), Some("arena.sprites.json"));
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert!(!tmp.path().join(LOCK).exists());
        // Package metadata tools do not need the optional presentation feature
        // or existing scene files merely to install/remove content.
        let src_root = fixture_dir();
        let src = source(src_root.path(), "art", &[]);
        let installer =
            Project::open_for_install(tmp.path(), Runtime::content_only().engine_version).unwrap();
        let installed = installer.install(&[src]).unwrap();
        assert_eq!(
            installed.direct.get("art").map(String::as_str),
            Some("1.0.0")
        );
        installer.verify().unwrap();
        installer.remove("art").unwrap();
        assert_eq!(fs::read(&path).unwrap(), saved);
    }

    #[test]
    fn project_entry_contract_rejects_ambiguous_unsupported_and_unsafe_metadata() {
        let tmp = fixture_dir();
        let path = tmp.path().join("orr.project.json");
        let invalid = [
            r#"{"schema":0,"engine":"^0.0.1"}"#,
            r#"{"schema":3,"engine":"^0.0.1"}"#,
            r#"{"schema":2,"engine":"^0.0.1"}"#,
            r#"{"schema":1,"engine":"^0.0.1","entry":null}"#,
            r#"{"schema":1,"engine":"^0.0.1","entry":{"game":"arena","scene":"a.yaml"}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"physics","scene":"a.yaml"}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"Arena","scene":"a.yaml"}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"scene":"a.yaml"}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"../a.yaml"}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"/a.yaml"}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"a.yaml","sprites":"../b.json"}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"a.yaml","sprites":"A.yaml"}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"a.yaml","sprites":null}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"a.yaml","unknown":0}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"a.yaml"},"packages":{}}"#,
            r#"{"schema":2,"schema":1,"engine":"^0.0.1","entry":{"game":"arena","scene":"a.yaml"}}"#,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"a.yaml","scene":"b.yaml"}}"#,
            r#"{"schema":2,"engine":">=99.0.0","entry":{"game":"arena","scene":"a.yaml"}}"#,
        ];
        for text in invalid {
            fs::write(&path, text).unwrap();
            assert!(
                Project::open(tmp.path(), Runtime::content_only()).is_err(),
                "accepted {text}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            assert!(!tmp.path().join(LOCK).exists());
        }
        fs::write(
            &path,
            r#"{"schema":2,"engine":"^0.0.1","entry":{"game":"arena","scene":"a.yaml"}}"#,
        )
        .unwrap();
        assert!(Project::open(tmp.path(), Runtime::content_only())
            .unwrap()
            .manifest()
            .unwrap()
            .entry
            .as_ref()
            .unwrap()
            .sprites
            .is_none());
    }

    #[test]
    fn project_ui_is_strict_optional_metadata_without_activation_authority() {
        let tmp = fixture_dir();
        let path = tmp.path().join("orr.project.json");
        let base = r#"{"schema":2,"engine":"*","entry":{"game":"arena","scene":"arena.yaml"}}"#;
        let without: ProjectManifest = serde_json::from_str(base).unwrap();
        assert!(without.entry.as_ref().unwrap().ui.is_none());
        assert_eq!(serde_json::to_string(&without).unwrap(), base);
        let valid_ui = r#"{"profile":"arena-korean-v1","font":{"package":"korean-game-ui","asset":"OrreryKoreanUI.otf"}}"#;
        let with = |ui: &str| {
            format!("{{\"schema\":2,\"engine\":\"*\",\"entry\":{{\"game\":\"arena\",\"scene\":\"arena.yaml\",\"ui\":{ui}}}}}")
        };
        fs::write(&path, with(valid_ui)).unwrap();
        let project = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        let ui = project
            .manifest()
            .unwrap()
            .entry
            .as_ref()
            .unwrap()
            .ui
            .as_ref()
            .unwrap();
        assert_eq!(ui.profile, ProjectUiProfile::ArenaKoreanV1);
        assert_eq!(ui.font.package, "korean-game-ui");
        assert!(!tmp.path().join(LOCK).exists());
        let invalid = [
            "null".to_owned(),
            "{}".to_owned(),
            valid_ui.replace("arena-korean-v1", "arena-korean-v2"),
            valid_ui.replace("korean-game-ui", "../font"),
            valid_ui.replace("OrreryKoreanUI.otf", "../font.otf"),
            valid_ui.replace("OrreryKoreanUI.otf", "/font.otf"),
            valid_ui.replace("OrreryKoreanUI.otf", ""),
            valid_ui.replace("\"font\":", "\"digest\":\"bad\",\"font\":"),
            valid_ui.replace("\"package\":", "\"version\":\"1.0.0\",\"package\":"),
            valid_ui.replace(
                "\"profile\":",
                "\"profile\":\"arena-korean-v1\",\"profile\":",
            ),
            valid_ui.replace("\"asset\":", "\"asset\":\"font.otf\",\"asset\":"),
            valid_ui.replace(
                "{\"package\":\"korean-game-ui\",\"asset\":\"OrreryKoreanUI.otf\"}",
                "null",
            ),
        ];
        for ui in invalid {
            fs::write(&path, with(&ui)).unwrap();
            assert!(
                Project::open(tmp.path(), Runtime::content_only()).is_err(),
                "accepted {ui}"
            );
            assert!(!tmp.path().join(LOCK).exists());
        }
        fs::write(
            &path,
            with(valid_ui).replace("\"ui\":", "\"ui\":null,\"ui\":"),
        )
        .unwrap();
        assert!(Project::open(tmp.path(), Runtime::content_only()).is_err());
    }

    #[test]
    fn canonical_paths_check_root_and_each_existing_component() {
        let tmp = fixture_dir();
        let root = fs::canonicalize(tmp.path()).unwrap();
        // On Windows this is the verbatim path returned by Project::open.
        no_links(&root).unwrap();
        let volume_root = root.ancestors().last().unwrap();
        no_links(volume_root).unwrap();
        let nested = root.join("nested");
        safe_mkdir(&nested).unwrap();
        write_sync(&nested.join("asset.txt"), b"checked").unwrap();
        no_links(&nested.join("asset.txt")).unwrap();
        assert!(no_links(&nested.join("missing")).is_err());
        // Appending text preserves ParentDir even for verbatim Windows paths;
        // PathBuf::push would normalize it away before no_links sees it.
        let mut traversal = nested.as_os_str().to_os_string();
        traversal.push(format!("{}..", std::path::MAIN_SEPARATOR));
        assert!(no_links(Path::new(&traversal))
            .unwrap_err()
            .to_string()
            .contains("parent traversal"));
    }

    #[test]
    fn sha256_uses_canonical_lowercase_hex() {
        assert_eq!(
            hash(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hash(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
    fn source(root: &Path, name: &str, dependencies: &[(&str, &str)]) -> PathBuf {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        let manifest = Manifest {
            schema: 1,
            name: name.into(),
            version: "1.0.0".into(),
            engine: "^0.0.1".into(),
            capabilities: BTreeSet::new(),
            dependencies: dependencies
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            files: ["asset.txt".into()].into(),
        };
        fs::write(path.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        fs::write(path.join("asset.txt"), b"original").unwrap();
        path
    }
    fn edit(path: &Path, f: impl FnOnce(&mut Manifest)) {
        let mut m: Manifest = json(&path.join(MANIFEST)).unwrap();
        f(&mut m);
        fs::write(path.join(MANIFEST), serde_json::to_vec(&m).unwrap()).unwrap();
    }
    #[test]
    fn tilemap_declaration_and_all_lock_writers_fail_closed() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "tile-art", &[]);
        let root = tmp.path().join("project");
        fs::create_dir(&root).unwrap();
        let stale = Project::open(&root, Runtime::content_only()).unwrap();
        let lock = stale.install(std::slice::from_ref(&src)).unwrap();
        let original_lock = fs::read(root.join(LOCK)).unwrap();
        let declaration = br#"{"schema":2,"engine":"*","entry":{"game":"arena","scene":"a.yaml","tilemap":"a.tiles.json"}}"#;
        fs::write(root.join("orr.project.json"), declaration).unwrap();
        assert!(stale.remove("tile-art").unwrap_err().to_string().contains("manifest changed"));
        let project = Project::open(&root, Runtime::content_only()).unwrap();
        for result in [
            project.install(std::slice::from_ref(&src)),
            project.remove("tile-art"),
            project.remove_checked("tile-art", &lock, &lock, || Ok(())),
            project.install_checked(std::slice::from_ref(&src), &lock, &lock, || Ok(())),
            project.restore_cached("tile-art", &lock.packages["tile-art"].digest),
        ] {
            assert!(result.unwrap_err().to_string().contains("tilemap projects"));
            assert_eq!(fs::read(root.join(LOCK)).unwrap(), original_lock);
        }
        for value in ["null", "\"a.yaml\"", "\".orr/map.json\"", "\"nested/map.json\"", "\"orr.project.json\""] {
            let text = format!(r#"{{"schema":2,"engine":"*","entry":{{"game":"arena","scene":"a.yaml","tilemap":{value}}}}}"#);
            fs::write(root.join("orr.project.json"), text).unwrap();
            assert!(Project::open(&root, Runtime::content_only()).is_err());
        }
    }

    #[test]
    fn tilemap_added_inside_checked_callback_cannot_publish() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "tile-art", &[]);
        let root = tmp.path().join("project");
        fs::create_dir(&root).unwrap();
        let project = Project::open(&root, Runtime::content_only()).unwrap();
        let preview = project.preview_install(std::slice::from_ref(&src)).unwrap();
        let result = project.install_checked(&[src], &preview.previous, &preview.candidate, || {
            fs::write(root.join("orr.project.json"), br#"{"schema":2,"engine":"*","entry":{"game":"arena","scene":"a.yaml","tilemap":"a.tiles.json"}}"#).map_err(|e| e.to_string())
        });
        assert!(result.unwrap_err().to_string().contains("manifest changed"));
        assert!(!root.join(LOCK).exists());
    }

    #[test]
    fn install_load_remove_reinstall_identity_and_source_isolation() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let project_root = tmp.path().join("game");
        fs::create_dir(&project_root).unwrap();
        let p = Project::open(&project_root, Runtime::content_only()).unwrap();
        let first = p.install(std::slice::from_ref(&src)).unwrap();
        let lock_bytes = fs::read(project_root.join(LOCK)).unwrap();
        p.install(std::slice::from_ref(&src)).unwrap();
        assert_eq!(lock_bytes, fs::read(project_root.join(LOCK)).unwrap());
        fs::write(src.join("asset.txt"), b"changed").unwrap();
        assert_eq!(p.read_asset("art", "asset.txt").unwrap(), b"original");
        assert!(p.install(std::slice::from_ref(&src)).is_err());
        assert_eq!(lock_bytes, fs::read(project_root.join(LOCK)).unwrap());
        p.remove("art").unwrap();
        assert!(p
            .read_asset("art", "asset.txt")
            .unwrap_err()
            .to_string()
            .contains("missing package"));
        fs::write(src.join("asset.txt"), b"original").unwrap();
        assert_eq!(first, p.install(&[src]).unwrap());
        p.verify().unwrap();
    }
    #[test]
    fn dependency_conflict_cycle_and_failure_preserve_lock() {
        let tmp = fixture_dir();
        let a = source(tmp.path(), "a", &[("b", "1.0.0")]);
        let b = source(tmp.path(), "b", &[]);
        let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        assert!(p.install(std::slice::from_ref(&a)).is_err());
        assert!(!tmp.path().join(LOCK).exists());
        let good = p.install(&[a.clone(), b.clone()]).unwrap();
        let b_only = p.remove("a").unwrap();
        assert_eq!(b_only.packages.len(), 1);
        p.install(std::slice::from_ref(&a)).unwrap();
        let old = fs::read(tmp.path().join(LOCK)).unwrap();
        edit(&a, |m| {
            m.version = "2.0.0".into();
            m.dependencies.insert("b".into(), "2.0.0".into());
        });
        assert!(p.install(std::slice::from_ref(&a)).is_err());
        assert_eq!(old, fs::read(tmp.path().join(LOCK)).unwrap());
        edit(&a, |m| {
            m.dependencies.insert("b".into(), "1.0.0".into());
        });
        edit(&b, |m| {
            m.version = "2.0.0".into();
            m.dependencies.insert("a".into(), "2.0.0".into());
        });
        edit(&a, |m| {
            m.dependencies.insert("b".into(), "2.0.0".into());
        });
        assert!(p
            .install(&[a, b])
            .unwrap_err()
            .to_string()
            .contains("cycle"));
        assert_eq!(good, p.verify().unwrap());
    }
    #[test]
    fn candidate_dependencies_are_transitive_and_pruned() {
        let tmp = fixture_dir();
        let a = source(tmp.path(), "a", &[("b", "1.0.0")]);
        let b = source(tmp.path(), "b", &[]);
        let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        let lock = p.install_with_dependencies(&[a], &[b]).unwrap();
        assert_eq!(lock.direct.len(), 1);
        assert!(lock.direct.contains_key("a"));
        assert_eq!(lock.packages.len(), 2);
        assert!(p.remove("b").is_err());
        let object = p.object(&lock.packages["b"]);
        assert!(p.remove("a").unwrap().packages.is_empty());
        assert!(object.exists());
    }
    #[test]
    fn host_capability_inventory_is_required_for_asset_reads() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        edit(&src, |m| {
            m.capabilities.insert("sprite".into());
        });
        let tool =
            Project::open_for_install(tmp.path(), Runtime::content_only().engine_version).unwrap();
        tool.install(&[src]).unwrap();
        assert!(tool.read_asset("art", "asset.txt").is_err());
        let host = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        assert!(host
            .read_asset("art", "asset.txt")
            .unwrap_err()
            .to_string()
            .contains("compiled capability"));
        let mut runtime = Runtime::content_only();
        runtime.capabilities.insert("sprite".into());
        assert_eq!(
            Project::open(tmp.path(), runtime)
                .unwrap()
                .read_asset("art", "asset.txt")
                .unwrap(),
            b"original"
        );
    }
    #[test]
    fn tamper_and_writer_failure_preserve_authority() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        let lock = p.install(std::slice::from_ref(&src)).unwrap();
        let old = fs::read(tmp.path().join(LOCK)).unwrap();
        fs::write(tmp.path().join(".orr/packages/writer.lock"), b"stale").unwrap();
        assert!(p.remove("art").is_err());
        fs::remove_file(tmp.path().join(".orr/packages/writer.lock")).unwrap();
        fs::write(
            p.object(&lock.packages["art"]).join("asset.txt"),
            b"tampered",
        )
        .unwrap();
        assert!(p.verify().is_err());
        assert!(p.read_asset("art", "asset.txt").is_err());
        assert!(p.install(&[src]).is_err());
        assert_eq!(old, fs::read(tmp.path().join(LOCK)).unwrap());
    }
    #[test]
    fn reject_nonportable_colliding_and_hook_manifests() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        for path in [
            "../escape",
            "/absolute",
            "a\\b",
            "C:drive",
            "CON.png",
            "a/../b",
            "a//b",
            "a.",
            "a/./b",
        ] {
            assert!(portable(path).is_err(), "{path}");
        }
        edit(&src, |m| {
            m.files.insert("ASSET.txt".into());
        });
        assert!(inspect(&src, &Runtime::content_only()).is_err());
        edit(&src, |m| {
            m.files = ["a".into(), "a/b".into()].into();
        });
        assert!(inspect(&src, &Runtime::content_only()).is_err());
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(src.join(MANIFEST)).unwrap()).unwrap();
        value["hooks"] = serde_json::json!({"install":"echo unsafe"});
        fs::write(src.join(MANIFEST), serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(inspect(&src, &Runtime::content_only()).is_err());
    }
    #[test]
    fn digest_ignores_json_layout_and_source_location() {
        let tmp = fixture_dir();
        let a = source(tmp.path(), "art", &[]);
        let first = inspect(&a, &Runtime::content_only()).unwrap();
        let m: Manifest = json(&a.join(MANIFEST)).unwrap();
        fs::write(a.join(MANIFEST), serde_json::to_vec_pretty(&m).unwrap()).unwrap();
        assert_eq!(first, inspect(&a, &Runtime::content_only()).unwrap());
        let moved = tmp.path().join("moved");
        fs::rename(&a, &moved).unwrap();
        assert_eq!(first, inspect(moved, &Runtime::content_only()).unwrap());
    }
    #[test]
    fn exact_versions_and_engine_rejected_before_mutation() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        edit(&src, |m| {
            m.dependencies.insert("other".into(), "^1.0".into());
        });
        assert!(p.install(std::slice::from_ref(&src)).is_err());
        edit(&src, |m| {
            m.dependencies.clear();
            m.engine = ">=99".into();
        });
        assert!(p.install(&[src]).is_err());
        assert!(!tmp.path().join(LOCK).exists());
    }
    #[test]
    fn staged_object_and_lock_publish_failures_preserve_active_state() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        let old = p.install(std::slice::from_ref(&src)).unwrap();
        let original = fs::read(tmp.path().join(LOCK)).unwrap();
        edit(&src, |m| m.version = "2.0.0".into());
        for point in ["object-stage", "lock-publish"] {
            FAILURE_POINT.with(|current| current.set(point));
            assert!(p
                .install(std::slice::from_ref(&src))
                .unwrap_err()
                .to_string()
                .contains("injected failure"));
            assert_eq!(original, fs::read(tmp.path().join(LOCK)).unwrap());
            assert_eq!(old, p.verify().unwrap());
            assert!(!tmp.path().join(".orr/packages/writer.lock").exists());
        }
        p.install(&[src]).unwrap();
    }
    #[test]
    fn checked_install_requires_both_exact_locks_and_keeps_callback_failures_atomic() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        let old = p.install(std::slice::from_ref(&src)).unwrap();
        let bytes = fs::read(tmp.path().join(LOCK)).unwrap();
        edit(&src, |m| m.version = "2.0.0".into());
        let candidate = inspect(&src, &Runtime::content_only()).unwrap();
        let mut approved = old.clone();
        approved.direct.insert("art".into(), "2.0.0".into());
        approved.packages.insert("art".into(), candidate);
        assert!(p.install_checked(std::slice::from_ref(&src), &Lock::default(), &approved, || panic!("stale callback")).is_err());
        assert!(p.install_checked(std::slice::from_ref(&src), &old, &old, || panic!("unapproved callback")).is_err());
        let failure = p.install_checked(std::slice::from_ref(&src), &old, &approved, || {
            assert_eq!(p.verify().unwrap(), old);
            assert!(p.object(&approved.packages["art"]).exists());
            assert!(p.writer().is_err());
            Err("document changed".into())
        }).unwrap_err();
        assert!(failure.to_string().contains("document changed"));
        assert_eq!(fs::read(tmp.path().join(LOCK)).unwrap(), bytes);
        assert_eq!(p.verify().unwrap(), old);
        assert_eq!(p.install_checked(&[src], &old, &approved, || Ok(())).unwrap(), approved);
    }
    #[test]
    fn checked_install_injected_failures_keep_old_lock() {
        for point in ["object-stage", "lock-publish"] {
            let tmp = fixture_dir();
            let src = source(tmp.path(), "art", &[]);
            let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
            let old = p.install(std::slice::from_ref(&src)).unwrap();
            let bytes = fs::read(tmp.path().join(LOCK)).unwrap();
            edit(&src, |m| m.version = "2.0.0".into());
            let mut approved = old.clone();
            approved.direct.insert("art".into(), "2.0.0".into());
            approved.packages.insert("art".into(), inspect(&src, &Runtime::content_only()).unwrap());
            FAILURE_POINT.with(|current| current.set(point));
            assert!(p.install_checked(&[src], &old, &approved, || Ok(())).unwrap_err().to_string().contains("injected failure"));
            assert_eq!(fs::read(tmp.path().join(LOCK)).unwrap(), bytes);
            assert_eq!(p.verify().unwrap(), old);
        }
    }
    #[test]
    fn competing_writer_cannot_modify_authority() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        p.install(std::slice::from_ref(&src)).unwrap();
        let old = fs::read(tmp.path().join(LOCK)).unwrap();
        let guard = p.writer().unwrap();
        let competitor = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        assert!(competitor.install(&[src]).is_err());
        assert!(competitor.remove("art").is_err());
        assert_eq!(old, fs::read(tmp.path().join(LOCK)).unwrap());
        drop(guard);
        competitor.remove("art").unwrap();
    }
    #[test]
    fn forged_lock_digest_file_map_and_unreachable_package_are_rejected() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let extra = source(tmp.path(), "unused", &[]);
        let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        let old = p.install(&[src]).unwrap();
        let mut changed = old.clone();
        changed.packages.get_mut("art").unwrap().digest = "0".repeat(64);
        assert!(p.validate_lock(&changed).is_err());
        let mut changed = old.clone();
        changed.packages.get_mut("art").unwrap().files.clear();
        assert!(p.validate_lock(&changed).is_err());
        let mut changed = old.clone();
        changed.packages.insert(
            "unused".into(),
            inspect(extra, &Runtime::content_only()).unwrap(),
        );
        assert!(p
            .validate_lock(&changed)
            .unwrap_err()
            .to_string()
            .contains("unreachable"));
        assert_eq!(old, p.verify().unwrap());
    }
    #[test]
    fn bounds_reject_before_large_reads_and_graph_walks() {
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let runtime = Runtime::content_only();
        let mut m: Manifest = json(&src.join(MANIFEST)).unwrap();
        m.files = (0..=MAX_FILES).map(|i| format!("f{i}")).collect();
        assert!(validate_manifest(&m, &runtime, true).is_err());
        assert!(portable(&"a".repeat(101)).is_err());
        assert!(portable(&["abcdefghij"; 17].join("/")).is_err());
        assert!(portable(&["a".repeat(100), "b".repeat(100), "c".repeat(39)].join("/")).is_err());
        assert!(portable(&["a".repeat(100), "b".repeat(100), "c".repeat(38)].join("/")).is_ok());
        fs::OpenOptions::new()
            .write(true)
            .open(src.join("asset.txt"))
            .unwrap()
            .set_len(MAX_FILE + 1)
            .unwrap();
        assert!(inspect(&src, &runtime).is_err());
        fs::OpenOptions::new()
            .write(true)
            .open(src.join(MANIFEST))
            .unwrap()
            .set_len(MAX_JSON + 1)
            .unwrap();
        assert!(inspect(&src, &runtime).is_err());
        let mut packages = BTreeMap::new();
        for i in 0..=MAX_PACKAGES {
            let name = format!("p{i}");
            let manifest = Manifest {
                schema: 1,
                name: name.clone(),
                version: "1.0.0".into(),
                engine: "*".into(),
                capabilities: BTreeSet::new(),
                files: BTreeSet::new(),
                dependencies: if i < MAX_PACKAGES {
                    [(format!("p{}", i + 1), "1.0.0".into())].into()
                } else {
                    BTreeMap::new()
                },
            };
            packages.insert(
                name,
                LockedPackage {
                    manifest,
                    digest: String::new(),
                    files: BTreeMap::new(),
                },
            );
        }
        assert!(resolve(&[("p0".into(), "1.0.0".into())].into(), &packages).is_err());
        assert_eq!(
            resolve(&[("p1".into(), "1.0.0".into())].into(), &packages)
                .unwrap()
                .len(),
            MAX_PACKAGES
        );
    }
    #[cfg(unix)]
    #[test]
    fn ancestor_links_and_reserved_manifest_subtrees_are_rejected() {
        use std::os::unix::fs::symlink;
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let alias = tmp.path().join("alias");
        symlink(&src, &alias).unwrap();
        assert!(inspect(alias, &Runtime::content_only()).is_err());
        edit(&src, |m| {
            m.files = ["orr.package.json/asset".into()].into();
        });
        assert!(inspect(&src, &Runtime::content_only())
            .unwrap_err()
            .to_string()
            .contains("reserved"));
        let project = tmp.path().join("game");
        fs::create_dir(&project).unwrap();
        symlink(tmp.path(), project.join(".orr")).unwrap();
        let p = Project::open(project, Runtime::content_only()).unwrap();
        assert!(p
            .install(&[src])
            .unwrap_err()
            .to_string()
            .contains("symlink"));
    }
    #[cfg(unix)]
    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "wall-clock timeout only for isolated CLI/file-system regression test"
    )]
    fn fifo_inputs_fail_without_blocking() {
        use std::{
            process::Command,
            thread,
            time::{Duration, Instant},
        };
        const CHILD_ROOT: &str = "ORR_PACKAGE_FIFO_TEST_ROOT";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = PathBuf::from(root);
            let p = Project::open(&root, Runtime::content_only()).unwrap();
            for name in ["fifo-asset", "fifo-manifest"] {
                let err = p.install(&[root.join(name)]).unwrap_err();
                assert!(err.to_string().contains("regular file"), "{err}");
                assert!(!root.join(".orr/packages/writer.lock").exists());
                assert!(!root.join(LOCK).exists());
            }
            return;
        }
        let tmp = fixture_dir();
        for (name, file) in [("fifo-asset", "asset.txt"), ("fifo-manifest", MANIFEST)] {
            let path = source(tmp.path(), name, &[]).join(file);
            fs::remove_file(&path).unwrap();
            assert!(Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success());
        }
        // A regression must fail rather than hang the entire test process. Only
        // the child touches FIFO reads, and the parent kills/reaps it on timeout.
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::fifo_inputs_fail_without_blocking",
                "--nocapture",
            ])
            .env(CHILD_ROOT, tmp.path())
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
                panic!("FIFO input blocked package validation");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    #[cfg(unix)]
    #[test]
    fn symlinks_at_source_object_and_lock_are_rejected() {
        use std::os::unix::fs::symlink;
        let tmp = fixture_dir();
        let src = source(tmp.path(), "art", &[]);
        let p = Project::open(tmp.path(), Runtime::content_only()).unwrap();
        let lock = p.install(std::slice::from_ref(&src)).unwrap();
        fs::remove_file(src.join("asset.txt")).unwrap();
        symlink("../orr.packages.lock.json", src.join("asset.txt")).unwrap();
        assert!(inspect(&src, &Runtime::content_only()).is_err());
        let asset = p.object(&lock.packages["art"]).join("asset.txt");
        fs::remove_file(&asset).unwrap();
        symlink(tmp.path().join(LOCK), asset).unwrap();
        assert!(p.read_asset("art", "asset.txt").is_err());
        let locked = tmp.path().join(LOCK);
        let saved = tmp.path().join("saved.json");
        fs::rename(&locked, &saved).unwrap();
        symlink(saved, locked).unwrap();
        assert!(p.list().is_err());
    }
    #[test]
    fn schema_three_requires_valid_explicit_collect_progress() {
        let valid = serde_json::json!({"schema":3,"engine":"*","entry":{"game":"collect-dodge-v1","scene":"level.yaml"},"progress":{"schema":1,"game_id":"12345678-1234-4234-8234-123456789abc","profile":"collect-dodge-highscore-v1"}});
        let runtime = Runtime::content_only();
        let manifest: ProjectManifest = serde_json::from_value(valid.clone()).unwrap();
        manifest.validate(&runtime).unwrap();
        for schema in [1, 2, 4] {
            let mut bad = valid.clone();
            bad["schema"] = schema.into();
            assert!(serde_json::from_value::<ProjectManifest>(bad)
                .unwrap()
                .validate(&runtime)
                .is_err());
        }
        let mut bad = valid.clone();
        bad.as_object_mut().unwrap().remove("progress");
        assert!(serde_json::from_value::<ProjectManifest>(bad)
            .unwrap()
            .validate(&runtime)
            .is_err());
        let mut bad = valid.clone();
        bad["entry"]["game"] = "arena".into();
        assert!(serde_json::from_value::<ProjectManifest>(bad)
            .unwrap()
            .validate(&runtime)
            .is_err());
        let mut bad = valid;
        bad["progress"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<ProjectManifest>(bad).is_err());
    }
    #[test]
    fn schema_four_room_checkpoint_is_closed_and_preserves_legacy_schemas() {
        let valid = serde_json::json!({
            "schema":4,"engine":"*",
            "entry":{"game":"room-escape-v1","scene":"room.yaml","models":"room.models.json","camera":"room.camera.json","ui":{"profile":"room-authored-v1","document":"room.ui.json","font":{"package":"font","asset":"font.otf"}}},
            "progress":{"schema":1,"game_id":"12345678-1234-4234-8234-123456789abc","profile":"room-key-checkpoint-v1"}
        });
        let runtime = Runtime::content_only();
        let accepted = |value: serde_json::Value| {
            serde_json::from_value::<ProjectManifest>(value)
                .is_ok_and(|manifest| manifest.validate(&runtime).is_ok())
        };
        assert!(accepted(valid.clone()));
        let mut no_ui = valid.clone();
        no_ui["entry"].as_object_mut().unwrap().remove("ui");
        assert!(!accepted(no_ui));
        for schema in [0, 1, 2, 3, 5, u32::MAX] {
            let mut bad = valid.clone();
            bad["schema"] = schema.into();
            assert!(!accepted(bad));
        }
        for game in ["arena", "collect-dodge-v1", "RoomEscapeV1", "unknown"] {
            let mut bad = valid.clone();
            bad["entry"]["game"] = game.into();
            assert!(!accepted(bad));
        }
        for (field, value) in [
            ("profile", serde_json::json!("collect-dodge-highscore-v1")),
            ("profile", serde_json::json!("room-key-checkpoint-v2")),
            ("schema", serde_json::json!(2)),
            ("game_id", serde_json::json!("00000000-0000-0000-0000-000000000000")),
            ("game_id", serde_json::json!("12345678-1234-5234-8234-123456789abc")),
            ("game_id", serde_json::json!("12345678-1234-4234-c234-123456789abc")),
            ("game_id", serde_json::json!("12345678-1234-4234-8234-123456789ABC")),
        ] {
            let mut bad = valid.clone();
            bad["progress"][field] = value;
            assert!(!accepted(bad));
        }
        for field in ["entry", "progress"] {
            let mut bad = valid.clone();
            bad.as_object_mut().unwrap().remove(field);
            assert!(!accepted(bad));
            let mut bad = valid.clone();
            bad[field] = serde_json::Value::Null;
            assert!(!accepted(bad));
            let duplicate = format!("{{\"{field}\":{},{}", valid[field], &valid.to_string()[1..]);
            assert!(serde_json::from_str::<ProjectManifest>(&duplicate).is_err());
        }
        let mut legacy = valid.clone();
        legacy["schema"] = 2.into();
        legacy.as_object_mut().unwrap().remove("progress");
        assert!(accepted(legacy));
        assert!(accepted(serde_json::json!({"schema":1,"engine":"*"})));
        let mut collect = valid;
        collect["schema"] = 3.into();
        collect["entry"] = serde_json::json!({"game":"collect-dodge-v1","scene":"level.yaml"});
        // Adding the Room enum variant must not widen schema 3.
        assert!(!accepted(collect.clone()));
        collect["progress"]["profile"] = "collect-dodge-highscore-v1".into();
        assert!(accepted(collect));
    }


    #[test]
    fn room_progress_closed_pair_preserves_presentation_and_collect_contract() {
        let room = serde_json::json!({"schema":3,"engine":"*","entry":{"game":"room-escape-v1","scene":"room.yaml","models":"models.json","camera":"camera.json","character":"character.json"},"progress":{"schema":1,"game_id":"12345678-1234-4234-8234-123456789abc","profile":"room-escape-clear-v1"}});
        let validate = |v: serde_json::Value| serde_json::from_value::<ProjectManifest>(v).unwrap().validate(&Runtime::content_only());
        validate(room.clone()).unwrap();
        let mut legacy = room.clone();
        legacy["schema"] = 2.into();
        legacy.as_object_mut().unwrap().remove("progress");
        validate(legacy).unwrap();
        {
            let profile = "collect-dodge-highscore-v1";
            let mut crossed = room.clone(); crossed["progress"]["profile"] = profile.into();
            assert!(validate(crossed).is_err());
        }
        let mut collect = room.clone();
        collect["entry"] = serde_json::json!({"game":"collect-dodge-v1","scene":"level.yaml"});
        assert!(validate(collect.clone()).is_err());
        collect["progress"]["profile"] = "collect-dodge-highscore-v1".into();
        validate(collect).unwrap();
        for schema in [1, 2, 4] { let mut bad = room.clone(); bad["schema"] = schema.into(); assert!(validate(bad).is_err()); }
        for field in ["models", "progress"] {
            let mut bad = room.clone();
            if field == "models" { bad["entry"].as_object_mut().unwrap().remove(field); }
            else { bad.as_object_mut().unwrap().remove(field); }
            assert!(validate(bad).is_err());
        }
        let mut aliased = room; aliased["entry"]["camera"] = "room.yaml".into();
        assert!(validate(aliased).is_err());
    }

    #[test]
    fn collect_audio_metadata_is_optional_closed_and_noncolliding() {
        let base = serde_json::json!({"schema":2,"engine":"*","entry":{
            "game":"collect-dodge-v1","scene":"scene.yaml","audio":"collect.audio.json"
        }});
        let accepted = |value: serde_json::Value| {
            serde_json::from_value::<ProjectManifest>(value)
                .is_ok_and(|manifest| manifest.validate(&Runtime::content_only()).is_ok())
        };
        assert!(accepted(base.clone()));
        let mut missing = base.clone(); missing["entry"].as_object_mut().unwrap().remove("audio");
        assert!(accepted(missing));
        for audio in ["scene.yaml", "SCENE.YAML", "orr.project.json", "orr.packages.lock.json",
            "../audio.json", "sub/audio.json", ".audio.json", "NUL", ""] {
            let mut bad = base.clone(); bad["entry"]["audio"] = audio.into(); assert!(!accepted(bad), "{audio}");
        }
        for game in ["arena", "room-escape-v1", "terrain-point-route-3d-v1"] {
            let mut bad = base.clone(); bad["entry"]["game"] = game.into(); assert!(!accepted(bad));
        }
        for path_field in ["sprites", "models", "camera"] {
            let mut bad = base.clone(); bad["entry"][path_field] = "COLLECT.AUDIO.JSON".into(); assert!(!accepted(bad));
        }
        let mut bad = base.clone(); bad["entry"]["ui"] = serde_json::json!({
            "profile":"collect-authored-v1", "document":"COLLECT.AUDIO.JSON",
            "font":{"package":"font", "asset":"font.otf"}
        }); assert!(!accepted(bad));
        let mut null = base.clone(); null["entry"]["audio"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<ProjectManifest>(null).is_err());
        let duplicate = r#"{"schema":2,"engine":"*","entry":{"game":"collect-dodge-v1","scene":"scene.yaml","audio":"audio.json","audio":"audio.json"}}"#;
        assert!(serde_json::from_str::<ProjectManifest>(duplicate).is_err());
        let mut progress = base;
        progress["schema"] = 3.into();
        progress["progress"] = serde_json::json!({"schema":1,"game_id":"12345678-1234-4234-8234-123456789abc","profile":"collect-dodge-highscore-v1"});
        assert!(accepted(progress));
    }

    #[test]
    fn bounded_project_file_reads_cannot_bypass_install_or_package_capabilities() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        fs::write(temp.path().join("view.json"), b"{}").unwrap();
        let installer = Project::open_for_install(temp.path(), Runtime::content_only().engine_version).unwrap();
        assert!(installer.read_file_bounded("view.json", 4096).is_err());
        let host = Project::open(temp.path(), Runtime::content_only()).unwrap();
        assert_eq!(host.read_file_bounded("view.json", 4096).unwrap(), b"{}");
        for path in [".orr/packages/objects/example/file", ".ORR/packages/file"] {
            fs::create_dir_all(temp.path().join(path).parent().unwrap()).unwrap();
            fs::write(temp.path().join(path), b"private package bytes").unwrap();
            assert!(host.read_file_bounded(path, 4096).unwrap_err().to_string().contains("checked package asset admission"));
        }
    }

}

#[cfg(all(feature = "animation-authoring", any(target_os = "linux", windows)))]
pub mod animated_sequence_package;

#[cfg(feature = "sprite-authoring")]
pub mod sprite_package;

#[cfg(any(all(any(feature = "coop-audio-load", feature = "model-authoring", feature = "audio-authoring", feature = "deployment-authoring", feature = "bootstrap-authoring", feature = "coop-web-authoring"), target_os = "linux"), all(any(feature = "model-authoring", feature = "coop-web-authoring", feature = "audio-authoring", feature = "deployment-authoring"), windows)))]
mod authoring_io;
#[cfg(all(feature = "audio-authoring", any(target_os = "linux", windows)))]
pub mod coop_audio_bank;

#[cfg(all(feature = "deployment-authoring", any(target_os = "linux", windows)))]
pub mod deployment_manifest;

#[cfg(all(feature = "bootstrap-authoring", target_os = "linux"))]
pub mod user_game_bootstrap;

#[cfg(all(feature = "coop-web-authoring", any(target_os = "linux", windows)))]
pub mod coop_web_authoring;

#[cfg(feature = "coop-audio-admission")]
mod strict_json;
#[cfg(feature = "coop-audio-admission")]
pub mod coop_audio_admission;
