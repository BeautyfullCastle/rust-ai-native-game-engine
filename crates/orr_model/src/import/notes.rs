//! What the lenient readers ignored or changed.
use serde_json::Value;
use std::fmt;

const MAX_NAME_CHARS: usize = 64;

/// A mesh, material or other entry of the source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The index in its glTF array.
    pub index: usize,
    /// The authored name, cut to 64 characters.
    pub name: Option<String>,
}
impl Item {
    pub(super) fn new(index: usize, value: &Value) -> Self {
        let name = value.get("name").and_then(Value::as_str);
        Self { index, name: name.map(short) }
    }
}
impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.index)?;
        match &self.name {
            // Debug form: a name from the file cannot write control characters to a terminal.
            Some(name) => write!(f, " {name:?}"),
            None => Ok(()),
        }
    }
}

pub(super) fn short(text: &str) -> String {
    text.chars().take(MAX_NAME_CHARS).collect()
}

/// A material texture or factor that the renderer has no place for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialMap {
    Normal,
    Occlusion,
    Emissive,
    MetallicRoughness,
}
impl fmt::Display for MaterialMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Normal => "normal map",
            Self::Occlusion => "occlusion map",
            Self::Emissive => "emission",
            Self::MetallicRoughness => "metallic-roughness texture",
        })
    }
}

/// The part of the file that carried an ignored extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    /// The document itself, or an extension that is only listed.
    Document,
    Part {
        /// The glTF array, for example `nodes`.
        array: &'static str,
        item: Item,
    },
}

/// One thing a lenient reader ignored or approximated.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ImportNote {
    /// The primitive had no material and got a white one.
    DefaultMaterial { mesh: Item, primitive: usize },
    /// The model keeps the factors; only scalar shading draws them.
    ScalarFactorsKept { material: Item, metallic: f64, roughness: f64 },
    /// Metalness was replaced by 0.
    Metallic { material: Item, factor: f64 },
    /// Roughness was replaced by 1.
    Roughness { material: Item, factor: f64 },
    /// Back faces are not drawn.
    DoubleSided { material: Item },
    MaterialMapIgnored { material: Item, map: MaterialMap },
    /// Mipmap or mixed filters were replaced by one filter without mipmaps.
    SamplerApproximated { sampler: Item },
    /// The geometry reader does not read materials.
    MaterialIgnored { material: Item },
    /// The image was not read.
    ImageIgnored { image: Item },
    /// The pixels are used as stored; glTF ignores EXIF orientation.
    ImageOrientationIgnored { image: Item },
    /// The pixels are read as sRGB.
    ColorProfileIgnored { image: Item },
    AttributeIgnored { mesh: Item, primitive: usize, attribute: String },
    CameraIgnored { camera: Item },
    ExtensionIgnored { extension: String, owner: Owner },
    /// The model is read in its authored node transforms.
    AnimationIgnored { animation: Item },
    /// All default weights are 0, so the shape is the base mesh.
    MorphTargetsIgnored { mesh: Item },
    /// The shape includes the morph targets at their default weights.
    MorphTargetsApplied { mesh: Item },
    /// The skin is read in its rest pose.
    SkinRestPose { node: Item },
}

/// Extensions that cannot move or add a vertex.
pub(super) fn is_appearance_extension(name: &str) -> bool {
    name.starts_with("KHR_materials_")
        || name.starts_with("KHR_texture_")
        || matches!(name, "EXT_texture_webp" | "EXT_texture_avif" | "KHR_lights_punctual" | "KHR_xmp_json_ld")
}

impl ImportNote {
    /// Whether the note can matter to someone who only uses the shape.
    pub fn affects_shape(&self) -> bool {
        match self {
            Self::AnimationIgnored { .. } | Self::MorphTargetsApplied { .. } | Self::SkinRestPose { .. } => true,
            Self::ExtensionIgnored { extension, .. } => !is_appearance_extension(extension),
            _ => false,
        }
    }
}

impl fmt::Display for ImportNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DefaultMaterial { mesh, primitive } => write!(f, "mesh {mesh}, primitive {primitive}: no material, used white"),
            Self::ScalarFactorsKept { material, metallic, roughness } => write!(
                f,
                "material {material}: metallic {metallic} and roughness {roughness} kept, only scalar shading draws them"
            ),
            Self::Metallic { material, factor } => write!(f, "material {material}: metallic {factor} read as 0"),
            Self::Roughness { material, factor } => write!(f, "material {material}: roughness {factor} read as 1"),
            Self::DoubleSided { material } => write!(f, "material {material}: double-sided, back faces are not drawn"),
            Self::MaterialMapIgnored { material, map } => write!(f, "material {material}: {map} ignored"),
            Self::SamplerApproximated { sampler } => write!(f, "sampler {sampler}: filtering without mipmaps"),
            Self::MaterialIgnored { material } => write!(f, "material {material}: not read"),
            Self::ImageIgnored { image } => write!(f, "image {image}: not read"),
            Self::ImageOrientationIgnored { image } => write!(f, "image {image}: EXIF orientation ignored"),
            Self::ColorProfileIgnored { image } => write!(f, "image {image}: color profile ignored, read as sRGB"),
            Self::AttributeIgnored { mesh, primitive, attribute } => {
                write!(f, "mesh {mesh}, primitive {primitive}: attribute {attribute:?} ignored")
            }
            Self::CameraIgnored { camera } => write!(f, "camera {camera}: ignored"),
            Self::ExtensionIgnored { extension, owner: Owner::Document } => write!(f, "extension {extension:?} ignored"),
            Self::ExtensionIgnored { extension, owner: Owner::Part { array, item } } => {
                write!(f, "extension {extension:?} ignored on {array} {item}")
            }
            Self::AnimationIgnored { animation } => write!(f, "animation {animation}: not applied"),
            Self::MorphTargetsIgnored { mesh } => write!(f, "mesh {mesh}: morph targets have weight 0, ignored"),
            Self::MorphTargetsApplied { mesh } => write!(f, "mesh {mesh}: morph targets applied at their default weights"),
            Self::SkinRestPose { node } => write!(f, "node {node}: skin read in its rest pose"),
        }
    }
}
