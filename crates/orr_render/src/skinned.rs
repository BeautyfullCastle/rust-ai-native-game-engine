//! Optional bounded GPU skinning for imported animated models.
//!
//! Immutable original vertices are uploaded once. The GPU blends four joint
//! matrices; CPU deformation is used only to validate normals and compute exact
//! current bounds. Each instance/primitive owns a separate 64-matrix uniform.
//! All instances share one fresh depth/color pass. This is not an overlay into
//! the procedural renderer's depth buffer. Shared directional shadows are available
//! through ImportedSceneRenderer; standalone shadows remain unsupported. Opt-in
//! scalar GGX uses explicit immutable overrides, not expanded glTF PBR import.
use crate::{
    Camera3D, Lighting,
    math3::Mat4,
    model_renderer::{Globals, ModelRenderError, prepare_globals},
};
use bytemuck::{Pod, Zeroable};
use orr_model::{
    IDENTITY, Wrap,
    animation::{morph_vertex, AnimatedModel, AnimatedPrimitive, Matrix4, MorphWeights, Pose, SkinnedVertex, MAX_JOINTS},
};
use orr_rhi::{
    Binding, Blend, BufferDesc, BufferUsage, ColorAttachment, Command, Cull, DepthAttachment,
    DepthState, PipelineDesc, Rhi, TextureDesc, TextureFormat, TextureUpload, TextureUploadError,
    TextureUsage, Topology, VertexAttr, VertexFormat, VertexLayout, VertexStep,
};

#[cfg(feature = "imported-scene")]
mod velocity;

/// Submission bounds keep per-frame palette storage and CPU validation bounded.
pub const MAX_SKINNED_INSTANCES: usize = 256;
pub const MAX_SKINNED_DRAWS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkinnedRenderError {
    Upload(TextureUploadError),
    InvalidTarget,
    InvalidCamera,
    InvalidLighting,
    #[cfg(feature = "metallic-roughness")]
    InvalidMaterial(crate::MaterialShadingError),
    InvalidPlacement,
    InvalidPose(orr_model::Error),
    InstanceLimit,
}
impl std::fmt::Display for SkinnedRenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(feature = "metallic-roughness")]
            Self::InvalidMaterial(e) => write!(f, "material shading: {e}"),
            Self::Upload(e) => write!(f, "skinned texture: {e}"),
            Self::InvalidTarget => f.write_str("skinned target must be a nonempty color target, at most 8192 per axis"),
            Self::InvalidCamera => f.write_str("skinned camera requires valid finite view and projection"),
            Self::InvalidLighting => f.write_str("skinned lighting must be finite, nonnegative, and shadows disabled"),
            Self::InvalidPlacement => f.write_str("instance placement must be finite, affine, nonmirrored, invertible, and within range"),
            Self::InvalidPose(e) => write!(f, "skinned pose: {e}"),
            Self::InstanceLimit => f.write_str("skinned instance/draw limit exceeded"),
        }
    }
}
impl std::error::Error for SkinnedRenderError {}
impl From<TextureUploadError> for SkinnedRenderError {
    fn from(e: TextureUploadError) -> Self {
        Self::Upload(e)
    }
}

/// An independently sampled pose and optional external model-to-world placement.
/// A skinned mesh node's transform is deliberately not used as placement.
#[derive(Clone, Copy, Debug)]
pub struct SkinnedInstance<'a> {
    pub pose: &'a Pose,
    pub transform: Matrix4,
}
impl<'a> SkinnedInstance<'a> {
    pub fn new(pose: &'a Pose) -> Self {
        Self {
            pose,
            transform: IDENTITY,
        }
    }

    /// Validate an instance against its immutable asset without a renderer or
    /// GPU. This is the same pose, external-transform, and current-bound check
    /// used by frame preparation.
    pub fn validate_for(&self, model: &AnimatedModel) -> Result<SkinnedBounds, SkinnedRenderError> {
        validate_skinned_instance(model, self, &model.rest_weights())
    }
}

/// Exact world-space bounds of the currently deformed vertices, including the
/// external placement. Bind-pose bounds are never used for animation culling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinnedBounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    joints: [u32; 4],
    weights: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Object {
    world: Matrix4,
    normal: Matrix4,
    color: [f32; 4],
    sampling: [u32; 4],
    #[cfg(feature = "metallic-roughness")]
    material: [f32; 4],
    joints: [Matrix4; MAX_JOINTS],
}
struct Geometry<B: Rhi> {
    vertices: B::Buffer,
    indices: B::Buffer,
    count: u32,
}
struct InstanceDraw<B: Rhi> {
    uniform: B::Buffer,
    bind: B::BindGroup,
    #[cfg(feature = "imported-scene")]
    shadow: crate::shared_shadow::ObjectBindings<B>,
    /// Bindings of the draw's surface shader, built when it first uses one.
    #[cfg(feature = "imported-scene")]
    surface: Option<crate::model_surfaces::SurfaceDraw<B>>,
}

/// Vertex attributes of [`Vertex`]: position, normal, uv, four joints, weights.
const SKINNED_ATTRS: [VertexAttr; 8] = [
    VertexAttr { location: 0, format: VertexFormat::Float32x3, offset: 0 },
    VertexAttr { location: 1, format: VertexFormat::Float32x3, offset: 12 },
    VertexAttr { location: 2, format: VertexFormat::Float32x2, offset: 24 },
    // Existing RHI scalar integer formats suffice, including WebGPU.
    VertexAttr { location: 3, format: VertexFormat::Uint32, offset: 32 },
    VertexAttr { location: 4, format: VertexFormat::Uint32, offset: 36 },
    VertexAttr { location: 5, format: VertexFormat::Uint32, offset: 40 },
    VertexAttr { location: 6, format: VertexFormat::Uint32, offset: 44 },
    VertexAttr { location: 7, format: VertexFormat::Float32x4, offset: 48 },
];

/// The skinned model shader with the scene light functions and, with their
/// features, probes and material shading. The renderer builds its pipelines
/// from it, and surface shaders are validated against it.
pub(crate) fn skinned_engine_source() -> String {
    let source = crate::scene_lights::shader(include_str!("shader_skinned.wgsl"), "globals", "shared_shadow_sampler") + crate::SHADOW_CASCADES_WGSL;
    #[cfg(feature = "irradiance-probes")]
    let source = crate::renderer3d::irradiance::shader(&source, "globals");
    #[cfg(feature = "metallic-roughness")]
    let source = crate::material_shading::shader(&source);
    source
}
/// Fully validated CPU state. Kept separate until the entire scene is admitted.
pub(crate) struct PreparedSkinned {
    objects: Vec<Object>,
    bounds: Vec<SkinnedBounds>,
    /// Per draw: the vertices after morph targets, when its weights move them.
    morphed: Vec<Option<Vec<Vertex>>>,
    /// Draws culling left out of the main pass; empty when nothing was culled.
    hidden: Vec<bool>,
}

impl PreparedSkinned {
    /// Marks the draws of every instance whose current bounds `culler` finds
    /// hidden and returns how many draws that is.
    #[cfg(feature = "imported-scene")]
    pub(crate) fn cull(&mut self, culler: &crate::visibility::Culler) -> usize {
        let per_instance = self.objects.len().checked_div(self.bounds.len()).unwrap_or(0);
        let shown: Vec<bool> = self.bounds.iter().map(|b| culler.shows_box(b.min, b.max)).collect();
        self.hidden = (0..self.objects.len()).map(|i| !shown[i / per_instance]).collect();
        self.hidden.iter().filter(|&&h| h).count()
    }

    fn shows(&self, index: usize) -> bool {
        !self.hidden.get(index).copied().unwrap_or(false)
    }
}

/// The GPU vertex of `v` with position, normal and UV from `vertex`.
fn gpu_vertex(p: &AnimatedPrimitive, v: &SkinnedVertex, vertex: orr_model::Vertex) -> Vertex {
    Vertex {
        position: vertex.position,
        normal: vertex.normal,
        uv: vertex.uv,
        joints: if p.skin.is_some() { v.joints } else { [0; 4] },
        weights: if p.skin.is_some() { v.weights } else { [1.0, 0.0, 0.0, 0.0] },
    }
}

/// Bytes of the palette that draw `index` reads. Its vertices reach no joint past them, so the rest is not uploaded.
fn palette_bytes(model: &AnimatedModel, index: usize) -> usize {
    let source = model.source();
    let skin = source.primitives[index % source.primitives.len()].skin;
    skin.map_or(1, |skin| source.skins[skin as usize].joints.len()) * std::mem::size_of::<Matrix4>()
}

struct Depth<B: Rhi> {
    _texture: B::Texture,
    view: B::TextureView,
    size: (u32, u32),
}

/// One immutable asset with independent per-submission instance poses.
/// `draw` validates every instance before any GPU write or allocation, then
/// updates only uniforms. Its CPU oracle is O(instances × vertices), a deliberate
/// correctness-first bound for this initial slice. No CPU-deformed vertex upload.
pub struct SkinnedModelRenderer<B: Rhi> {
    rhi: B,
    format: TextureFormat,
    model: AnimatedModel,
    #[cfg(feature = "metallic-roughness")]
    materials: Vec<crate::MaterialShading>,
    pipeline: B::Pipeline,
    #[cfg(feature = "imported-scene")]
    shadow: crate::shared_shadow::ShadowPipelines<B>,
    globals: B::Buffer,
    views: Vec<B::TextureView>,
    geometry: Vec<Geometry<B>>,
    draws: Vec<InstanceDraw<B>>,
    depth: Option<Depth<B>>,
    bounds: Vec<SkinnedBounds>,
    #[cfg(feature = "imported-scene")]
    surfaces: crate::model_surfaces::ModelSurfaces<B>,
    /// Morph weights by instance index; an instance without an entry uses the model's defaults.
    morph_weights: Vec<MorphWeights>,
    /// Per draw: its own vertex buffer once its morph weights moved the vertices.
    morph_buffers: Vec<Option<B::Buffer>>,
    #[cfg(feature = "imported-scene")]
    velocity: Option<velocity::PoseVelocity<B>>,
    pub clear: [f64; 4],
}
impl<B: Rhi> SkinnedModelRenderer<B> {
    pub fn new(
        rhi: B,
        format: TextureFormat,
        model: AnimatedModel,
    ) -> Result<Self, SkinnedRenderError> {
        Self::new_inner(
            rhi,
            format,
            model,
            #[cfg(feature = "metallic-roughness")]
            None,
        )
    }

    /// Immutable presentation overrides, exactly one per model material slot.
    /// Validates before GPU allocation. This does not widen glTF/cooked support.
    #[cfg(feature = "metallic-roughness")]
    pub fn new_with_materials(
        rhi: B,
        format: TextureFormat,
        model: AnimatedModel,
        materials: &[crate::MaterialShading],
    ) -> Result<Self, SkinnedRenderError> {
        Self::new_inner(rhi, format, model, Some(materials))
    }

    fn new_inner(
        rhi: B,
        format: TextureFormat,
        model: AnimatedModel,
        #[cfg(feature = "metallic-roughness")] materials: Option<&[crate::MaterialShading]>,
    ) -> Result<Self, SkinnedRenderError> {
        #[cfg(feature = "metallic-roughness")]
        let authored: Vec<_> = model.source().materials.iter().map(crate::MaterialShading::of).collect();
        #[cfg(feature = "metallic-roughness")]
        let materials =
            crate::material_shading::prepare_materials(authored.len(), Some(materials.unwrap_or(&authored)))
                .map_err(SkinnedRenderError::InvalidMaterial)?;
        if format.is_depth() {
            return Err(SkinnedRenderError::InvalidTarget);
        }
        let engine_source = skinned_engine_source();
        let shader = rhi.create_shader("skinned textured model", &engine_source);
        let attrs = SKINNED_ATTRS;
        let pipeline = rhi.create_pipeline(&PipelineDesc::<B> {
            label: "skinned textured model",
            shader: &shader,
            vs_entry: "vs_main",
            fs_entry: "fs_main",
            vertex_buffers: &[VertexLayout {
                stride: 64,
                step: VertexStep::Vertex,
                attrs: &attrs,
            }],
            color_format: Some(format),
            blend: Blend::Opaque,
            topology: Topology::TriangleList,
            cull: Cull::Back,
            depth: Some(DepthState::opaque(TextureFormat::Depth32Float)),
            samples: 1,
        });
        #[cfg(feature = "imported-scene")]
        let shadow = crate::shared_shadow::ShadowPipelines::new(
            &rhi,
            &shader,
            format,
            &[VertexLayout {
                stride: 64,
                step: VertexStep::Vertex,
                attrs: &attrs,
            }],
        );
        let globals = rhi.create_buffer(&BufferDesc {
            label: "skinned globals",
            size: std::mem::size_of::<Globals>() as u64,
            usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
        });
        let mut views = Vec::new();
        for image in &model.source().images {
            let texture = rhi.create_texture(&TextureDesc {
                label: "skinned base color sRGB",
                width: image.width,
                height: image.height,
                format: TextureFormat::Rgba8UnormSrgb,
                usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                sample_count: 1,
                view_formats: &[],
            });
            rhi.write_texture_rgba8(
                &texture,
                &TextureUpload {
                    origin: [0, 0],
                    width: image.width,
                    height: image.height,
                    bytes_per_row: image.width * 4,
                    data: &image.rgba8,
                },
            )?;
            views.push(rhi.create_texture_view(&texture, None));
        }
        let upload = |label, usage, bytes: &[u8]| {
            let buffer = rhi.create_buffer(&BufferDesc {
                label,
                size: bytes.len() as u64,
                usage: usage | BufferUsage::COPY_DST,
            });
            rhi.write_buffer(&buffer, 0, bytes);
            buffer
        };
        let geometry = model
            .source()
            .primitives
            .iter()
            .map(|p| {
                let vertices: Vec<_> = p.vertices.iter().map(|v| gpu_vertex(p, v, v.vertex)).collect();
                Geometry {
                    vertices: upload(
                        "original skinned vertices",
                        BufferUsage::VERTEX,
                        bytemuck::cast_slice(&vertices),
                    ),
                    indices: upload(
                        "skinned indices",
                        BufferUsage::INDEX,
                        bytemuck::cast_slice(&p.indices),
                    ),
                    count: p.indices.len() as u32,
                }
            })
            .collect();
        Ok(Self {
            rhi,
            format,
            model,
            #[cfg(feature = "metallic-roughness")]
            materials,
            pipeline,
            #[cfg(feature = "imported-scene")]
            shadow,
            globals,
            views,
            geometry,
            draws: Vec::new(),
            depth: None,
            bounds: Vec::new(),
            #[cfg(feature = "imported-scene")]
            surfaces: crate::model_surfaces::ModelSurfaces::new(
                engine_source,
                crate::model_surfaces::VertexInput { glue: crate::surface::SKINNED_GLUE, vs_entry: "vs_skinned_surface", stride: 64, attrs: SKINNED_ATTRS.to_vec() },
            ),
            morph_weights: Vec::new(),
            morph_buffers: Vec::new(),
            #[cfg(feature = "imported-scene")]
            velocity: None,
            clear: crate::DEFAULT_CLEAR_3D,
        })
    }
    pub fn model(&self) -> &AnimatedModel {
        &self.model
    }
    /// Immutable per-slot presentation shading selected at upload.
    #[cfg(feature = "metallic-roughness")]
    pub fn material_shading(&self) -> &[crate::MaterialShading] {
        &self.materials
    }
    pub fn rhi(&self) -> &B {
        &self.rhi
    }
    pub fn format(&self) -> TextureFormat {
        self.format
    }
    /// World-space bounds of the last successfully submitted instances, in order.
    pub fn bounds(&self) -> &[SkinnedBounds] {
        &self.bounds
    }

    /// Validate a pose and calculate exact current bounds without touching GPU state.
    pub fn instance_bounds(
        &self,
        instance: &SkinnedInstance<'_>,
    ) -> Result<SkinnedBounds, SkinnedRenderError> {
        instance.validate_for(&self.model)
    }
    pub fn draw(
        &mut self,
        view: &B::TextureView,
        size: (u32, u32),
        camera: &Camera3D,
        lighting: &Lighting,
        instances: &[SkinnedInstance<'_>],
    ) -> Result<(), SkinnedRenderError> {
        if size.0 == 0
            || size.1 == 0
            || size.0 > 8192
            || size.1 > 8192
            || !self.clear.iter().all(|v| v.is_finite())
        {
            return Err(SkinnedRenderError::InvalidTarget);
        }
        self.draw_count(instances.len())?;
        let globals =
            prepare_globals(self.format, size, camera, lighting).map_err(|error| match error {
                ModelRenderError::InvalidCamera => SkinnedRenderError::InvalidCamera,
                ModelRenderError::InvalidLighting => SkinnedRenderError::InvalidLighting,
                ModelRenderError::InvalidTarget => SkinnedRenderError::InvalidTarget,
                ModelRenderError::Upload(error) => SkinnedRenderError::Upload(error),
                #[cfg(feature = "metallic-roughness")]
                ModelRenderError::InvalidMaterial(error) => {
                    SkinnedRenderError::InvalidMaterial(error)
                }
            })?;
        let prepared = self.prepare_instances(instances)?;
        if self.depth.as_ref().is_none_or(|d| d.size != size) {
            let texture = self.rhi.create_texture(&TextureDesc {
                label: "skinned depth",
                width: size.0,
                height: size.1,
                format: TextureFormat::Depth32Float,
                usage: TextureUsage::RENDER_ATTACHMENT,
                sample_count: 1,
                view_formats: &[],
            });
            let depth_view = self.rhi.create_texture_view(&texture, None);
            self.depth = Some(Depth {
                _texture: texture,
                view: depth_view,
                size,
            });
        }
        self.write_frame(&globals, &prepared);
        let mut encoder = self.rhi.create_encoder("skinned frame");
        // Exactly one pass/clear for all instances, including an empty scene.
        self.encode_frame(
            &prepared,
            &mut encoder,
            &ColorAttachment {
                view,
                clear: Some(self.clear),
                resolve: None,
            },
            &DepthAttachment {
                view: &self.depth.as_ref().expect("depth allocated").view,
                clear: Some(1.0),
                store: false,
            },
        );
        self.rhi.submit(encoder);
        self.commit_frame(prepared);
        Ok(())
    }

    pub(crate) fn draw_count(&self, instance_count: usize) -> Result<usize, SkinnedRenderError> {
        skinned_draw_count(&self.model, instance_count)
    }

    /// Pure CPU validation; no depth/cache allocation, writes, or bound mutation.
    pub(crate) fn prepare_instances(
        &self,
        instances: &[SkinnedInstance<'_>],
    ) -> Result<PreparedSkinned, SkinnedRenderError> {
        let count = self.draw_count(instances.len())?;
        // Every pose (including singular blended normals) and placement is checked
        // before the first GPU write. Failed submission keeps old pixels/bounds.
        let rest = self.model.rest_weights();
        let weights = |i: usize| self.morph_weights.get(i).unwrap_or(&rest);
        let bounds: Vec<_> = instances
            .iter()
            .enumerate()
            .map(|(i, instance)| validate_skinned_instance(&self.model, instance, weights(i)))
            .collect::<Result<_, _>>()?;
        let mut morphed = Vec::with_capacity(count);
        for i in 0..instances.len() {
            for (index, p) in self.model.source().primitives.iter().enumerate() {
                // Zero weights leave the shared vertices as they are.
                let morph = self.model.primitive_morph(index, weights(i)).filter(|(_, w)| w.iter().any(|w| *w != 0.0));
                morphed.push(morph.map(|morph| p.vertices.iter().enumerate().map(|(n, v)| gpu_vertex(p, v, morph_vertex(v.vertex, n, Some(morph)))).collect()));
            }
        }
        let mut objects = Vec::with_capacity(count);
        for instance in instances {
            let normal = validate_placement(instance.transform)?;
            for p in &self.model.source().primitives {
                let m = &self.model.source().materials[p.material as usize];
                let wrap = |v| match v {
                    Wrap::Clamp => 0,
                    Wrap::Repeat => 1,
                    Wrap::Mirror => 2,
                };
                let mut joints = [IDENTITY; MAX_JOINTS];
                if let Some(skin) = p.skin {
                    let palette = &instance.pose.skin_matrices()[skin as usize];
                    joints[..palette.len()].copy_from_slice(palette);
                } else {
                    joints[0] = instance.pose.global()[p.node as usize];
                }
                objects.push(Object {
                    world: instance.transform,
                    normal,
                    color: m.base_color,
                    #[cfg(feature = "metallic-roughness")]
                    material: self.materials[p.material as usize].uniform(),
                    sampling: [
                        wrap(m.wrap_s),
                        wrap(m.wrap_t),
                        u32::from(m.linear_filter),
                        0,
                    ],
                    joints,
                });
            }
        }
        Ok(PreparedSkinned { objects, bounds, morphed, hidden: Vec::new() })
    }

    /// Allocate only uniform slots, then upload the already validated frame.
    pub(crate) fn write_frame(&mut self, globals: &Globals, prepared: &PreparedSkinned) {
        let count = prepared.objects.len();
        // Cache one slot for every instance/primitive pair. Rewriting one shared
        // buffer between recorded draws would make all instances see the last pose.
        while self.draws.len() < count {
            let p = &self.model.source().primitives[self.draws.len() % self.geometry.len()];
            let m = &self.model.source().materials[p.material as usize];
            let uniform = self.rhi.create_buffer(&BufferDesc {
                label: "independent skinned instance palette",
                size: std::mem::size_of::<Object>() as u64,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            });
            let bind = self.rhi.create_bind_group(
                &self.pipeline,
                0,
                &[
                    Binding::Uniform {
                        binding: 0,
                        buffer: &self.globals,
                    },
                    Binding::Texture {
                        binding: 1,
                        view: &self.views[m.image as usize],
                    },
                    Binding::Uniform {
                        binding: 2,
                        buffer: &uniform,
                    },
                ],
            );
            #[cfg(feature = "imported-scene")]
            let shadow = self.shadow.object(
                &self.rhi,
                &self.globals,
                &uniform,
                &self.views[m.image as usize],
            );
            self.draws.push(InstanceDraw {
                uniform,
                bind,
                #[cfg(feature = "imported-scene")]
                shadow,
                #[cfg(feature = "imported-scene")]
                surface: None,
            });
        }
        self.rhi
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(globals));
        for (index, (draw, object)) in self.draws.iter().zip(&prepared.objects).enumerate() {
            let used = std::mem::offset_of!(Object, joints) + palette_bytes(&self.model, index);
            self.rhi.write_buffer(&draw.uniform, 0, &bytemuck::bytes_of(object)[..used]);
        }
        self.morph_buffers.resize_with(self.morph_buffers.len().max(count), || None);
        for (buffer, vertices) in self.morph_buffers.iter_mut().zip(&prepared.morphed) {
            let Some(vertices) = vertices else { continue };
            let bytes: &[u8] = bytemuck::cast_slice(vertices);
            let rhi = &self.rhi;
            let buffer = buffer.get_or_insert_with(|| rhi.create_buffer(&BufferDesc { label: "morphed skinned vertices", size: bytes.len() as u64, usage: BufferUsage::VERTEX | BufferUsage::COPY_DST }));
            self.rhi.write_buffer(buffer, 0, bytes);
        }
        #[cfg(feature = "imported-scene")]
        for index in 0..count {
            let primitive = &self.model.source().primitives[index % self.geometry.len()];
            let image = &self.views[self.model.source().materials[primitive.material as usize].image as usize];
            let draw = &mut self.draws[index];
            let inputs = crate::model_surfaces::DrawInputs { globals: &self.globals, image, object: &draw.uniform };
            self.surfaces.write(&self.rhi, index / self.geometry.len(), &mut draw.surface, inputs);
        }
    }

    /// Writes only the globals, for a shadow cascade's matrix.
    #[cfg(feature = "imported-scene")]
    pub(crate) fn write_globals(&self, globals: &Globals) {
        self.rhi.write_buffer(&self.globals, 0, bytemuck::bytes_of(globals));
    }

    /// Adds surface shader pipelines on this model's skinned vertices and
    /// returns the id that [`Self::set_instance_surfaces`] uses to pick it.
    /// [`crate::SurfaceShader::compile`] validated the shader against this
    /// renderer's own shader, so this creates no invalid GPU object.
    #[cfg(feature = "imported-scene")]
    pub fn add_surface(&mut self, shader: &crate::SurfaceShader) -> crate::SurfaceId {
        self.surfaces.add(&self.rhi, self.format, shader)
    }

    /// Replaces the shader of `id` with `shader`, keeping the id. An id this
    /// renderer does not have is left alone.
    #[cfg(feature = "imported-scene")]
    pub fn replace_surface(&mut self, id: crate::SurfaceId, shader: &crate::SurfaceShader) {
        self.surfaces.replace(&self.rhi, self.format, id, shader);
    }

    /// Adds an image for surface shader texture slots and returns the id that
    /// [`crate::ModelSurface::textures`] uses to pick it.
    #[cfg(feature = "imported-scene")]
    pub fn add_texture(&mut self, texture: &crate::SurfaceTexture) -> crate::TextureId {
        self.surfaces.add_texture(&self.rhi, texture)
    }

    /// Replaces the image of `id`, keeping the id. An id this renderer does
    /// not have is left alone.
    #[cfg(feature = "imported-scene")]
    pub fn replace_texture(&mut self, id: crate::TextureId, texture: &crate::SurfaceTexture) {
        self.surfaces.replace_texture(&self.rhi, id, texture);
    }

    /// Surface shaders of the instances that the next frames draw in an
    /// imported scene, by instance index. `None`, a missing entry and an id
    /// this renderer does not have keep the built-in look. `time` is the clock
    /// in seconds that the shaders read.
    #[cfg(feature = "imported-scene")]
    pub fn set_instance_surfaces(&mut self, surfaces: &[Option<crate::ModelSurface>], time: f32) {
        self.surfaces.set_uses(surfaces, time);
    }

    /// Sets the morph weights of each instance, by instance index (see
    /// `AnimatedModel::sample_weights`). An instance without an entry uses the
    /// model's default weights. Weights that do not fit the model's targets
    /// fail the next draw.
    pub fn set_morph_weights(&mut self, weights: &[MorphWeights]) {
        self.morph_weights.clear();
        self.morph_weights.extend_from_slice(weights);
    }

    /// The vertex buffer of draw `i`: its morphed copy when this frame moved its vertices.
    fn vertices(&self, prepared: &PreparedSkinned, i: usize) -> &B::Buffer {
        let morphed = prepared.morphed[i].is_some().then(|| self.morph_buffers[i].as_ref()).flatten();
        morphed.unwrap_or(&self.geometry[i % self.geometry.len()].vertices)
    }

    /// Records into caller-owned attachments without allocating private depth.
    pub(crate) fn encode_frame(
        &self,
        prepared: &PreparedSkinned,
        encoder: &mut B::Encoder,
        color: &ColorAttachment<'_, B>,
        depth: &DepthAttachment<'_, B>,
    ) {
        let mut commands = Vec::new();
        let mut current: Option<&B::Pipeline> = None;
        for i in (0..prepared.objects.len()).filter(|&i| prepared.shows(i)) {
            let draw = &self.draws[i];
            let geometry = &self.geometry[i % self.geometry.len()];
            // A draw with a surface shader uses its pipeline; the others the built-in look.
            #[cfg(feature = "imported-scene")]
            let (pipeline, bind) = self.surfaces.active(i / self.geometry.len(), draw.surface.as_ref()).map_or((&self.pipeline, &draw.bind), |(gpu, surface)| (&gpu.main, &surface.main));
            #[cfg(not(feature = "imported-scene"))]
            let (pipeline, bind) = (&self.pipeline, &draw.bind);
            if !current.is_some_and(|c| std::ptr::eq(c, pipeline)) {
                current = Some(pipeline);
                commands.push(Command::SetPipeline(pipeline));
            }
            commands.extend([
                Command::SetBindGroup(0, bind),
                Command::SetVertexBuffer(0, self.vertices(prepared, i)),
                Command::SetIndexBuffer(&geometry.indices),
                Command::DrawIndexed {
                    indices: 0..geometry.count,
                    base_vertex: 0,
                    instances: 0..1,
                },
            ]);
        }
        self.rhi.encode_pass(
            encoder,
            "skinned models",
            Some(color),
            Some(depth),
            &commands,
        );
    }

    /// Publish bounds only after the complete encoder has been submitted.
    pub(crate) fn commit_frame(&mut self, prepared: PreparedSkinned) {
        self.bounds = prepared.bounds;
    }
    #[cfg(feature = "imported-scene")]
    pub(crate) fn bind_shared_shadow(&mut self, map: &crate::shared_shadow::SharedShadow<B>) {
        self.shadow.bind_map(&self.rhi, map);
        self.surfaces.bind_map(&self.rhi, map);
    }
    #[cfg(feature = "imported-scene")]
    pub(crate) fn shared_commands<'a>(
        &'a self,
        ready: &PreparedSkinned,
        depth: bool,
        commands: &mut Vec<Command<'a, B>>,
    ) {
        let mut current: Option<&B::Pipeline> = None;
        for i in 0..ready.objects.len() {
            // Culled draws still cast shadows; only the lit pass skips them.
            if !depth && !ready.shows(i) {
                continue;
            }
            let geometry = &self.geometry[i % self.geometry.len()];
            let binds = &self.draws[i].shadow;
            // Shadows are cast with the mesh alone; a surface shader changes only how the draw is lit.
            let surface = (!depth).then(|| self.surfaces.active(i / self.geometry.len(), self.draws[i].surface.as_ref())).flatten();
            let (pipeline, receiver, bind) = match surface {
                Some((gpu, surface)) => (&gpu.receiver, Some(gpu.receiver_bind()), &surface.receiver),
                None if depth => (&self.shadow.depth, None, &binds.depth),
                None => (&self.shadow.main, Some(self.shadow.receiver()), &binds.main),
            };
            if !current.is_some_and(|c| std::ptr::eq(c, pipeline)) {
                current = Some(pipeline);
                commands.push(Command::SetPipeline(pipeline));
                if let Some(receiver) = receiver {
                    commands.push(Command::SetBindGroup(1, receiver));
                }
            }
            commands.extend([
                Command::SetBindGroup(0, bind),
                Command::SetVertexBuffer(0, self.vertices(ready, i)),
                Command::SetIndexBuffer(&geometry.indices),
                Command::DrawIndexed {
                    indices: 0..geometry.count,
                    base_vertex: 0,
                    instances: 0..1,
                },
            ]);
        }
    }
}

fn validate_placement(transform: Matrix4) -> Result<Matrix4, SkinnedRenderError> {
    if orr_model::determinant(transform) <= 0.0 {
        return Err(SkinnedRenderError::InvalidPlacement);
    }
    orr_model::normal_matrix(transform).map_err(|_| SkinnedRenderError::InvalidPlacement)
}

/// Draw-budget validation usable before a GPU renderer or target is created.
pub(crate) fn skinned_draw_count(
    model: &AnimatedModel,
    instance_count: usize,
) -> Result<usize, SkinnedRenderError> {
    let count = instance_count
        .checked_mul(model.source().primitives.len())
        .ok_or(SkinnedRenderError::InstanceLimit)?;
    if instance_count > MAX_SKINNED_INSTANCES || count > MAX_SKINNED_DRAWS {
        return Err(SkinnedRenderError::InstanceLimit);
    }
    Ok(count)
}

/// Validate every pose and placement for one asset without allocating GPU
/// state. This deliberately shares the exact current-deformation bounds path
/// used by `SkinnedModelRenderer::prepare_instances`.
pub(crate) fn validate_skinned_instances(
    model: &AnimatedModel,
    instances: &[SkinnedInstance<'_>],
) -> Result<usize, SkinnedRenderError> {
    let draws = skinned_draw_count(model, instances.len())?;
    for instance in instances {
        instance.validate_for(model)?;
    }
    Ok(draws)
}

/// Checks `instance` with morph `weights` and returns its world bounds.
fn validate_skinned_instance(
    model: &AnimatedModel,
    instance: &SkinnedInstance<'_>,
    weights: &[Vec<f32>],
) -> Result<SkinnedBounds, SkinnedRenderError> {
    validate_placement(instance.transform)?;
    let deformed = model
        .deform_morphed(instance.pose, weights)
        .map_err(SkinnedRenderError::InvalidPose)?;
    let mut bounds = SkinnedBounds {
        min: [f32::INFINITY; 3],
        max: [f32::NEG_INFINITY; 3],
    };
    for primitive in deformed {
        for vertex in primitive.vertices {
            let world = Mat4(instance.transform).transform_point4(vertex.position);
            for (r, value) in world[..3].iter().copied().enumerate() {
                if !value.is_finite() || value.abs() > 1.0e9 {
                    return Err(SkinnedRenderError::InvalidPlacement);
                }
                bounds.min[r] = bounds.min[r].min(value);
                bounds.max[r] = bounds.max[r].max(value);
            }
        }
    }
    Ok(bounds)
}
