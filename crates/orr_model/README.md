# Static textured model slice (issue #99)

This optional view-layer crate provides a **small, explicitly supported glTF 2.0
subset**, a standalone versioned cooked model, and immutable runtime validation.
`orr_render --features models` supplies the associated indexed renderer. No
simulation crate depends on these features; fixed-point gameplay is unchanged.
The existing procedural primitive renderer is unchanged.

## Supported source contract

- Standard `.gltf` + relative `.bin`/PNG dependencies, base64 data URIs, or GLB v2
  with one JSON chunk and optional BIN chunk. Unknown/duplicate chunks reject
- Explicit indexed TRIANGLES, f32 POSITION/NORMAL/TEXCOORD_0; u8/u16/u32 indices
- Interleaved vertex stride, accessor/view offsets and finite declared POSITION
  bounds. Normals must be unit length within 1%, UV magnitude at most 65536
- Scene roots, affine node matrices **or** TRS, nonuniform and mirrored transforms,
  hierarchy composition, primitive/material slots and stable source-slot IDs
- PNG images decoding to RGBA8, including expanded palettes with alpha. RGB-only
  PNGs, APNG, JPEG, other codecs and dimensions above 2048 reject
- Explicit base-color texture on UV0, base-color factor, OPAQUE, single-sided,
  metallicFactor=0 and roughnessFactor=1. **glTF's default metallicFactor=1 is
  unsupported and rejected**, not silently treated as diffuse
- Matching nearest or linear min/mag filters, no mipmaps. Absent min/mag selects
  linear. CLAMP_TO_EDGE, REPEAT (glTF default) and MIRRORED_REPEAT are supported
  with explicit per-tap textureLoad addressing in the shader. Bilinear filtering
  happens on decoded linear RGB, including wrap seams and negative UVs

Unknown schema fields reject except inert names, extras and asset generator/
copyright metadata. In particular skins, joints/weights, animations, morphs,
sparse accessors, additional vertex attributes, unsupported extensions (even
optional used ones), compressed data, alpha blending/masking, double-sided, PBR
textures and normal/emissive/occlusion maps reject. This is deliberately
not a replacement for a complete glTF library or metallic-roughness PBR renderer.
The initial normal `gltf 1.4.1` registry fetch was blocked by the executor's
network policy; no third-party code was vendored or downloaded around that block.

## Common exporter files

The rules above are the strict path. Three further paths read files with the
defaults of common tools. Files that Blender 4.0.2 and 5.3.1 exported on Linux
are part of the tests (`tests/fixtures/blender`, made by its `generate.py`). No
other exporter was tried.

```mermaid
flowchart LR
    file[.gltf or .glb] --> strict[import: strict schema]
    file --> sanitize[rewrite JSON and record notes]
    sanitize --> common[import::common: StaticModel and notes]
    sanitize --> geometry[import::geometry: positions and notes]
    sanitize --> animated[animation_import::common: AnimatedModel and notes]
    common --> strict
    animated --> strict
    geometry --> loader[shared buffer and accessor checks]
    strict --> loader
```

The relaxed paths rewrite only the parts listed here, then run the same schema,
resource loader and limits as the strict path. A field that is not listed still
rejects, and so does a repeated JSON key.

### `import::common` (renderable static model)

The editor uses it when a static GLB fails the strict import; see
[the editor guide](../../docs/editor-model-import.md#files-with-common-export-settings).
Returns a `StaticModel` and a `Vec<ImportNote>`. The renderer draws opaque,
single-sided surfaces, so the rest is kept, approximated or ignored:

| Source | Result |
| --- | --- |
| No material | white material |
| Scalar metallic and roughness in 0..=1 (glTF default 1 and 1), without a metallic-roughness texture | kept in the material; drawn only with the `orr_render` `metallic-roughness` feature, diffuse without it |
| Metallic or roughness outside 0..=1, or factors of a metallic-roughness texture | read as 0 and 1 |
| `doubleSided` | single-sided, back faces are not drawn |
| Normal, occlusion, emissive and metallic-roughness textures, emission | ignored |
| Mipmap or mixed sampler filters | one filter without mipmaps |
| Images that no base color texture uses (JPEG included) | not read |
| JPEG base color image, baseline or progressive, RGB or grayscale (`import-jpeg` feature) | decoded to RGBA8, as PNG is |
| EXIF orientation of that JPEG (glTF says to ignore it) | pixels used as stored, noted |
| ICC color profile of that JPEG | pixels read as sRGB, noted |
| Attributes other than POSITION, NORMAL, TEXCOORD_0 | ignored |
| `KHR_lights_punctual`, also when it is required (Blender requires it whenever it exports a light) | ignored |
| Cameras, animations, extensions that are only in `extensionsUsed` | ignored |
| Morph targets whose default weights are all 0 | ignored |

Still refused: skins, morph targets with a nonzero default weight, alpha mode
MASK or BLEND, any other required extension except `KHR_texture_transform`,
`EXT_mesh_gpu_instancing`, a base color image that is neither PNG nor JPEG, a
base color texture on another UV set, missing normals, missing UVs on a textured
primitive, and non-triangle primitives.

In Blender this means: export `.glb`; connect no Alpha; give a textured mesh a
UV map and use its first one; keep the image format on Automatic or JPEG, not
WebP; leave Loose Edges and Loose Points off; set shape keys to 0 or apply them.

#### JPEG base color images

The `import-jpeg` feature (on in the editor) adds `zune-jpeg`. Without it the
common import refuses JPEG. It is apart from `import` because games link
`import` for their strict loading, and they need no JPEG decoder: the cooked
model holds RGBA8 pixels. The `mimeType` must match the file, and the limits are
those of PNG, checked from the frame header before decoding.

Refused: CMYK, YCCK, files with an Adobe marker that stores RGB directly,
12-bit, lossless and arithmetic coding, and truncated files. The decoder fills
missing scan data with a flat color without an error, so every image is decoded
a second time with padding after each scan and both results must match. Not
caught: scan data missing from the first scan of a progressive file whose end
marker is still there. JPEG has no checksum, so other changed bytes can also
decode to wrong pixels.

### `animation_import::common` (renderable skeletal model)

Needs the `animation` feature. Returns an `AnimatedModel` and notes. Materials,
textures, lights and cameras follow the table above. Skins, clips and morph
targets are kept under the rules of the strict `animation_import`. Attributes
other than POSITION, NORMAL, TEXCOORD_0, JOINTS_0 and WEIGHTS_0 are ignored, and
so are morph target offsets other than POSITION and NORMAL.

The editor uses it for **Animated model** in Content packages. Skinned files from
Blender 4.0.2 and 5.3.1 are part of the tests: one plain, one with a JPEG
texture, a normal map, a second UV map, a shape key action and a light.

Still refused, besides the material and mesh rules above: more than 4 joint
influences per vertex, more than 128 joints in a skin, more than 32 clips, zero or
negative node scale, and `KHR_animation_pointer`. An animated file may hold
16,384 accessors; Blender writes about three per bone and action, so 128 bones
with 32 actions fit. The aggregate animation key and byte budgets still apply.
A refused file names what was too many, the count and the limit.

### `import::geometry` (shape only)

Returns the positions of the default scene with node transforms, and notes.
No material, texture or image is read, and normals and UVs may be absent.
Skinned models are read in their rest pose (needs the `animation` feature) and
morph targets at their default weights. Triangle lists, strips and fans are
accepted. `ImportNote::affects_shape` tells which notes matter for the shape.

Refused: a required extension that is not about appearance (Draco, meshopt,
quantization and any unknown one), `EXT_mesh_gpu_instancing`, points and lines,
and more than 4 joint influences on a skinned model.

### What stays in every path

Byte, decoded image, vertex, index, primitive, node and depth budgets; paths
and symlinks contained in the package root; absolute and percent-encoded URIs
rejected; finite values; index bounds; no node cycles. An image that is not
read is not resolved either. Exporters percent-encode a space or a non-ASCII
letter in the name of a separate `.bin` or PNG file, so such a `.gltf` is
refused: rename the files or export `.glb`.

## Static texture transforms

Static base-color textures support declared `KHR_texture_transform`: offset,
rotation in radians about the UV origin, scale, and an effective UV set of zero.
Transforms bake into each primitive's vertices in scale → rotation → translation
order; an extension `texCoord` overrides the texture's selector. Geometry,
material slots, images, sampler behavior and cooked format remain unchanged.
Identity transforms preserve UV bits. Untextured diffuse materials still need no UV.

Unknown/malformed extensions and inconsistent declarations reject before resource
resolution. Animated import continues to reject this extension. Source and final
UV components must be finite and within ±65536, an Orrery importer bound, not a
glTF specification limit. This imports authored mapping; it is not a UV editor.
See the [Khronos specification](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_texture_transform).

## Import, cook, load, render

```rust,ignore
let model = orr_model::import::import_path(package_snapshot_root, "models/room.gltf")?;
let cooked = model.to_bytes()?;
// Store bytes under a caller-managed asset type; this is NOT the ORAM format.
let loaded = orr_model::StaticModel::from_bytes(&cooked)?;
let mut renderer = orr_render::ModelRenderer::new(rhi, format, loaded)?;
let lighting = orr_render::Lighting { shadows: false, ..Default::default() };
renderer.draw(target_view, target_size, &camera, &lighting)?;
```

Enable `orr_model/import` for authoring; runtime `StaticModel` does not need the
parser's PNG/base64/SHA tools. `import_path` rejects absolute, traversal,
percent-encoded and scheme URIs and canonicalizes paths within the supplied
package root, including symlinks. Package snapshots should be immutable during
import. Custom `import_with_resolver` callers must enforce the same containment
and bounded reads; it never authorizes network fetches.

Logical asset IDs are supplied normalized source paths. Primitive IDs retain
node/mesh/primitive indices. SHA-256 hashes cover exact source and external
resource bytes (embedded resources are covered by the source). Identity is
stable for reimport into the same slots; digest changes track content. Reordering
source node/mesh slots is not identity-preserving. This slice does not register
an ORAM type, add a package manager capability, or change existing cook formats.

## Resource / validation contract

The source and aggregate dependency budget is 64 MiB, JSON 4 MiB, decoded images
32 MiB, 32 images, 256 materials, 1024 nodes, depth 64, 1024 rendered primitives,
250,000 expanded vertices and 750,000 expanded indices. References, accessor
ranges/strides/alignment, triangle indices, graph cycles/multiple parents,
transforms and image metadata are checked before indexed access or GPU creation.
Cooked JSON is bounded to 64 MiB and revalidated through the same immutable
`StaticModel` constructor. It is a separate `orr_static_model` version-1 format.
A material may carry `scalar` factors. The field is left out when they are
metallic 0 and roughness 1, so such files keep their bytes. A reader built before
the field existed refuses a file that has it.

The renderer uploads sRGB RGBA8 through the existing `Rhi::write_texture_rgba8`
contract. It uses actual source vertex/index buffers, inverse-transpose normals
and winding reversal for mirrored nodes. It reuses Camera3D and Lighting for a
single-sample depth-tested diffuse pass, exposure and optional ACES. Non-sRGB
color targets receive shader sRGB encoding, matching the 3D renderer convention.
Texture/factor alpha is ignored per glTF OPAQUE. Shadows explicitly reject.
This pass owns its depth buffer; composition with procedural depth/shadows,
instancing, scene placement/editor authoring and full PBR remain future work.

## Acceptance / reproducibility

`tests/fixtures/generate.py` (Python standard library) generates original,
MIT OR Apache-2.0 standard glTF and GLB twins. The notched five-sided panel and
separate marker use two primitives, two material slots, two textures, interleaved
POS/NORMAL/UV0 and an offset, rotated, nonuniform child. No runtime hardcoded
geometry is substituted for this fixture.

```sh
cargo test -p orr_model --features import --release --locked --offline
ORR_REQUIRE_GPU=1 cargo test -p orr_render --features models --test models --release --locked --offline
cargo clippy -p orr_model --features import --all-targets --release --locked --offline -- -D warnings
cargo clippy -p orr_render --features models --all-targets --release --locked --offline -- -D warnings
```

GPU tests pass real GLB import through cook/reload/upload/readback, inspect UV
quadrants/notched silhouette/two materials, transformed child, depth, mirrored
winding, inverse-transpose lighting, moved camera/resize, sRGB/non-sRGB targets,
and negative-UV/corner nearest/bilinear wrap seams against a CPU linear-space
reference. `ORR_REQUIRE_GPU=1` forbids silent adapter skips. Optional
`ORR_MODEL_SCREENSHOT=/path/model.ppm` writes a PPM review artifact from readback.
CPU tests cover malformed buffers/accessors/indices, unsupported features,
containment, graph/transform rejection, PNG/APNG and cooked revalidation.

Focused CPU/GPU tests do not replace mandatory CI. Software offscreen GPU
readback is distinct from window play, Windows validation and physical-device
runs. Full issue #99, editor placement/undo/save/reopen, package registration,
shadows and PBR are not claimed complete by this slice.

`tests/fixtures/jpeg_generate.py` writes the tiny JPEG files with Pillow 12.1.1.
The committed files are the test input, so Pillow is not needed to run tests.

## Optional skeletal path

The separate `animation` feature supports a bounded skeletal import/runtime and
`orr_render/animation` provides actual per-instance GPU skinning. See
[ANIMATION.md](ANIMATION.md) for its distinct cooked format, limits, transform and
playback semantics, installed-content viewer and incomplete #100 scope. The
static importer above continues to reject animated content.
