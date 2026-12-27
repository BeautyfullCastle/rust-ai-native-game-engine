//! Bounded original parser for an explicit glTF 2.0/GLB subset. This is not a
//! general glTF implementation. Unknown schema fields/extensions fail closed.
//! Indexed or sequential non-indexed triangles, f32 POSITION/NORMAL and optional unused UV0, node TRS/affine matrices, PNG,
//! opaque diffuse base-color materials. No network or ambient filesystem reads.
use crate::*;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, Cursor, Read},
    path::Path,
};
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_RESOURCES: usize = 256;
const MAX_ACCESSORS: usize = MAX_RESOURCES * 4;
/// Exporters write an accessor and a view for every track of every clip: about three per
/// joint and clip. The JSON, file and animation key budgets bound the work behind them.
const MAX_ANIMATED_ACCESSORS: usize = 16 * 1024;

pub mod common;
pub mod geometry;
#[cfg(feature = "import-jpeg")]
mod jpeg;
mod notes;
mod sanitize;
pub use notes::{ImportNote, Item, MaterialMap, Owner};

// Names/extras are non-semantic exporter metadata. All other unknown fields
// (including unsupported extensions, sparse accessors and skin data) reject.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Document {
    pub(crate) asset: Asset,
    #[serde(default)]
    pub(crate) extensions_used: Vec<String>,
    #[serde(default)]
    pub(crate) extensions_required: Vec<String>,
    #[serde(default)]
    pub(crate) buffers: Vec<Buffer>,
    #[serde(default)]
    pub(crate) buffer_views: Vec<View>,
    #[serde(default)]
    pub(crate) accessors: Vec<Accessor>,
    #[serde(default)]
    pub(crate) images: Vec<ImageDef>,
    #[serde(default)]
    pub(crate) textures: Vec<Texture>,
    #[serde(default)]
    pub(crate) samplers: Vec<Sampler>,
    #[serde(default)]
    pub(crate) materials: Vec<MaterialDef>,
    #[serde(default)]
    pub(crate) meshes: Vec<Mesh>,
    #[serde(default)]
    pub(crate) nodes: Vec<Node>,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) skins: Option<Vec<SkinDef>>,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) animations: Option<Vec<ClipDef>>,
    pub(crate) scenes: Vec<Scene>,
    pub(crate) scene: Option<usize>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Asset {
    pub(crate) version: String,
    pub(crate) min_version: Option<String>,
    #[serde(rename = "generator")]
    pub(crate) _generator: Option<String>,
    #[serde(rename = "copyright")]
    pub(crate) _copyright: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Buffer {
    pub(crate) byte_length: usize,
    pub(crate) uri: Option<String>,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct View {
    pub(crate) buffer: usize,
    #[serde(default)]
    pub(crate) byte_offset: usize,
    pub(crate) byte_length: usize,
    pub(crate) byte_stride: Option<usize>,
    pub(crate) target: Option<u32>,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Accessor {
    /// Absent only on a sparse accessor, whose base values are then zero.
    pub(crate) buffer_view: Option<usize>,
    #[serde(default)]
    pub(crate) byte_offset: usize,
    pub(crate) component_type: u32,
    pub(crate) count: usize,
    #[serde(rename = "type")]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) normalized: bool,
    pub(crate) min: Option<Vec<f32>>,
    pub(crate) max: Option<Vec<f32>>,
    pub(crate) sparse: Option<SparseDef>,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
/// glTF `accessor.sparse`: `count` elements replace the base values at `indices`.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SparseDef {
    pub(crate) count: usize,
    pub(crate) indices: SparseIndices,
    pub(crate) values: SparseValues,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SparseIndices {
    pub(crate) buffer_view: usize,
    #[serde(default)]
    pub(crate) byte_offset: usize,
    pub(crate) component_type: u32,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SparseValues {
    pub(crate) buffer_view: usize,
    #[serde(default)]
    pub(crate) byte_offset: usize,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ImageDef {
    pub(crate) uri: Option<String>,
    pub(crate) buffer_view: Option<usize>,
    pub(crate) mime_type: Option<String>,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Texture {
    pub(crate) source: usize,
    pub(crate) sampler: Option<usize>,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Sampler {
    pub(crate) mag_filter: Option<u32>,
    pub(crate) min_filter: Option<u32>,
    pub(crate) wrap_s: Option<u32>,
    pub(crate) wrap_t: Option<u32>,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MaterialDef {
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) pbr_metallic_roughness: Option<Pbr>,
    pub(crate) alpha_mode: Option<String>,
    #[serde(default)]
    pub(crate) double_sided: bool,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Pbr {
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) base_color_texture: Option<TextureInfo>,
    pub(crate) base_color_factor: Option<[f32; 4]>,
    pub(crate) metallic_factor: Option<f32>,
    pub(crate) roughness_factor: Option<f32>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TextureInfo {
    pub(crate) index: usize,
    #[serde(default)]
    pub(crate) tex_coord: u32,
    #[serde(default, deserialize_with = "present_texture_extensions")]
    extensions: Option<TextureExtensions>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
const TEXTURE_TRANSFORM: &str = "KHR_texture_transform";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextureExtensions {
    #[serde(rename = "KHR_texture_transform", deserialize_with = "map_value")]
    transform: TextureTransform,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TextureTransform {
    #[serde(default)]
    offset: [f32; 2],
    #[serde(default)]
    rotation: f32,
    #[serde(default = "unit_texture_scale")]
    scale: [f32; 2],
    #[serde(default, deserialize_with = "present_value")]
    tex_coord: Option<u32>,
}

fn unit_texture_scale() -> [f32; 2] {
    [1.0; 2]
}

// serde's derived structs also accept positional arrays. Extension descriptors
// are glTF objects, so both nested boundaries explicitly require maps.
fn map_value<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    struct Map<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Map<T> {
        type Value = T;
        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a texture extension object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    deserializer.deserialize_map(Map(std::marker::PhantomData))
}

fn present_texture_extensions<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<TextureExtensions>, D::Error> {
    map_value(deserializer).map(Some)
}

impl TextureInfo {
    fn effective_tex_coord(&self) -> u32 {
        self.extensions
            .as_ref()
            .and_then(|e| e.transform.tex_coord)
            .unwrap_or(self.tex_coord)
    }

    fn transformed_uv(&self, uv: [f32; 2]) -> Result<[f32; 2], Error> {
        let valid = |v: [f32; 2]| v.iter().all(|x| x.is_finite() && x.abs() <= 65536.0);
        // Check the source too: a zero scale must not hide invalid source data.
        if !valid(uv) {
            return Err(invalid("invalid source texture UV"));
        }
        let Some(extension) = &self.extensions else {
            return Ok(uv);
        };
        let t = &extension.transform;
        if t.offset == [0.0; 2] && t.rotation == 0.0 && t.scale == [1.0; 2] {
            return Ok(uv); // Preserve identity coordinates, including signed zero.
        }
        let scaled = [uv[0] * t.scale[0], uv[1] * t.scale[1]];
        let (s, c) = t.rotation.sin_cos();
        let result = [
            t.offset[0] + c * scaled[0] - s * scaled[1],
            t.offset[1] + s * scaled[0] + c * scaled[1],
        ];
        if !valid(result) {
            return Err(invalid("invalid transformed texture UV"));
        }
        Ok(result)
    }
}

/// Apply the same admitted base-color UV policy to static/skeletal source
/// validation and emitted vertices, without changing poses or texture bytes.
pub(crate) fn primitive_uv(
    doc: &Document,
    primitive: &PrimitiveDef,
    source_uv: [f32; 2],
) -> Result<[f32; 2], Error> {
    let texture = diffuse_pbr(&doc.materials[material_index(doc, primitive)?])?
        .base_color_texture
        .as_ref();
    match texture {
        Some(texture) => texture.transformed_uv(source_uv),
        None => Ok(source_uv),
    }
}

fn validate_texture_extensions(doc: &Document) -> Result<(), Error> {
    let used: BTreeSet<_> = doc.extensions_used.iter().collect();
    let required: BTreeSet<_> = doc.extensions_required.iter().collect();
    if used.len() != doc.extensions_used.len()
        || required.len() != doc.extensions_required.len()
        || used.iter().any(|name| name.as_str() != TEXTURE_TRANSFORM)
        || required.iter().any(|name| !used.contains(name))
    {
        return Err(invalid("unsupported or inconsistent glTF extensions"));
    }
    for material in &doc.materials {
        let Some(info) = material
            .pbr_metallic_roughness
            .as_ref()
            .and_then(|pbr| pbr.base_color_texture.as_ref())
        else {
            continue;
        };
        if let Some(extension) = &info.extensions {
            if !doc
                .extensions_used
                .iter()
                .any(|name| name == TEXTURE_TRANSFORM)
            {
                return Err(invalid("texture transform requires a declared import"));
            }
            let t = &extension.transform;
            if !t
                .offset
                .iter()
                .chain(&t.scale)
                .chain(std::iter::once(&t.rotation))
                .all(|x| x.is_finite())
            {
                return Err(invalid("nonfinite texture transform"));
            }
        }
        if info.effective_tex_coord() != 0 {
            return Err(invalid("only effective TEXCOORD_0 is supported"));
        }
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Mesh {
    pub(crate) primitives: Vec<PrimitiveDef>,
    /// Default morph target weights; only animated models read them.
    #[serde(default)]
    pub(crate) weights: Option<Vec<f32>>,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PrimitiveDef {
    pub(crate) attributes: BTreeMap<String, usize>,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) indices: Option<usize>,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) material: Option<usize>,
    pub(crate) mode: Option<u32>,
    /// Morph targets; only animated models accept them.
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) targets: Option<Vec<BTreeMap<String, usize>>>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[cfg(feature = "animation")]
impl PrimitiveDef {
    /// The morph targets, empty when there are none.
    pub(crate) fn morph_targets(&self) -> &[BTreeMap<String, usize>] {
        self.targets.as_deref().unwrap_or_default()
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Node {
    pub(crate) mesh: Option<usize>,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) skin: Option<usize>,
    #[serde(default)]
    pub(crate) children: Vec<usize>,
    pub(crate) matrix: Option<[f32; 16]>,
    pub(crate) translation: Option<[f32; 3]>,
    pub(crate) rotation: Option<[f32; 4]>,
    pub(crate) scale: Option<[f32; 3]>,
    /// Morph target weights of this node's mesh, over the mesh's own.
    #[serde(default)]
    pub(crate) weights: Option<Vec<f32>>,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Scene {
    pub(crate) nodes: Vec<usize>,
    #[serde(rename = "name")]
    pub(crate) _name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(not(feature = "animation"), allow(dead_code))]
pub(crate) struct SkinDef {
    pub(crate) joints: Vec<usize>,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) inverse_bind_matrices: Option<usize>,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) skeleton: Option<usize>,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(not(feature = "animation"), allow(dead_code))]
pub(crate) struct ClipDef {
    pub(crate) samplers: Vec<AnimationSampler>,
    pub(crate) channels: Vec<ChannelDef>,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) name: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(not(feature = "animation"), allow(dead_code))]
pub(crate) struct AnimationSampler {
    pub(crate) input: usize,
    pub(crate) output: usize,
    #[serde(default, deserialize_with = "present_value")]
    pub(crate) interpolation: Option<String>,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(not(feature = "animation"), allow(dead_code))]
pub(crate) struct ChannelDef {
    pub(crate) sampler: usize,
    pub(crate) target: ChannelTarget,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(not(feature = "animation"), allow(dead_code))]
pub(crate) struct ChannelTarget {
    pub(crate) node: usize,
    pub(crate) path: String,
    #[serde(default, rename = "extras")]
    pub(crate) _extras: Option<serde_json::Value>,
}

// An absent declaration differs from an explicitly present value for static
// import. Explicit null is not a valid glTF property and must not erase it.
fn present_value<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// The normalized package-relative `asset_id` remains stable across reimport.
/// Canonical containment also rejects symlinks escaping the immutable snapshot.
pub fn import_path(root: &Path, asset_id: &str) -> Result<StaticModel, Error> {
    import_path_with(root, asset_id, |id, bytes, resolve| {
        import_with_resolver(id, bytes, resolve)
    })
}

pub(crate) fn import_path_with<T>(
    root: &Path,
    asset_id: &str,
    importer: impl FnOnce(
        &str,
        &[u8],
        &mut dyn FnMut(&str) -> Result<Vec<u8>, Error>,
    ) -> Result<T, Error>,
) -> Result<T, Error> {
    valid_path(asset_id)?;
    let root = root.canonicalize().map_err(|e| invalid(e.to_string()))?;
    let source_path = root.join(asset_id);
    let read = |path: &Path| -> Result<Vec<u8>, Error> {
        let path = path.canonicalize().map_err(|e| invalid(e.to_string()))?;
        if !path.starts_with(&root) {
            return Err(invalid("asset dependency escapes package root"));
        }
        // Check BEFORE open: opening a FIFO could block before File::metadata.
        // The caller supplies an immutable snapshot; retain the handle check too.
        let meta = std::fs::metadata(&path).map_err(|e| invalid(e.to_string()))?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES as u64 {
            return Err(invalid("invalid dependency file/size"));
        }
        let file = File::open(path).map_err(|e| invalid(e.to_string()))?;
        let meta = file.metadata().map_err(|e| invalid(e.to_string()))?;
        if !meta.is_file() || meta.len() > MAX_FILE_BYTES as u64 {
            return Err(invalid("invalid dependency file/size"));
        }
        let mut data = Vec::new();
        file.take((MAX_FILE_BYTES + 1) as u64)
            .read_to_end(&mut data)
            .map_err(|e| invalid(e.to_string()))?;
        if data.len() > MAX_FILE_BYTES {
            return Err(invalid("dependency exceeds byte budget"));
        }
        Ok(data)
    };
    let bytes = read(&source_path)?;
    let base = source_path
        .parent()
        .ok_or_else(|| invalid("missing asset parent"))?;
    importer(asset_id, &bytes, &mut |uri| read(&base.join(uri)))
}

/// Resolver receives only normalized relative URIs, once per URI. It must enforce
/// package containment and bounded reads. Returned bytes are checked/charged again.
/// Embedded GLB and data-URI resources never invoke the resolver.
pub(crate) struct Loaded {
    pub(crate) doc: Document,
    pub(crate) buffers: Vec<Vec<u8>>,
    pub(crate) dependencies: Vec<Dependency>,
    pub(crate) materials: Vec<Material>,
    pub(crate) images: Vec<Image>,
    pub(crate) image_notes: Vec<ImportNote>,
}

/// Both importers use this strict schema/resource reader; the static entrypoint
/// explicitly rejects every animation/skin declaration before resolving data.
pub(crate) fn load_resources(
    asset_id: &str,
    bytes: &[u8],
    resolver: impl FnMut(&str) -> Result<Vec<u8>, Error>,
    animated: bool,
) -> Result<Loaded, Error> {
    load_document(asset_id, bytes, resolver, animated, |json| {
        let document = serde_json::from_slice(json).map_err(|e| invalid(format!("glTF subset: {e}")))?;
        Ok((document, None))
    })
}

/// [`load_resources`] with a caller-provided JSON reader, under the same byte budgets.
/// A reader that admits JPEG images also returns the source entry of every image.
fn load_document(
    asset_id: &str,
    bytes: &[u8],
    mut resolver: impl FnMut(&str) -> Result<Vec<u8>, Error>,
    animated: bool,
    parse: impl FnOnce(&[u8]) -> Result<(Document, Option<Vec<Item>>), Error>,
) -> Result<Loaded, Error> {
    valid_path(asset_id)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(invalid("source exceeds byte budget"));
    }
    let (json, blob) = split_source(bytes)?;
    if json.len() > MAX_JSON_BYTES {
        return Err(invalid("glTF JSON exceeds byte budget"));
    }
    let (mut doc, jpeg_labels) = parse(json)?;
    if !animated
        && (doc.accessors.iter().any(|a| a.sparse.is_some())
            || doc.skins.is_some()
            || doc.animations.is_some()
            || doc.nodes.iter().any(|node| node.skin.is_some() || node.weights.is_some())
            || doc.meshes.iter().any(|mesh| mesh.weights.is_some() || mesh.primitives.iter().any(|p| p.targets.is_some())))
    {
        return Err(invalid("static importer does not support skins/animations/morph targets/sparse accessors"));
    }
    if doc.asset.version != "2.0" || doc.asset.min_version.as_deref().is_some_and(|s| s != "2.0") {
        return Err(invalid("unsupported glTF version/extensions"));
    }
    let max_accessors = if animated { MAX_ANIMATED_ACCESSORS } else { MAX_ACCESSORS };
    for (what, count, max) in [
        ("glTF node", doc.nodes.len(), MAX_NODES),
        ("glTF image", doc.images.len(), MAX_IMAGES),
        ("glTF material", doc.materials.len(), MAX_MATERIALS),
        ("glTF buffer", doc.buffers.len(), MAX_RESOURCES),
        ("glTF buffer view", doc.buffer_views.len(), max_accessors),
        ("glTF accessor", doc.accessors.len(), max_accessors),
        ("glTF mesh", doc.meshes.len(), MAX_PRIMITIVES),
        ("glTF texture", doc.textures.len(), MAX_MATERIALS),
        ("glTF sampler", doc.samplers.len(), MAX_MATERIALS),
        ("glTF scene", doc.scenes.len(), MAX_NODES),
    ] {
        at_most(what, count, max)?;
    }
    if doc.scenes.is_empty() {
        return Err(invalid("glTF has no scene"));
    }
    // Admit the entire document before any caller-provided resource resolver.
    validate_texture_extensions(&doc)?;
    #[cfg(feature = "animation")]
    if animated {
        crate::animation_import::validate_document_limits(&doc)?;
    }
    let mut dependencies = BTreeMap::from([("$source".to_owned(), digest(bytes))]);
    let mut cache: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total_bytes = bytes.len();
    let mut resolve = |uri: &str| -> Result<Vec<u8>, Error> {
        if let Some(encoded) = uri.strip_prefix("data:") {
            let (kind, payload) = encoded
                .split_once(',')
                .ok_or_else(|| invalid("invalid data URI"))?;
            if !matches!(
                kind,
                "application/octet-stream;base64"
                    | "application/gltf-buffer;base64"
                    | "image/png;base64"
            ) && !(jpeg_labels.is_some() && kind == "image/jpeg;base64")
            {
                return Err(invalid("unsupported data URI MIME/encoding"));
            }
            if payload.len() > MAX_FILE_BYTES {
                return Err(invalid("data URI budget exceeded"));
            }
            // Charge conservative decoded bound BEFORE decoding/allocation.
            let bound = payload.len() / 4 * 3;
            if total_bytes.saturating_add(bound) > MAX_FILE_BYTES {
                return Err(invalid("data URI aggregate budget exceeded"));
            }
            let data = base64::engine::general_purpose::STANDARD
                .decode(payload)
                .map_err(|e| invalid(e.to_string()))?;
            charge(&mut total_bytes, data.len())?;
            return Ok(data);
        }
        valid_path(uri)?;
        if uri == "$source" {
            return Err(invalid("reserved dependency URI"));
        }
        if let Some(data) = cache.get(uri) {
            charge(&mut total_bytes, data.len())?;
            return Ok(data.clone());
        }
        if cache.len() >= MAX_RESOURCES - 1 {
            return Err(invalid("dependency count exceeded"));
        }
        let data = resolver(uri)?;
        charge(&mut total_bytes, data.len())?;
        dependencies.insert(uri.to_owned(), digest(&data));
        cache.insert(uri.to_owned(), data.clone());
        Ok(data)
    };
    let mut buffers = Vec::new();
    for (i, b) in doc.buffers.iter().enumerate() {
        if b.byte_length == 0 || b.byte_length > MAX_FILE_BYTES {
            return Err(invalid("invalid buffer byteLength"));
        }
        let data = match &b.uri {
            Some(uri) => resolve(uri)?,
            None if i == 0 => blob
                .ok_or_else(|| invalid("missing GLB BIN chunk"))?
                .to_vec(),
            None => return Err(invalid("only GLB buffer zero may omit URI")),
        };
        let pad = if b.uri.is_none() { 3 } else { 0 };
        if data.len() < b.byte_length || data.len() > b.byte_length.saturating_add(pad) {
            return Err(invalid("buffer byteLength mismatch"));
        }
        buffers.push(data);
    }
    for v in &doc.buffer_views {
        let b = at(&doc.buffers, v.buffer, "buffer")?;
        let end = v
            .byte_offset
            .checked_add(v.byte_length)
            .ok_or_else(|| invalid("view overflow"))?;
        if v.byte_length == 0
            || end > b.byte_length
            || v.byte_stride
                .is_some_and(|s| !(4..=252).contains(&s) || s % 4 != 0)
            || v.target.is_some_and(|t| t != 34962 && t != 34963)
        {
            return Err(invalid("invalid buffer view range/stride/target"));
        }
    }
    let mut accessor_validation_bytes = 0usize;
    for a in &doc.accessors {
        if a.buffer_view.is_none() && a.sparse.is_none() {
            return Err(invalid("accessor without bufferView must be sparse"));
        }
        let (component, elements) = a.layout()?;
        let size = component * elements;
        let Some(view_index) = a.buffer_view else {
            if a.count == 0 || a.count > MAX_INDICES || a.byte_offset != 0 {
                return Err(invalid("accessor count/stride/type/alignment"));
            }
            continue;
        };
        let v = at(&doc.buffer_views, view_index, "buffer view")?;
        let stride = v.byte_stride.unwrap_or(size);
        let offset = v
            .byte_offset
            .checked_add(a.byte_offset)
            .ok_or_else(|| invalid("accessor offset overflow"))?;
        if a.count == 0
            || a.count > MAX_INDICES
            || stride < size
            || (!animated
                && ((a.normalized && !normalized_uv(a))
                    || matches!(a.kind.as_str(), "VEC4" | "MAT4")))
            || (a.normalized && !matches!(a.component_type, 5121 | 5123))
            || (a.kind == "MAT4" && a.component_type != 5126)
            || stride % component != 0
            || a.byte_offset % component != 0
            || offset % component != 0
        {
            return Err(invalid("accessor count/stride/type/alignment"));
        }
        let end = (a.count - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(size))
            .and_then(|n| n.checked_add(a.byte_offset))
            .ok_or_else(|| invalid("accessor range overflow"))?;
        if end > v.byte_length {
            return Err(invalid("accessor outside buffer view"));
        }
        for bound in [&a.min, &a.max].into_iter().flatten() {
            if bound.len() != elements || !bound.iter().all(|v| v.is_finite()) {
                return Err(invalid("invalid accessor bounds"));
            }
        }
        if animated && a.component_type == 5126 {
            // Include orphan accessor values without permitting repeated
            // overlapping views to turn a small source into unbounded work.
            accessor_validation_bytes = accessor_validation_bytes
                .checked_add(
                    a.count
                        .checked_mul(size)
                        .ok_or_else(|| invalid("accessor scan byte overflow"))?,
                )
                .ok_or_else(|| invalid("accessor scan byte overflow"))?;
            if accessor_validation_bytes > MAX_FILE_BYTES {
                return Err(invalid("accessor value validation byte budget exceeded"));
            }
            for i in 0..a.count {
                for component in a.bytes(&doc, &buffers, i).chunks_exact(4) {
                    if !f32::from_le_bytes(component.try_into().expect("validated f32 component"))
                        .is_finite()
                    {
                        return Err(invalid("nonfinite f32 accessor value"));
                    }
                }
            }
        }
    }
    resolve_sparse(&mut doc, &mut buffers, &mut accessor_validation_bytes)?;
    let mut images = Vec::new();
    let mut decoded = 0usize;
    // Only the JPEG decoder adds to it.
    #[cfg_attr(not(feature = "import-jpeg"), allow(unused_mut))]
    let mut image_notes = Vec::new();
    for (index, image) in doc.images.iter().enumerate() {
        let declared = image.mime_type.as_deref();
        if declared.is_some_and(|m| m != "image/png" && !(jpeg_labels.is_some() && m == "image/jpeg")) {
            return Err(invalid("only PNG supported"));
        }
        let data = match (&image.uri, image.buffer_view) {
            (Some(uri), None) => resolve(uri)?,
            (None, Some(i)) if declared.is_some() => {
                let v = at(&doc.buffer_views, i, "image view")?;
                if v.byte_stride.is_some() || v.target.is_some() {
                    return Err(invalid("image view must not be vertex/index data"));
                }
                buffers[v.buffer][v.byte_offset..v.byte_offset + v.byte_length].to_vec()
            }
            _ => return Err(invalid("image requires exactly URI or PNG bufferView")),
        };
        let remaining = MAX_DECODED_BYTES - decoded;
        let image = match jpeg_labels.as_ref().and_then(|labels| labels.get(index)) {
            #[cfg(feature = "import-jpeg")]
            Some(label) if declared == Some("image/jpeg") || declared.is_none() && data.starts_with(&jpeg::SIGNATURE) => {
                jpeg::decode(&data, remaining, label, &mut image_notes)?
            }
            _ => decode_png(&data, remaining)?,
        };
        decoded += image.rgba8.len();
        images.push(image);
    }
    for t in &doc.textures {
        at(&images, t.source, "texture image")?;
        if let Some(i) = t.sampler {
            at(&doc.samplers, i, "sampler")?;
        }
    }
    // Every authored texture reference was checked against authored images above.
    // The fallback must never turn an invalid source index into a valid reference.
    let mut materials = Vec::new();
    let mut white_image = None;
    for m in &doc.materials {
        let p = diffuse_pbr(m)?;
        if m.alpha_mode.as_deref().unwrap_or("OPAQUE") != "OPAQUE"
            || m.double_sided
            || p.base_color_texture
                .as_ref()
                .is_some_and(|t| t.effective_tex_coord() != 0)
        {
            return Err(invalid(
                "requires opaque single-sided diffuse material, UV0",
            ));
        }
        let Some(texture) = &p.base_color_texture else {
            let image = match white_image {
                Some(index) => index,
                None => {
                    if images.len() >= MAX_IMAGES || decoded > MAX_DECODED_BYTES - 4 {
                        return Err(invalid(
                            "factor-only white image exceeds image/decoded budget",
                        ));
                    }
                    let index = images.len() as u32;
                    images.push(Image {
                        width: 1,
                        height: 1,
                        rgba8: vec![255; 4],
                    });
                    decoded += 4;
                    white_image = Some(index);
                    index
                }
            };
            materials.push(Material {
                base_color: p.base_color_factor.unwrap_or([1.0; 4]),
                image,
                linear_filter: false,
                wrap_s: Wrap::Clamp,
                wrap_t: Wrap::Clamp,
                scalar: None,
            });
            continue;
        };
        let t = at(&doc.textures, texture.index, "base color texture")?;
        let default = Sampler::default();
        let s = match t.sampler {
            Some(i) => at(&doc.samplers, i, "sampler")?,
            None => &default,
        };
        let min = s.min_filter.unwrap_or(9729);
        let mag = s.mag_filter.unwrap_or(min);
        if !matches!(min, 9728 | 9729) || mag != min {
            return Err(invalid(
                "only matching nearest/linear non-mip filters supported",
            ));
        }
        let wrap = |n| match n {
            33071 => Ok(Wrap::Clamp),
            10497 => Ok(Wrap::Repeat),
            33648 => Ok(Wrap::Mirror),
            _ => Err(invalid("invalid wrap mode")),
        };
        materials.push(Material {
            base_color: p.base_color_factor.unwrap_or([1.0; 4]),
            image: t.source as u32,
            linear_filter: min == 9729,
            wrap_s: wrap(s.wrap_s.unwrap_or(10497))?,
            wrap_t: wrap(s.wrap_t.unwrap_or(10497))?,
            scalar: None,
        });
    }
    Ok(Loaded {
        doc,
        buffers,
        materials,
        images,
        image_notes,
        dependencies: dependencies
            .into_iter()
            .map(|(uri, sha256)| Dependency { uri, sha256 })
            .collect(),
    })
}

pub fn import_with_resolver(
    asset_id: &str,
    bytes: &[u8],
    resolver: impl FnMut(&str) -> Result<Vec<u8>, Error>,
) -> Result<StaticModel, Error> {
    build_static(asset_id, load_resources(asset_id, bytes, resolver, false)?)
}

fn build_static(asset_id: &str, loaded: Loaded) -> Result<StaticModel, Error> {
    let Loaded {
        doc,
        buffers,
        dependencies,
        materials,
        images,
        ..
    } = loaded;
    // Validate every source mesh before allocating any decoded geometry.
    let mut primitive_count = 0usize;
    let mut normalized_uv_count = 0usize;
    for mesh in &doc.meshes {
        primitive_count += mesh.primitives.len();
        if mesh.primitives.is_empty() || primitive_count > MAX_PRIMITIVES {
            return Err(invalid("primitive budget exceeded"));
        }
        for p in &mesh.primitives {
            validate_primitive(&doc, p)?;
            if let Some(a) = p
                .attributes
                .get("TEXCOORD_0")
                .map(|&index| &doc.accessors[index])
                .filter(|a| normalized_uv(a))
            {
                normalized_uv_count = normalized_uv_count
                    .checked_add(a.count)
                    .ok_or_else(|| invalid("normalized UV source vertex budget overflow"))?;
                if normalized_uv_count > MAX_VERTICES {
                    return Err(invalid("normalized UV source vertex budget exceeded"));
                }
                // New integer UVs are validated even on unused meshes. Keep
                // the legacy float whole-source admission contract unchanged.
                for vertex in 0..a.count {
                    primitive_uv(&doc, p, decode_uv(a, &doc, &buffers, vertex))?;
                }
            }
        }
    }
    let (_, locals) = node_graph(&doc)?;
    let scene = at(&doc.scenes, doc.scene.unwrap_or(0), "default scene")?;
    let mut builder = Builder {
        doc: &doc,
        buffers: &buffers,
        locals: &locals,
        asset_id,
        primitives: Vec::new(),
        vertices: 0,
        indices: 0,
    };
    for &i in &scene.nodes {
        builder.visit(i, IDENTITY, 0)?;
    }
    if builder.primitives.is_empty() {
        return Err(invalid("no mesh in the default scene"));
    }
    StaticModel::new(ModelSource {
        format: "orr_static_model".into(),
        version: 1,
        asset_id: asset_id.into(),
        dependencies,
        primitives: builder.primitives,
        materials,
        images,
    })
}
type NodeGraph = (Vec<u32>, Vec<[[f32; 4]; 4]>);

/// Checks the node tree and scene roots; returns each node's parent count and local matrix.
fn node_graph(doc: &Document) -> Result<NodeGraph, Error> {
    let mut parents = vec![0u32; doc.nodes.len()];
    let mut locals = Vec::new();
    for n in &doc.nodes {
        if let Some(i) = n.mesh {
            at(&doc.meshes, i, "node mesh")?;
        }
        for &c in &n.children {
            let count = parents
                .get_mut(c)
                .ok_or_else(|| invalid("child index out of range"))?;
            *count += 1;
            if *count > 1 {
                return Err(invalid("duplicate child/multiple parents"));
            }
        }
        locals.push(n.transform()?);
    }
    fn check(i: usize, doc: &Document, state: &mut [u8], depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH {
            return Err(invalid("node depth exceeded"));
        }
        if state[i] == 1 {
            return Err(invalid("node cycle"));
        }
        if state[i] == 2 {
            return Ok(());
        }
        state[i] = 1;
        for &c in &doc.nodes[i].children {
            check(c, doc, state, depth + 1)?;
        }
        state[i] = 2;
        Ok(())
    }
    let mut state = vec![0u8; doc.nodes.len()];
    // Start at graph roots so previously memoized descendants cannot hide an
    // over-deep unused tree whose node indices happen to be reverse-ordered.
    for (i, &count) in parents.iter().enumerate() {
        if count == 0 {
            check(i, doc, &mut state, 0)?;
        }
    }
    for i in 0..doc.nodes.len() {
        check(i, doc, &mut state, 0)?;
    }
    for scene in &doc.scenes {
        let mut roots = BTreeSet::new();
        for &i in &scene.nodes {
            if *at(&parents, i, "scene root")? != 0 || !roots.insert(i) {
                return Err(invalid("invalid/duplicate scene root"));
            }
        }
    }
    Ok((parents, locals))
}
pub(crate) fn at<'a, T>(items: &'a [T], i: usize, label: &str) -> Result<&'a T, Error> {
    items
        .get(i)
        .ok_or_else(|| invalid(format!("{label} index out of range")))
}
/// Replaces every sparse accessor by a dense one in a new buffer, so readers
/// need no sparse case. Sparse values are f32; indices are strictly
/// increasing and below the accessor count, as glTF 2.0 requires.
fn resolve_sparse(doc: &mut Document, buffers: &mut Vec<Vec<u8>>, scan_bytes: &mut usize) -> Result<(), Error> {
    for index in 0..doc.accessors.len() {
        let Some(sparse) = doc.accessors[index].sparse.clone() else { continue };
        let a = &doc.accessors[index];
        let (component, elements) = a.layout()?;
        let size = component * elements;
        let bad = |what: &str| invalid(format!("invalid sparse accessor: {what}"));
        if a.component_type != 5126 || a.normalized {
            return Err(bad("values must be f32"));
        }
        if sparse.count == 0 || sparse.count > a.count {
            return Err(bad("count must be 1 to the accessor count"));
        }
        let dense_len = a.count.checked_mul(size).ok_or_else(|| bad("size overflow"))?;
        *scan_bytes = scan_bytes.checked_add(dense_len).filter(|n| *n <= MAX_FILE_BYTES).ok_or_else(|| invalid("accessor value validation byte budget exceeded"))?;
        let index_size = match sparse.indices.component_type {
            5121 => 1,
            5123 => 2,
            5125 => 4,
            _ => return Err(bad("index type must be unsigned byte, short or int")),
        };
        let iv = at(&doc.buffer_views, sparse.indices.buffer_view, "sparse index view")?;
        let vv = at(&doc.buffer_views, sparse.values.buffer_view, "sparse value view")?;
        if iv.byte_stride.is_some() || iv.target.is_some() || vv.byte_stride.is_some() || vv.target.is_some() {
            return Err(bad("index and value views cannot have a stride or target"));
        }
        let index_end = sparse.count.checked_mul(index_size).and_then(|n| n.checked_add(sparse.indices.byte_offset));
        let value_end = sparse.count.checked_mul(size).and_then(|n| n.checked_add(sparse.values.byte_offset));
        if index_end.is_none_or(|e| e > iv.byte_length)
            || value_end.is_none_or(|e| e > vv.byte_length)
            || (iv.byte_offset + sparse.indices.byte_offset) % index_size != 0
            || (vv.byte_offset + sparse.values.byte_offset) % component != 0
        {
            return Err(bad("index or value range or alignment"));
        }
        let mut dense = vec![0u8; dense_len];
        if a.buffer_view.is_some() {
            for i in 0..a.count {
                dense[i * size..(i + 1) * size].copy_from_slice(a.bytes(doc, buffers, i));
            }
        }
        let index_bytes = &buffers[iv.buffer][iv.byte_offset + sparse.indices.byte_offset..];
        let value_bytes = &buffers[vv.buffer][vv.byte_offset + sparse.values.byte_offset..];
        let mut previous = None;
        for k in 0..sparse.count {
            let raw = &index_bytes[k * index_size..(k + 1) * index_size];
            let target = raw.iter().rev().fold(0usize, |acc, b| (acc << 8) | *b as usize);
            if target >= a.count || previous.is_some_and(|p| target <= p) {
                return Err(bad("indices must be strictly increasing and below the accessor count"));
            }
            previous = Some(target);
            let value = &value_bytes[k * size..(k + 1) * size];
            if value.chunks_exact(4).any(|c| !f32::from_le_bytes(c.try_into().expect("f32 component")).is_finite()) {
                return Err(invalid("nonfinite f32 accessor value"));
            }
            dense[target * size..(target + 1) * size].copy_from_slice(value);
        }
        let accessor = &mut doc.accessors[index];
        accessor.sparse = None;
        accessor.byte_offset = 0;
        accessor.buffer_view = Some(doc.buffer_views.len());
        doc.buffer_views.push(View { buffer: buffers.len(), byte_offset: 0, byte_length: dense_len, byte_stride: None, target: None, _name: None, _extras: None });
        buffers.push(dense);
    }
    Ok(())
}

impl Accessor {
    /// The view that holds the values. Every sparse accessor has one after loading.
    pub(crate) fn view_index(&self) -> usize {
        self.buffer_view.expect("accessor values resolved at load")
    }
    pub(crate) fn layout(&self) -> Result<(usize, usize), Error> {
        let c = match self.component_type {
            5121 => 1,
            5123 => 2,
            5125 | 5126 => 4,
            _ => return Err(invalid("unsupported accessor component type")),
        };
        let n = match self.kind.as_str() {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            _ => return Err(invalid("unsupported accessor dimensions")),
        };
        Ok((c, n))
    }
    pub(crate) fn bytes<'a>(&self, doc: &Document, buffers: &'a [Vec<u8>], i: usize) -> &'a [u8] {
        let v = &doc.buffer_views[self.view_index()];
        let (c, n) = self.layout().expect("validated accessor");
        let start = v.byte_offset + self.byte_offset + i * v.byte_stride.unwrap_or(c * n);
        &buffers[v.buffer][start..start + c * n]
    }
    pub(crate) fn floats<const N: usize>(
        &self,
        doc: &Document,
        buffers: &[Vec<u8>],
        i: usize,
    ) -> [f32; N] {
        let b = self.bytes(doc, buffers, i);
        std::array::from_fn(|n| {
            f32::from_le_bytes(b[n * 4..n * 4 + 4].try_into().expect("validated f32"))
        })
    }
}
/// The only normalized accessor form newly admitted by the static importer.
fn normalized_uv(a: &Accessor) -> bool {
    a.kind == "VEC2" && a.normalized && matches!(a.component_type, 5121 | 5123)
}

pub(crate) fn validate_uv(doc: &Document, a: &Accessor) -> Result<(), Error> {
    let view = &doc.buffer_views[a.view_index()];
    if a.kind != "VEC2"
        || !((a.component_type == 5126 && !a.normalized) || normalized_uv(a))
        || view.target.is_some_and(|target| target != 34962)
    {
        return Err(invalid(
            "UV attribute must be f32 or normalized unsigned u8/u16 VEC2",
        ));
    }
    if normalized_uv(a) {
        let (component, elements) = a.layout()?;
        // glTF vertex offsets/strides are four-byte aligned relative to the
        // view; the combined offset retains the existing component alignment.
        if a.byte_offset % 4 != 0 || view.byte_stride.unwrap_or(component * elements) % 4 != 0 {
            return Err(invalid(
                "normalized UV vertex offset/stride alignment mismatch",
            ));
        }
    }
    Ok(())
}

/// Called only after shared bounds and primitive type/count admission.
pub(crate) fn decode_uv(
    a: &Accessor,
    doc: &Document,
    buffers: &[Vec<u8>],
    vertex: usize,
) -> [f32; 2] {
    match a.component_type {
        5121 => {
            let bytes = a.bytes(doc, buffers, vertex);
            [f32::from(bytes[0]) / 255.0, f32::from(bytes[1]) / 255.0]
        }
        5123 => {
            let bytes = a.bytes(doc, buffers, vertex);
            std::array::from_fn(|channel| {
                f32::from(u16::from_le_bytes([
                    bytes[channel * 2],
                    bytes[channel * 2 + 1],
                ])) / 65535.0
            })
        }
        _ => a.floats(doc, buffers, vertex),
    }
}

fn diffuse_pbr(material: &MaterialDef) -> Result<&Pbr, Error> {
    let pbr = material.pbr_metallic_roughness.as_ref().ok_or_else(|| {
        invalid("default glTF PBR material has metallic=1; importer requires explicit metallic=0 and roughness=1")
    })?;
    if pbr.metallic_factor.unwrap_or(1.0) != 0.0 || pbr.roughness_factor.unwrap_or(1.0) != 1.0 {
        return Err(invalid(
            "diffuse importer requires explicit metallic=0 and roughness=1; omitted metallic defaults to 1",
        ));
    }
    Ok(pbr)
}

pub(crate) fn material_index(doc: &Document, primitive: &PrimitiveDef) -> Result<usize, Error> {
    let index = primitive.material.ok_or_else(|| {
        invalid("absent glTF material defaults to metallic=1; importer requires an explicit diffuse material")
    })?;
    at(&doc.materials, index, "primitive material")?;
    Ok(index)
}

pub(crate) fn requires_uv(doc: &Document, primitive: &PrimitiveDef) -> Result<bool, Error> {
    let material = &doc.materials[material_index(doc, primitive)?];
    Ok(diffuse_pbr(material)?.base_color_texture.is_some())
}

fn validate_primitive(doc: &Document, p: &PrimitiveDef) -> Result<(), Error> {
    let has_uv = p.attributes.contains_key("TEXCOORD_0");
    if p.mode.unwrap_or(4) != 4
        || p.attributes.len() != 2 + usize::from(has_uv)
        || !["POSITION", "NORMAL"]
            .iter()
            .all(|s| p.attributes.contains_key(*s))
        || (requires_uv(doc, p)? && !has_uv)
    {
        return Err(invalid(
            "requires TRIANGLES with POSITION/NORMAL and only optional TEXCOORD_0 (required for textured materials)",
        ));
    }
    material_index(doc, p)?;
    let pos = at(&doc.accessors, p.attributes["POSITION"], "POSITION")?;
    if pos.count > MAX_VERTICES {
        return Err(invalid("vertex count exceeds budget"));
    }
    for (name, kind) in [
        ("POSITION", "VEC3"),
        ("NORMAL", "VEC3"),
        ("TEXCOORD_0", "VEC2"),
    ] {
        let Some(&index) = p.attributes.get(name) else {
            continue;
        };
        let a = at(&doc.accessors, index, name)?;
        let view = &doc.buffer_views[a.view_index()];
        if name == "TEXCOORD_0" {
            validate_uv(doc, a)?;
        }
        if (name != "TEXCOORD_0" && a.component_type != 5126)
            || a.kind != kind
            || a.count != pos.count
            || view.target.is_some_and(|v| v != 34962)
        {
            return Err(invalid("f32 vertex attribute count/type/target mismatch"));
        }
    }
    if pos.min.as_ref().is_none_or(|v| v.len() != 3)
        || pos.max.as_ref().is_none_or(|v| v.len() != 3)
    {
        return Err(invalid("POSITION bounds required"));
    }
    let Some(index) = p.indices else {
        return validate_sequential_count(pos.count);
    };
    let idx = at(&doc.accessors, index, "indices")?;
    let view = &doc.buffer_views[idx.view_index()];
    if idx.kind != "SCALAR"
        || !matches!(idx.component_type, 5121 | 5123 | 5125)
        || idx.count % 3 != 0
        || view.byte_stride.is_some()
        || view.target.is_some_and(|v| v != 34963)
    {
        return Err(invalid("invalid triangle indices"));
    }
    Ok(())
}
// Called only after the POSITION accessor and primitive topology are admitted.
// Missing indices mean consecutive vertices, not welding/deduplication.
pub(crate) fn validate_sequential_count(count: usize) -> Result<(), Error> {
    if count == 0 || count % 3 != 0 || count > MAX_VERTICES || count > MAX_INDICES {
        return Err(invalid("invalid non-indexed TRIANGLES vertex count"));
    }
    Ok(())
}

pub(crate) fn primitive_index_count(doc: &Document, p: &PrimitiveDef) -> usize {
    p.indices.map_or_else(
        || doc.accessors[p.attributes["POSITION"]].count,
        |index| doc.accessors[index].count,
    )
}

// No allocation; callers first validate descriptors and account for the effective
// index count in their existing source/expanded budgets.
pub(crate) fn primitive_index(
    doc: &Document,
    buffers: &[Vec<u8>],
    p: &PrimitiveDef,
    offset: usize,
) -> u32 {
    let Some(index) = p.indices else {
        return u32::try_from(offset).expect("validated bounded vertex count");
    };
    let accessor = &doc.accessors[index];
    let bytes = accessor.bytes(doc, buffers, offset);
    match accessor.component_type {
        5121 => u32::from(bytes[0]),
        5123 => u32::from(u16::from_le_bytes(bytes.try_into().expect("u16 index"))),
        _ => u32::from_le_bytes(bytes.try_into().expect("u32 index")),
    }
}

/// POSITION bounds (when declared) and index range of a primitive that the geometry reader admits.
fn validate_values(doc: &Document, buffers: &[Vec<u8>], p: &PrimitiveDef) -> Result<(), Error> {
    let pos = &doc.accessors[p.attributes["POSITION"]];
    for v in 0..pos.count {
        let position = pos.floats::<3>(doc, buffers, v);
        let outside = |bound: &Option<Vec<f32>>, wrong: fn(f32, f32) -> bool| {
            bound.as_ref().is_some_and(|bound| (0..3).any(|a| wrong(position[a], bound[a])))
        };
        if !position.iter().all(|x| x.is_finite())
            || outside(&pos.min, |x, min| x < min)
            || outside(&pos.max, |x, max| x > max)
        {
            return Err(invalid("invalid POSITION bounds/value"));
        }
    }
    for n in 0..primitive_index_count(doc, p) {
        if primitive_index(doc, buffers, p, n) as usize >= pos.count {
            return Err(invalid("index out of bounds"));
        }
    }
    Ok(())
}

struct Builder<'a> {
    doc: &'a Document,
    buffers: &'a [Vec<u8>],
    locals: &'a [[[f32; 4]; 4]],
    asset_id: &'a str,
    primitives: Vec<Primitive>,
    vertices: usize,
    indices: usize,
}
impl Builder<'_> {
    fn visit(&mut self, i: usize, parent: [[f32; 4]; 4], depth: usize) -> Result<(), Error> {
        if depth > MAX_DEPTH {
            return Err(invalid("node depth exceeded"));
        }
        let local = self.locals[i];
        let transform = std::array::from_fn(|c| {
            std::array::from_fn(|r| (0..4).map(|k| parent[k][r] * local[c][k]).sum())
        });
        normal_matrix(transform)?;
        let node = &self.doc.nodes[i];
        if let Some(mesh) = node.mesh {
            for (slot, p) in self.doc.meshes[mesh].primitives.iter().enumerate() {
                let pos = &self.doc.accessors[p.attributes["POSITION"]];
                let normal = &self.doc.accessors[p.attributes["NORMAL"]];
                let uv = p
                    .attributes
                    .get("TEXCOORD_0")
                    .map(|&index| &self.doc.accessors[index]);
                let texture = diffuse_pbr(&self.doc.materials[material_index(self.doc, p)?])?
                    .base_color_texture
                    .as_ref();
                let index_count = primitive_index_count(self.doc, p);
                self.vertices = self.vertices.saturating_add(pos.count);
                self.indices = self.indices.saturating_add(index_count);
                if self.vertices > MAX_VERTICES
                    || self.indices > MAX_INDICES
                    || self.primitives.len() >= MAX_PRIMITIVES
                {
                    return Err(invalid("expanded geometry budget exceeded"));
                }
                let min = pos.min.as_ref().expect("validated bounds");
                let max = pos.max.as_ref().expect("validated bounds");
                let mut vertices = Vec::with_capacity(pos.count);
                for v in 0..pos.count {
                    let position = pos.floats::<3>(self.doc, self.buffers, v);
                    if (0..3).any(|a| {
                        !position[a].is_finite()
                            || min[a] > max[a]
                            || position[a] < min[a]
                            || position[a] > max[a]
                    }) {
                        return Err(invalid("invalid POSITION bounds/value"));
                    }
                    vertices.push(Vertex {
                        position,
                        normal: normal.floats(self.doc, self.buffers, v),
                        uv: {
                            let source_uv =
                                uv.map_or([0.0; 2], |a| decode_uv(a, self.doc, self.buffers, v));
                            match texture {
                                Some(texture) => texture.transformed_uv(source_uv)?,
                                None => source_uv,
                            }
                        },
                    });
                }
                let mut indices = Vec::with_capacity(index_count);
                for n in 0..index_count {
                    let index = primitive_index(self.doc, self.buffers, p, n);
                    if index as usize >= pos.count {
                        return Err(invalid("index out of bounds"));
                    }
                    indices.push(index);
                }
                self.primitives.push(Primitive {
                    id: format!("{}#node={i}/mesh={mesh}/primitive={slot}", self.asset_id),
                    vertices,
                    indices,
                    material: material_index(self.doc, p)? as u32,
                    transform,
                });
            }
        }
        for &child in &node.children {
            self.visit(child, transform, depth + 1)?;
        }
        Ok(())
    }
}
impl Node {
    pub(crate) fn transform(&self) -> Result<[[f32; 4]; 4], Error> {
        let result = if let Some(m) = self.matrix {
            if self.translation.is_some() || self.rotation.is_some() || self.scale.is_some() {
                return Err(invalid("matrix and TRS are mutually exclusive"));
            }
            std::array::from_fn(|c| std::array::from_fn(|r| m[c * 4 + r]))
        } else {
            let [x, y, z, w] = self.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let norm = x * x + y * y + z * z + w * w;
            if !norm.is_finite() || (norm - 1.0).abs() > 1e-4 {
                return Err(invalid("node quaternion must be unit length"));
            }
            let s = self.scale.unwrap_or([1.0; 3]);
            let t = self.translation.unwrap_or([0.0; 3]);
            [
                [
                    (1.0 - 2.0 * (y * y + z * z)) * s[0],
                    2.0 * (x * y + z * w) * s[0],
                    2.0 * (x * z - y * w) * s[0],
                    0.0,
                ],
                [
                    2.0 * (x * y - z * w) * s[1],
                    (1.0 - 2.0 * (x * x + z * z)) * s[1],
                    2.0 * (y * z + x * w) * s[1],
                    0.0,
                ],
                [
                    2.0 * (x * z + y * w) * s[2],
                    2.0 * (y * z - x * w) * s[2],
                    (1.0 - 2.0 * (x * x + y * y)) * s[2],
                    0.0,
                ],
                [t[0], t[1], t[2], 1.0],
            ]
        };
        normal_matrix(result)?;
        Ok(result)
    }
}
fn split_source(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>), Error> {
    if !bytes.starts_with(b"glTF") {
        return Ok((bytes, None));
    }
    let u32_at = |offset: usize| -> Result<u32, Error> {
        Ok(u32::from_le_bytes(
            bytes
                .get(offset..offset + 4)
                .ok_or_else(|| invalid("truncated GLB header"))?
                .try_into()
                .expect("4 bytes"),
        ))
    };
    if u32_at(4)? != 2 || u32_at(8)? as usize != bytes.len() {
        return Err(invalid("GLB version/length mismatch"));
    }
    let mut offset = 12usize;
    let mut json = None;
    let mut bin = None;
    while offset < bytes.len() {
        let len = u32_at(offset)? as usize;
        let kind = u32_at(offset + 4)?;
        let start = offset
            .checked_add(8)
            .ok_or_else(|| invalid("GLB chunk overflow"))?;
        let end = start
            .checked_add(len)
            .ok_or_else(|| invalid("GLB chunk overflow"))?;
        let chunk = bytes
            .get(start..end)
            .ok_or_else(|| invalid("truncated GLB chunk"))?;
        if len % 4 != 0 {
            return Err(invalid("unaligned GLB chunk"));
        }
        match kind {
            0x4e4f534a if offset == 12 && json.is_none() => json = Some(chunk),
            0x004e4942 if json.is_some() && bin.is_none() => bin = Some(chunk),
            _ => return Err(invalid("unsupported/duplicate/out-of-order GLB chunk")),
        }
        offset = end;
    }
    Ok((json.ok_or_else(|| invalid("missing GLB JSON chunk"))?, bin))
}
fn charge(total: &mut usize, bytes: usize) -> Result<(), Error> {
    *total = total
        .checked_add(bytes)
        .ok_or_else(|| invalid("byte budget overflow"))?;
    if *total > MAX_FILE_BYTES {
        return Err(invalid("aggregate source byte budget exceeded"));
    }
    Ok(())
}
fn digest(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn decode_png(bytes: &[u8], remaining: usize) -> Result<Image, Error> {
    let mut decoder = png::Decoder::new(BufReader::new(Cursor::new(bytes)));
    decoder.set_limits(png::Limits {
        bytes: MAX_DECODED_BYTES,
    });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| invalid(format!("PNG: {e}")))?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width == 0
        || height == 0
        || width > MAX_IMAGE_EXTENT
        || height > MAX_IMAGE_EXTENT
        || reader.info().animation_control.is_some()
    {
        return Err(invalid("PNG extent or APNG unsupported"));
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| invalid("PNG size overflow"))?;
    let expected = pixels
        .checked_mul(4)
        .ok_or_else(|| invalid("PNG size overflow"))?;
    if expected > remaining {
        return Err(invalid("decoded image budget exceeded"));
    }
    let len = reader
        .output_buffer_size()
        .ok_or_else(|| invalid("PNG size overflow"))?;
    // Only widen the input contract for genuinely opaque, original RGB8 PNGs.
    // EXPAND/STRIP_16 and the existing RGBA output path remain unchanged.
    let opaque_rgb = reader.info().color_type == png::ColorType::Rgb
        && reader.info().bit_depth == png::BitDepth::Eight
        && reader.info().trns.is_none()
        && reader.output_color_type() == (png::ColorType::Rgb, png::BitDepth::Eight);
    let decoded_len = if opaque_rgb { pixels * 3 } else { expected };
    if len != decoded_len {
        return Err(invalid("PNG must decode to exact RGBA8 or opaque RGB8"));
    }
    // Reserve the final, budgeted size once; no second full-image allocation.
    let mut rgba8 = vec![0; expected];
    let info = reader
        .next_frame(&mut rgba8[..decoded_len])
        .map_err(|e| invalid(format!("PNG: {e}")))?;
    if info.width != width
        || info.height != height
        || info.buffer_size() != decoded_len
        || info.color_type
            != if opaque_rgb {
                png::ColorType::Rgb
            } else {
                png::ColorType::Rgba
            }
        || info.bit_depth != png::BitDepth::Eight
    {
        return Err(invalid("PNG frame does not match static RGBA8 image"));
    }
    reader.finish().map_err(|e| invalid(format!("PNG: {e}")))?;
    if opaque_rgb {
        expand_opaque(&mut rgba8, 3);
    }
    Ok(Image {
        width,
        height,
        rgba8,
    })
}

/// Turns 1 or 3 channel pixels at the front of an RGBA8 buffer into opaque RGBA8.
fn expand_opaque(rgba8: &mut [u8], channels: usize) {
    // Expand backwards so each source pixel is read before it is overwritten.
    for pixel in (0..rgba8.len() / 4).rev() {
        let rgb: [u8; 3] = std::array::from_fn(|c| rgba8[pixel * channels + c.min(channels - 1)]);
        rgba8[pixel * 4..pixel * 4 + 3].copy_from_slice(&rgb);
        rgba8[pixel * 4 + 3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rgb_png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&vec![17; width as usize * height as usize * 3])
                .unwrap();
            writer.finish().unwrap();
        }
        bytes
    }
    #[test]
    fn opaque_rgb_budget_is_final_rgba_size_and_exact_boundary_is_accepted() {
        assert_eq!(
            decode_png(&rgb_png(1, 1), 4).unwrap().rgba8,
            [17, 17, 17, 255]
        );
        let bytes = rgb_png(2, 2);
        assert_eq!(
            decode_png(&bytes, 16).unwrap().rgba8,
            [17, 17, 17, 255].repeat(4)
        );
        for remaining in [0, 12, 15] {
            assert!(decode_png(&bytes, remaining)
                .unwrap_err()
                .to_string()
                .contains("decoded image budget exceeded"));
        }
        // Insufficient final budget must fail before attempting to decode pixels.
        assert!(decode_png(&bytes[..41], 15)
            .unwrap_err()
            .to_string()
            .contains("decoded image budget exceeded"));
    }
    #[test]
    fn opaque_rgb_extent_remains_bounded() {
        let bytes = rgb_png(MAX_IMAGE_EXTENT + 1, 1);
        assert!(decode_png(&bytes, MAX_DECODED_BYTES)
            .unwrap_err()
            .to_string()
            .contains("PNG extent"));
    }
    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            digest(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
