//! Yard3D's main viewport. All transforms come from the host snapshot.
//! Selection uses nearest oriented collider bounds, not imported mesh picking.
pub mod gizmo;

use crate::model::{EntityRow, Target};
use orr_bridge::FrameView;
use orr_ecs::Entity;
use orr_render::orr_rhi::{Rhi, TextureFormat, Wgpu};
use orr_render::{Camera3D, OffscreenTarget, RenderList3D, Renderer3D, Settings3D};
use orr_view::{Extractor3, RenderItem3, Shape3, Transform3};

pub const TARGET_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

#[derive(Default)]
pub struct YardFrame {
    pub items: Vec<RenderItem3>,
    pub poses: Vec<(Entity, Transform3)>,
    /// The scene's lights, environment and post-processing (`orr_gfx`
    /// components), read from the same frame. `None` before the first frame.
    pub look: Option<orr_gfx_view::SceneLook>,
    /// Entities with a surface shader (`orr_gfx::Material`), from the same frame.
    pub materials: Vec<orr_gfx_view::MaterialRef>,
    /// Entities with an `orr_gfx::Terrain`, from the same frame.
    pub terrains: Vec<orr_gfx_view::TerrainRef>,
    /// The scene's main camera (`orr_gfx::Camera`) and the drawn entities on
    /// none of its layers, from the same frame.
    pub camera: Option<(orr_gfx_view::CameraLook, Vec<Entity>)>,
    /// The drawn sky (`orr_gfx::Sky`), water surfaces and scatters, from the same frame.
    pub sky: Option<orr_gfx_view::SkyLook>,
    pub waters: Vec<orr_gfx_view::WaterRef>,
    pub scatters: Vec<orr_gfx_view::ScatterRef>,
    /// Each dragon (`orr_games::Dragon`) as its head's path, newest first, and its roll in degrees.
    pub dragons: Vec<(Vec<[f32; 3]>, f32)>,
    /// The entities drawn from a view asset (`orr_gfx::ViewRef`), from the same frame.
    pub view_refs: Vec<ViewRefPlace>,
}

/// An entity with an `orr_gfx::ViewRef`: the id of the view asset it names and where its
/// `orr_gfx::Transform3` puts it. The frame also holds a marker box for it ([`YardFrame::items`]),
/// which stands for it until its model is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewRefPlace {
    pub entity: Entity,
    /// The view asset id; 0 for none.
    pub asset: u64,
    pub translation: [f32; 3],
    /// A unit quaternion, XYZW.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

/// The color of the marker box of an entity that has a `ViewRef` and no model drawn.
const VIEW_REF_MARKER_COLOR: [f32; 3] = [0.62, 0.64, 0.70];

/// The rotation of `orr_gfx::Transform3::rotation` (pitch, yaw, roll in degrees; all zero faces +z,
/// positive pitch turns the entity downward) as a quaternion: roll, then pitch, then yaw.
fn euler_degrees(degrees: [f32; 3]) -> orr_view::Quat {
    let [pitch, yaw, roll] = degrees.map(f32::to_radians);
    let about = |axis: [f32; 3], angle: f32| orr_view::Quat::from_axis_angle(orr_view::Vec3::new(axis[0], axis[1], axis[2]), angle);
    about([0.0, 1.0, 0.0], yaw) * about([1.0, 0.0, 0.0], pitch) * about([0.0, 0.0, 1.0], roll)
}

/// The entities with a `ViewRef` and a `Transform3` that no other extractor draws. Each one is
/// appended to `out` as a marker box of its scale, so it can be seen, picked and selected, and
/// returned with its place. Empty when the game does not register `ViewRef`.
fn view_refs(frame: FrameView<'_>, out: &mut Vec<orr_view::Extracted3>) -> Vec<ViewRefPlace> {
    use orr_gfx::{Transform3 as Placed, ViewRef};
    if !frame.registers::<ViewRef>() || !frame.registers::<Placed>() {
        return Vec::new();
    }
    let drawn: std::collections::BTreeSet<Entity> = out.iter().map(|item| item.entity).collect();
    let mut places = Vec::new();
    for (entity, view_ref) in frame.iter::<ViewRef>() {
        if drawn.contains(&entity) {
            continue;
        }
        let Some(placed) = frame.get::<Placed>(entity) else { continue };
        let v = |p: orr_fp::FPVec3| [orr_view::fp_to_f32(p.x), orr_view::fp_to_f32(p.y), orr_view::fp_to_f32(p.z)];
        let (translation, degrees, scale) = (v(placed.position), v(placed.rotation), v(placed.scale));
        let rotation = euler_degrees(degrees);
        let half = scale.map(|s| (s * 0.5).abs().max(1e-3));
        let mut style = orr_view::Style3::new(Shape3::Box { half }, VIEW_REF_MARKER_COLOR);
        style.layers = orr_gfx_view::layers_of(frame, entity);
        out.push(orr_view::Extracted3 {
            entity,
            transform: Transform3::new(orr_view::Vec3::new(translation[0], translation[1], translation[2]), rotation),
            mode: orr_view::InterpMode::Prediction,
            style,
        });
        places.push(ViewRefPlace { entity, asset: view_ref.asset, translation, rotation: rotation.to_array(), scale });
    }
    places
}

/// The dragons of `frame`: the head, then its trail from the newest point to the oldest.
fn dragons(frame: FrameView<'_>) -> Vec<(Vec<[f32; 3]>, f32)> {
    use orr_sample::dragon::{Dragon, DRAGON_TRAIL};
    if !frame.registers::<Dragon>() {
        return Vec::new();
    }
    let v = |p: orr_fp::FPVec3| [p.x.to_f32(), p.y.to_f32(), p.z.to_f32()];
    frame
        .iter::<Dragon>()
        .map(|(_, d)| {
            let newest = d.next as usize % DRAGON_TRAIL;
            let mut path = vec![v(d.position)];
            path.extend((1..=DRAGON_TRAIL).map(|k| v(d.trail[(newest + DRAGON_TRAIL - k) % DRAGON_TRAIL])));
            (path, d.bank.to_f32())
        })
        .collect()
}

/// The image of each texture slot of a surface shader, from [`Viewport3dGpu::texture_id`].
pub type TextureSlots = [Option<orr_render::TextureId>; orr_render::MAX_SURFACE_TEXTURES];

/// A texture's file and how its pixels are read.
pub type TextureKey = (String, orr_render::TextureKind);

/// How one entity of the frame is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SurfaceChoice {
    /// The built-in material.
    BuiltIn,
    /// A surface shader of the viewport's renderer, with its parameter values
    /// and the image of each texture slot (`None`: the shader's default).
    Shader(orr_render::SurfaceId, [f32; orr_render::MAX_SURFACE_FLOATS], TextureSlots),
    /// The entity names a shader that cannot be used: drawn magenta so the problem shows.
    Broken,
}

/// The color of a shape whose surface shader cannot be used.
pub const BROKEN_SURFACE_COLOR: [f32; 4] = [1.0, 0.0, 1.0, 1.0];

/// Draws a model whose surface shader cannot be used, in [`BROKEN_SURFACE_COLOR`].
#[cfg(feature = "models")]
const BROKEN_MODEL_SURFACE: &str = "fn surface(in: SurfaceInput) -> Surface { var s = default_surface(in); s.albedo = vec3<f32>(1.0, 0.0, 1.0); return s; }";
/// Not a valid shader file name, so it never meets a file's shader.
#[cfg(feature = "models")]
const BROKEN_MODEL_SURFACE_NAME: &str = "(broken)";
impl YardFrame {
    pub fn extract(frame: FrameView<'_>) -> Self {
        let mut extracted = Vec::new();
        orr_sample::yard3d_view::YardExtractor.extract(frame, &mut extracted);
        let view_refs = view_refs(frame, &mut extracted);
        let items: Vec<RenderItem3> = extracted
            .into_iter()
            .map(|item| RenderItem3 {
                entity: item.entity,
                transform: item.transform,
                style: item.style,
            })
            .collect();
        let terrains = orr_gfx_view::terrains(frame);
        // The drawn entities (shapes and terrains) that are on none of the main camera's layers.
        let camera = orr_gfx_view::main_camera(frame).map(|camera| {
            let mut unseen: Vec<Entity> = items.iter().map(|item| item.entity).chain(terrains.iter().map(|t| t.entity)).collect();
            unseen.retain(|e| orr_gfx_view::layers_of(frame, *e) & camera.layers == 0);
            (camera, unseen)
        });
        Self {
            items,
            poses: orr_sample::yard3d_view::editor_body_poses(frame),
            look: Some(orr_gfx_view::scene_look(frame, &orr_sample::yard3d_view::yard_lighting())),
            materials: orr_gfx_view::materials(frame),
            terrains,
            camera,
            sky: orr_gfx_view::sky(frame),
            waters: orr_gfx_view::waters(frame),
            scatters: orr_gfx_view::scatters(frame),
            dragons: dragons(frame),
            view_refs,
        }
    }
    /// The frame drawn with the built-in material for every entity.
    pub fn list(&self, hidden: &[Entity], selected: Option<Entity>) -> RenderList3D {
        self.list_with_surfaces(hidden, selected, &|_| SurfaceChoice::BuiltIn)
    }
    /// The frame with each entity drawn as `surface` chooses.
    pub fn list_with_surfaces(&self, hidden: &[Entity], selected: Option<Entity>, surface: &dyn Fn(Entity) -> SurfaceChoice) -> RenderList3D {
        let mut list = RenderList3D {
            lighting: orr_sample::yard3d_view::yard_lighting(),
            ..RenderList3D::default()
        };
        if let Some(look) = &self.look {
            look.apply(&mut list);
        }
        // Keep the Yard sun's shadow policy. The composed path admits all
        // procedural, static and sampled skinned casters before drawing one
        // shared shadow map for this immutable host frame.
        let visible: Vec<_> = self
            .items
            .iter()
            .copied()
            .filter(|item| !hidden.contains(&item.entity))
            .collect();
        for item in &visible {
            match surface(item.entity) {
                SurfaceChoice::BuiltIn => orr_sample::yard3d_view::fill_list(std::slice::from_ref(item), &mut list),
                SurfaceChoice::Shader(id, params, textures) => list.with_textured_surface(id, params, textures, |list| orr_sample::yard3d_view::fill_list(std::slice::from_ref(item), list)),
                SurfaceChoice::Broken => {
                    let mut broken = *item;
                    broken.style.color = BROKEN_SURFACE_COLOR;
                    broken.style.checker = false;
                    orr_sample::yard3d_view::fill_list(std::slice::from_ref(&broken), &mut list);
                }
            }
        }
        if let Some(item) = self.items.iter().find(|item| Some(item.entity) == selected) {
            let p = item.transform.pos.to_array();
            let r = half_extents(item.style.shape)
                .into_iter()
                .fold(0.0_f32, f32::max)
                * 1.08;
            list.aabb(
                p.map(|v| v - r),
                p.map(|v| v + r),
                2.0,
                [1.0, 0.85, 0.2, 1.0],
            );
        }
        list
    }
    /// The world bounds (min, max) of every collider that stops things. A ground plane is flat.
    pub(crate) fn solids(&self) -> impl Iterator<Item = (Entity, ([f32; 3], [f32; 3]))> + '_ {
        self.items
            .iter()
            .filter(|item| !orr_sample::yard3d_view::is_sensor_style(&item.style))
            .filter(|item| !self.view_refs.iter().any(|place| place.entity == item.entity))
            .map(|item| {
                let mut half = half_extents(item.style.shape);
                if matches!(item.style.shape, Shape3::Plane { .. }) {
                    half[1] = 0.0;
                }
                let rot = item.transform.rot.to_array();
                let axes: [[f32; 3]; 3] = std::array::from_fn(|axis| {
                    orr_render::math3::quat_rotate(rot, std::array::from_fn(|i| if i == axis { half[axis] } else { 0.0 }))
                });
                let reach: [f32; 3] = std::array::from_fn(|i| axes.iter().map(|axis| axis[i].abs()).sum());
                let at = item.transform.pos.to_array();
                (item.entity, (std::array::from_fn(|i| at[i] - reach[i]), std::array::from_fn(|i| at[i] + reach[i])))
            })
    }
    pub fn pick(
        &self,
        camera: &Camera3D,
        pixel: [f32; 2],
        size: (u32, u32),
        rows: &[EntityRow],
    ) -> Option<Target> {
        self.cast(camera, pixel, size, rows).map(|hit| hit.target)
    }

    /// What the ray under `pixel` meets first, and how far away.
    pub fn cast(
        &self,
        camera: &Camera3D,
        pixel: [f32; 2],
        size: (u32, u32),
        rows: &[EntityRow],
    ) -> Option<Hit> {
        let (origin, direction) = camera.screen_ray(pixel, size);
        // A sensor is picked only where no solid is: what it holds stays clickable.
        self.items
            .iter()
            .filter_map(|item| {
                let pos = item.transform.pos.to_array();
                let q = item.transform.rot.to_array();
                let inv = [-q[0], -q[1], -q[2], q[3]];
                let o = orr_render::math3::quat_rotate(
                    inv,
                    std::array::from_fn(|i| origin[i] - pos[i]),
                );
                let d = orr_render::math3::quat_rotate(inv, direction);
                let t = ray_box(o, d, half_extents(item.style.shape))?;
                let target = rows.iter().find(|row| row.entity == item.entity)?.target();
                let sensor = orr_sample::yard3d_view::is_sensor_style(&item.style);
                let floor = ground_offset(item.style.shape).filter(|_| !sensor);
                Some((sensor, Hit { entity: item.entity, target, distance: t, floor }))
            })
            .min_by(|a, b| a.0.cmp(&b.0).then(a.1.distance.total_cmp(&b.1.distance)))
            .map(|(_, hit)| hit)
    }
}

/// One collider proxy under a screen ray.
pub struct Hit {
    pub entity: Entity,
    pub target: Target,
    pub distance: f32,
    /// Set on the ground: how far the face that was hit lies above the drawn surface.
    pub floor: Option<f32>,
}
/// Half the thickness a plane is picked with, above and below its surface.
pub const PLANE_HALF: f32 = 0.025;
/// Half width and depth from which a flat box is taken for the ground.
const GROUND_HALF: f32 = 10.0;
const GROUND_THICKNESS_HALF: f32 = 2.0;

/// The view draws only a floor over 20 m half width as a plane, and the HullYard floor is smaller.
fn ground_offset(shape: Shape3) -> Option<f32> {
    match shape {
        Shape3::Plane { .. } => Some(PLANE_HALF),
        Shape3::Box { half: [x, y, z] } => {
            (x >= GROUND_HALF && z >= GROUND_HALF && y <= GROUND_THICKNESS_HALF).then_some(0.0)
        }
        _ => None,
    }
}

fn half_extents(shape: Shape3) -> [f32; 3] {
    match shape {
        Shape3::Box { half } | Shape3::Hull { half, .. } => half,
        Shape3::Sphere { radius } => [radius; 3],
        Shape3::Capsule {
            half_length,
            radius,
        } => [radius, half_length + radius, radius],
        Shape3::Plane { half_x, half_z } => [half_x, PLANE_HALF, half_z],
    }
}
fn ray_box(o: [f32; 3], d: [f32; 3], half: [f32; 3]) -> Option<f32> {
    let (mut near, mut far) = (0.0_f32, f32::INFINITY);
    for i in 0..3 {
        if d[i].abs() < 1e-7 {
            if o[i].abs() > half[i] {
                return None;
            }
        } else {
            let a = (-half[i] - o[i]) / d[i];
            let b = (half[i] - o[i]) / d[i];
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        }
        if near > far {
            return None;
        }
    }
    near.is_finite().then_some(near)
}

/// Model-bound entities one frame accepts, all kinds together: placements, scene models and
/// animated placements. A frame with more is refused whole.
#[cfg(feature = "models")]
pub const MAX_MODEL_ENTITIES: usize = 256;

#[cfg(feature = "models")]
pub struct ModelPlacement {
    pub entity: Entity,
    pub model: std::sync::Arc<orr_model::StaticModel>,
    pub instance: orr_render::StaticInstance,
}
/// Scene-owned geometry has no ECS identity and must never hide a collider.
#[cfg(feature = "models")]
pub struct SceneModel {
    #[cfg(feature = "mesh-prop-shading")]
    pub shading: Option<Vec<orr_render::MaterialShading>>,
    pub model: std::sync::Arc<orr_model::StaticModel>,
    pub instance: orr_render::StaticInstance,
}
#[cfg(feature = "animated-models")]
pub struct AnimatedPlacement {
    pub entity: Entity,
    pub model: std::sync::Arc<orr_model::animation::AnimatedModel>,
    /// External body-to-world × binding-local TRS. Animated mesh-node
    /// transforms are carried only in `pose` and must not be multiplied here.
    pub instance: orr_model::animation::Matrix4,
    /// Owned sample for this entity at the coherent Yard snapshot time.
    pub pose: orr_model::animation::Pose,
}
#[cfg(feature = "models")]
struct CachedModel {
    model: StaticModelKey,
    renderer: orr_render::ModelRenderer<Wgpu>,
    instances: Vec<orr_render::StaticInstance>,
    /// Library version of each surface shader added to `renderer`, in the
    /// viewport's id order, so the ids match the shape renderer's.
    surface_versions: Vec<u64>,
    /// Library version of each texture added to `renderer`, in the viewport's id order.
    texture_versions: Vec<u64>,
}
/// Private cache identity: explicit tables never alias another appearance or
/// the legacy None policy, even when the immutable mesh Arc is shared.
#[cfg(feature = "models")]
#[derive(Clone)]
struct StaticModelKey {
    model: std::sync::Arc<orr_model::StaticModel>,
    #[cfg(feature = "mesh-prop-shading")]
    shading: Option<Vec<orr_render::MaterialShading>>,
}
#[cfg(feature = "models")]
impl StaticModelKey {
    fn as_ref(&self) -> &orr_model::StaticModel {
        &self.model
    }
    fn matches(&self, other: &Self) -> bool {
        if !std::sync::Arc::ptr_eq(&self.model, &other.model) {
            return false;
        }
        #[cfg(feature = "mesh-prop-shading")]
        if self.shading != other.shading {
            return false;
        }
        true
    }
    fn validate(&self) -> Result<(), String> {
        #[cfg(feature = "mesh-prop-shading")]
        if self
            .shading
            .as_ref()
            .is_some_and(|values| values.len() != self.model.source().materials.len())
        {
            return Err("Viewport shading table must match every model material slot".into());
        }
        Ok(())
    }
    fn renderer(
        &self,
        rhi: Wgpu,
        format: orr_render::orr_rhi::TextureFormat,
    ) -> Result<orr_render::ModelRenderer<Wgpu>, String> {
        #[cfg(feature = "mesh-prop-shading")]
        if let Some(shading) = &self.shading {
            return orr_render::ModelRenderer::new_with_materials(
                rhi,
                format,
                (*self.model).clone(),
                shading,
            )
            .map_err(|error| error.to_string());
        }
        orr_render::ModelRenderer::new(rhi, format, (*self.model).clone())
            .map_err(|error| error.to_string())
    }
}
#[cfg(feature = "models")]
type StaticGroups = Vec<(StaticModelKey, Vec<orr_render::StaticInstance>)>;
#[cfg(feature = "models")]
fn static_groups(
    placements: &[ModelPlacement],
    scene: &[SceneModel],
) -> Result<StaticGroups, String> {
    let mut groups: StaticGroups = Vec::new();
    let entity = placements.iter().map(|p| {
        (
            StaticModelKey {
                model: p.model.clone(),
                #[cfg(feature = "mesh-prop-shading")]
                shading: None,
            },
            p.instance,
        )
    });
    let scene = scene.iter().map(|p| {
        (
            StaticModelKey {
                model: p.model.clone(),
                #[cfg(feature = "mesh-prop-shading")]
                shading: p.shading.clone(),
            },
            p.instance,
        )
    });
    for (key, instance) in entity.chain(scene) {
        key.validate()?;
        if let Some((_, instances)) = groups.iter_mut().find(|(cached, _)| cached.matches(&key)) {
            instances.push(instance);
        } else {
            if groups.len() >= 8 {
                return Err("Viewport supports at most eight distinct model assets".into());
            }
            groups.push((key, vec![instance]));
        }
    }
    Ok(groups)
}
/// The entity of each instance of the group `key`, in the order
/// [`static_groups`] gives the instances: entity placements, then scene models.
#[cfg(feature = "models")]
fn group_entities(key: &StaticModelKey, placements: &[ModelPlacement], scene: &[SceneModel]) -> Vec<Option<Entity>> {
    let entities = placements.iter().filter(|p| {
        key.matches(&StaticModelKey {
            model: p.model.clone(),
            #[cfg(feature = "mesh-prop-shading")]
            shading: None,
        })
    });
    let scene = scene.iter().filter(|p| {
        key.matches(&StaticModelKey {
            model: p.model.clone(),
            #[cfg(feature = "mesh-prop-shading")]
            shading: p.shading.clone(),
        })
    });
    entities.map(|p| Some(p.entity)).chain(scene.map(|_| None)).collect()
}
#[cfg(all(test, feature = "mesh-prop-shading"))]
#[path = "viewport3d/prop_shading_tests.rs"]
mod prop_shading_tests;
#[cfg(feature = "animated-models")]
struct CachedAnimatedModel {
    model: std::sync::Arc<orr_model::animation::AnimatedModel>,
    renderer: orr_render::SkinnedModelRenderer<Wgpu>,
    /// Library versions of the surface shaders and textures added to `renderer`, as in [`CachedModel`].
    surface_versions: Vec<u64>,
    texture_versions: Vec<u64>,
}

/// A model renderer that takes the viewport's surface shaders and textures.
#[cfg(feature = "models")]
trait SurfaceTarget {
    fn add_surface(&mut self, shader: &orr_render::SurfaceShader);
    fn replace_surface(&mut self, id: orr_render::SurfaceId, shader: &orr_render::SurfaceShader);
    fn add_texture(&mut self, texture: &orr_render::SurfaceTexture);
    fn replace_texture(&mut self, id: orr_render::TextureId, texture: &orr_render::SurfaceTexture);
    fn set_instance_surfaces(&mut self, surfaces: &[Option<orr_render::ModelSurface>], time: f32);
}

#[cfg(feature = "models")]
impl SurfaceTarget for orr_render::ModelRenderer<Wgpu> {
    fn add_surface(&mut self, shader: &orr_render::SurfaceShader) {
        orr_render::ModelRenderer::add_surface(self, shader);
    }
    fn replace_surface(&mut self, id: orr_render::SurfaceId, shader: &orr_render::SurfaceShader) {
        orr_render::ModelRenderer::replace_surface(self, id, shader);
    }
    fn add_texture(&mut self, texture: &orr_render::SurfaceTexture) {
        orr_render::ModelRenderer::add_texture(self, texture);
    }
    fn replace_texture(&mut self, id: orr_render::TextureId, texture: &orr_render::SurfaceTexture) {
        orr_render::ModelRenderer::replace_texture(self, id, texture);
    }
    fn set_instance_surfaces(&mut self, surfaces: &[Option<orr_render::ModelSurface>], time: f32) {
        orr_render::ModelRenderer::set_instance_surfaces(self, surfaces, time);
    }
}

#[cfg(feature = "animated-models")]
impl SurfaceTarget for orr_render::SkinnedModelRenderer<Wgpu> {
    fn add_surface(&mut self, shader: &orr_render::SurfaceShader) {
        orr_render::SkinnedModelRenderer::add_surface(self, shader);
    }
    fn replace_surface(&mut self, id: orr_render::SurfaceId, shader: &orr_render::SurfaceShader) {
        orr_render::SkinnedModelRenderer::replace_surface(self, id, shader);
    }
    fn add_texture(&mut self, texture: &orr_render::SurfaceTexture) {
        orr_render::SkinnedModelRenderer::add_texture(self, texture);
    }
    fn replace_texture(&mut self, id: orr_render::TextureId, texture: &orr_render::SurfaceTexture) {
        orr_render::SkinnedModelRenderer::replace_texture(self, id, texture);
    }
    fn set_instance_surfaces(&mut self, surfaces: &[Option<orr_render::ModelSurface>], time: f32) {
        orr_render::SkinnedModelRenderer::set_instance_surfaces(self, surfaces, time);
    }
}

/// Brings `renderer` up to the viewport's shaders and textures, in the
/// viewport's id order, then gives it the surface of each instance.
/// `versions` are the shader and texture versions it already has.
#[cfg(feature = "models")]
#[allow(clippy::too_many_arguments)]
fn sync_surfaces(
    renderer: &mut impl SurfaceTarget,
    versions: (&mut Vec<u64>, &mut Vec<u64>),
    surfaces: &[(String, u64, orr_render::SurfaceShader)],
    textures: &[(TextureKey, u64, std::sync::Arc<orr_render::SurfaceTexture>)],
    entities: &[Option<Entity>],
    choices: &[(Entity, SurfaceChoice)],
    broken: Option<orr_render::SurfaceId>,
    time: f32,
) {
    let (surface_versions, texture_versions) = versions;
    for (index, (_, version, shader)) in surfaces.iter().enumerate() {
        match surface_versions.get(index) {
            None => {
                renderer.add_surface(shader);
                surface_versions.push(*version);
            }
            Some(known) if known != version => {
                renderer.replace_surface(orr_render::SurfaceId(index as u32), shader);
                surface_versions[index] = *version;
            }
            Some(_) => {}
        }
    }
    for (index, (_, version, texture)) in textures.iter().enumerate() {
        match texture_versions.get(index) {
            None => {
                renderer.add_texture(texture);
                texture_versions.push(*version);
            }
            Some(known) if known != version => {
                renderer.replace_texture(orr_render::TextureId(index as u32), texture);
                texture_versions[index] = *version;
            }
            Some(_) => {}
        }
    }
    let uses: Vec<Option<orr_render::ModelSurface>> = entities
        .iter()
        .map(|entity| {
            let entity = (*entity)?;
            let at = choices.binary_search_by_key(&(entity.index, entity.version), |(e, _)| (e.index, e.version)).ok()?;
            match choices[at].1 {
                SurfaceChoice::BuiltIn => None,
                SurfaceChoice::Shader(surface, params, textures) => Some(orr_render::ModelSurface { surface, params, textures }),
                SurfaceChoice::Broken => broken.map(|surface| orr_render::ModelSurface::new(surface, [0.0; orr_render::MAX_SURFACE_FLOATS])),
            }
        })
        .collect();
    renderer.set_instance_surfaces(&uses, time);
}
#[cfg(feature = "animated-models")]
type AnimatedGroup = (
    std::sync::Arc<orr_model::animation::AnimatedModel>,
    Vec<(orr_model::animation::Pose, orr_model::animation::Matrix4)>,
);
/// Production offscreen renderer, also used verbatim by mandatory GPU tests.
pub struct Viewport3dGpu {
    #[cfg(feature = "models")]
    point_light: orr_render::PointLightSettings,
    target: OffscreenTarget<Wgpu>,
    renderer: Renderer3D<Wgpu>,
    /// The game whose hull meshes `renderer` holds.
    hull_game: Option<crate::game::EditorGame>,
    /// Surface shaders added to `renderer`, in id order, one per name: name, library version, shader.
    surfaces: Vec<(String, u64, orr_render::SurfaceShader)>,
    /// Textures added to `renderer`, in id order, one per file and kind: key, library version, image.
    textures: Vec<(TextureKey, u64, std::sync::Arc<orr_render::SurfaceTexture>)>,
    /// How each model entity is drawn next, sorted by entity, and the clock its shaders read.
    #[cfg(feature = "models")]
    model_surfaces: (Vec<(Entity, SurfaceChoice)>, f32),
    /// Sky, water and vegetation for the outdoor pass, and its clock.
    #[cfg(feature = "outdoor")]
    outdoor: (orr_scenery::passes::OutdoorScene, f32),
    /// Dragons for the dragon pass.
    #[cfg(feature = "outdoor")]
    dragons: Vec<orr_scenery::dragon::DragonLook>,
    /// Advances only when an accepted frame changes every scene pipeline format.
    pipeline_generation: u64,
    #[cfg(feature = "models")]
    imported: orr_render::ImportedSceneRenderer<Wgpu>,
    #[cfg(feature = "models")]
    models: Vec<CachedModel>,
    #[cfg(feature = "animated-models")]
    animated_models: Vec<CachedAnimatedModel>,
}
impl Viewport3dGpu {
    pub fn new(rhi: &Wgpu, size: (u32, u32)) -> Self {
        Self {
            #[cfg(feature = "models")]
            point_light: orr_render::PointLightSettings::default(),
            target: OffscreenTarget::new(rhi, size.0, size.1, TARGET_FORMAT),
            renderer: Renderer3D::with_settings(rhi.clone(), TARGET_FORMAT, Settings3D::LOW),
            hull_game: None,
            surfaces: Vec::new(),
            textures: Vec::new(),
            #[cfg(feature = "models")]
            model_surfaces: (Vec::new(), 0.0),
            #[cfg(feature = "outdoor")]
            outdoor: (Default::default(), 0.0),
            #[cfg(feature = "outdoor")]
            dragons: Vec::new(),
            pipeline_generation: 0,
            #[cfg(feature = "models")]
            imported: {
                #[cfg_attr(not(feature = "outdoor"), allow(unused_mut))]
                let mut imported = orr_render::ImportedSceneRenderer::new(rhi.clone(), TARGET_FORMAT).expect("color format");
                // Sky, water and vegetation of the scene draw as one added pass.
                #[cfg(feature = "outdoor")]
                imported.add_pass(Box::new(orr_scenery::passes::OutdoorPass::new(rhi))).expect("the first pass");
                #[cfg(feature = "outdoor")]
                imported.add_pass(Box::new(orr_scenery::dragon::DragonPass::new(rhi))).expect("the second pass");
                imported
            },
            #[cfg(feature = "models")]
            models: Vec::new(),
            #[cfg(feature = "animated-models")]
            animated_models: Vec::new(),
        }
    }
    /// The renderer's id of the shader named `shader.name()`. The first time a
    /// name is asked for, the shader is added; when the library has a newer
    /// version of it, the shader is replaced under the same id. So saving a
    /// shader file many times keeps one pipeline per name.
    pub fn surface_id(&mut self, shader: &orr_render::SurfaceShader, version: u64) -> orr_render::SurfaceId {
        if let Some(index) = self.surfaces.iter().position(|(name, _, _)| name == shader.name()) {
            let id = orr_render::SurfaceId(index as u32);
            if self.surfaces[index].1 != version {
                self.renderer.replace_surface(id, shader);
                self.surfaces[index] = (shader.name().to_string(), version, shader.clone());
            }
            return id;
        }
        let id = self.renderer.add_surface(shader);
        self.surfaces.push((shader.name().to_string(), version, shader.clone()));
        debug_assert_eq!(id.0 as usize, self.surfaces.len() - 1);
        id
    }
    /// The renderer's id of the image `key`, added the first time and replaced
    /// under the same id when the library has a newer version, like [`Self::surface_id`].
    pub fn texture_id(&mut self, key: &TextureKey, version: u64, texture: &std::sync::Arc<orr_render::SurfaceTexture>) -> orr_render::TextureId {
        if let Some(index) = self.textures.iter().position(|(k, _, _)| k == key) {
            let id = orr_render::TextureId(index as u32);
            if self.textures[index].1 != version {
                self.renderer.replace_texture(id, texture);
                self.textures[index] = (key.clone(), version, texture.clone());
            }
            return id;
        }
        let id = self.renderer.add_texture(texture);
        self.textures.push((key.clone(), version, texture.clone()));
        debug_assert_eq!(id.0 as usize, self.textures.len() - 1);
        id
    }
    /// How the model entities are drawn from the next frame on, with the
    /// clock in seconds that their shaders read. An entity left out keeps the
    /// built-in look; ids come from [`Self::surface_id`].
    #[cfg(feature = "models")]
    pub fn set_model_surfaces(&mut self, mut choices: Vec<(Entity, SurfaceChoice)>, time: f32) {
        choices.sort_unstable_by_key(|(entity, _)| (entity.index, entity.version));
        self.model_surfaces = (choices, time);
    }
    /// The sky, water and vegetation the outdoor pass draws from the next frame on.
    #[cfg(feature = "outdoor")]
    pub fn set_outdoor(&mut self, scene: orr_scenery::passes::OutdoorScene, time: f32) {
        self.outdoor = (scene, time);
    }
    /// The dragons the dragon pass draws from the next frame on.
    #[cfg(feature = "outdoor")]
    pub fn set_dragons(&mut self, dragons: Vec<orr_scenery::dragon::DragonLook>) {
        self.dragons = dragons;
    }
    /// Cascades of the sun shadow from the next frame on, 1 to 4.
    #[cfg(feature = "models")]
    pub fn set_shadow_cascades(&mut self, cascades: u32) {
        self.imported.shadow_cascades = cascades.clamp(1, orr_render::MAX_SHADOW_CASCADES);
    }
    /// Softness of the sun shadow edge (1 is the engine's own filter) and the
    /// distance where the nearest cascade ends (0 keeps the engine's split), from the next frame on.
    #[cfg(feature = "models")]
    pub fn set_shadow_tuning(&mut self, softness: f32, sharp_range: f32) {
        self.imported.shadow_softness = softness;
        self.imported.shadow_sharp_range = sharp_range;
    }
    /// The id of the magenta shader that marks a model with an unusable shader.
    #[cfg(feature = "models")]
    fn broken_model_surface(&mut self) -> orr_render::SurfaceId {
        if let Some(index) = self.surfaces.iter().position(|(name, _, _)| name == BROKEN_MODEL_SURFACE_NAME) {
            return orr_render::SurfaceId(index as u32);
        }
        let shader = orr_render::SurfaceShader::compile(BROKEN_MODEL_SURFACE_NAME, BROKEN_MODEL_SURFACE).expect("the engine's own shader compiles");
        self.surface_id(&shader, 0)
    }
    /// Gives every cached model renderer the viewport's surface shaders and
    /// the surface of each of its instances. `entities` holds the entity of
    /// each instance of each cached model, in the same order.
    #[cfg(feature = "models")]
    fn apply_model_surfaces(&mut self, entities: &[Vec<Option<Entity>>]) {
        let uses_broken = self.model_surfaces.0.iter().any(|(_, choice)| *choice == SurfaceChoice::Broken);
        let broken = uses_broken.then(|| self.broken_model_surface());
        let (choices, time) = &self.model_surfaces;
        for (entry, entities) in self.models.iter_mut().zip(entities) {
            sync_surfaces(&mut entry.renderer, (&mut entry.surface_versions, &mut entry.texture_versions), &self.surfaces, &self.textures, entities, choices, broken, *time);
        }
    }
    #[cfg(feature = "models")]
    pub fn set_point_light_settings(&mut self, settings: orr_render::PointLightSettings) -> Result<(), String> {
        settings.validate().map_err(|e| e.to_string())?;
        self.point_light = settings;
        Ok(())
    }
    /// Uploads the hull meshes of `game`; a repeated call for the same game does nothing.
    pub fn set_game_hulls(&mut self, game: crate::game::EditorGame) {
        if self.hull_game != Some(game) {
            self.renderer.set_hull_meshes(&game.hull_meshes());
            self.hull_game = Some(game);
        }
    }
    pub fn target(&self) -> &OffscreenTarget<Wgpu> {
        &self.target
    }
    pub fn read_rgba8(&self) -> Vec<u8> {
        self.target.read_rgba8()
    }
    pub fn adapter_name(&self) -> String {
        self.renderer.rhi().adapter_name()
    }
    /// Format of all current scene pipelines. The presented texture remains UNORM.
    pub fn scene_format(&self) -> TextureFormat {
        self.renderer.format()
    }
    pub fn pipeline_generation(&self) -> u64 {
        self.pipeline_generation
    }
    #[cfg(feature = "models")]
    pub fn post_process_settings(&self) -> orr_render::PostProcessSettings {
        self.imported.post_process
    }
    #[cfg(feature = "models")]
    pub fn read_hdr_rgba(&self) -> Option<Vec<[f32; 4]>> {
        self.imported.read_hdr_rgba()
    }
    /// Tightly packed little-endian RGBA16F scene bytes for portable diagnostics.
    #[cfg(feature = "models")]
    pub fn read_hdr_rgba16f(&self) -> Option<Vec<u8>> {
        self.imported
            .hdr_scene_texture()
            .map(|texture| self.renderer.rhi().read_texture(texture))
    }
    #[cfg(feature = "models")]
    pub fn post_process_size(&self) -> Option<(u32, u32)> {
        self.imported.post_process_size()
    }
    #[cfg(feature = "models")]
    pub fn post_process_generation(&self) -> u64 {
        self.imported.post_process_generation()
    }
    #[cfg(feature = "models")]
    pub fn post_process_allocated_bytes(&self) -> u64 {
        self.imported.post_process_allocated_bytes()
    }
    /// Asset counts expose the admitted cache, never a rejected partial frame.
    #[cfg(feature = "models")]
    pub fn model_cache_counts(&self) -> (usize, usize) {
        #[cfg(feature = "animated-models")]
        return (self.models.len(), self.animated_models.len());
        #[cfg(not(feature = "animated-models"))]
        (self.models.len(), 0)
    }

    #[cfg(feature = "animated-models")]
    pub fn animated_bounds(&self) -> Vec<Vec<orr_render::SkinnedBounds>> {
        self.animated_models
            .iter()
            .map(|entry| entry.renderer.bounds().to_vec())
            .collect()
    }

    #[cfg(not(feature = "models"))]
    pub fn render(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
    ) -> Result<(), String> {
        self.target.resize(size.0, size.1);
        self.renderer
            .draw(self.target.render_view(), size, list, camera);
        Ok(())
    }
    #[cfg(feature = "models")]
    pub fn render(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
    ) -> Result<(), String> {
        self.render_post_processed(size, list, camera, placements, self.post_process_settings())
    }

    /// Admit the complete next frame and its output policy before changing any cache.
    #[cfg(feature = "models")]
    pub fn render_post_processed(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        settings: orr_render::PostProcessSettings,
    ) -> Result<(), String> {
        self.render_composed(
            size,
            list,
            camera,
            placements,
            &[],
            #[cfg(feature = "animated-models")]
            &[],
            settings,
            #[cfg(feature = "irradiance-probes")]
            None,
        )
    }

    #[cfg(feature = "animated-models")]
    pub fn render_mixed(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        animated_placements: &[AnimatedPlacement],
    ) -> Result<(), String> {
        self.render_mixed_post_processed(
            size,
            list,
            camera,
            placements,
            animated_placements,
            self.post_process_settings(),
        )
    }

    #[cfg(feature = "animated-models")]
    pub fn render_mixed_post_processed(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        animated_placements: &[AnimatedPlacement],
        settings: orr_render::PostProcessSettings,
    ) -> Result<(), String> {
        self.render_composed(
            size,
            list,
            camera,
            placements,
            &[],
            animated_placements,
            settings,
            #[cfg(feature = "irradiance-probes")]
            None,
        )
    }

    /// Render one fully admitted frame with an optional view-only irradiance grid.
    /// Grid validation precedes resizing, cache creation and all GPU writes.
    #[cfg(feature = "irradiance-probes")]
    #[allow(clippy::too_many_arguments)] // One coherent composed frame plus its view-only policy.
    pub fn render_irradiance(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        #[cfg(feature = "animated-models")] animated_placements: &[AnimatedPlacement],
        settings: orr_render::PostProcessSettings,
        grid: Option<&orr_render::IrradianceGrid>,
    ) -> Result<(), String> {
        self.render_composed(size, list, camera, placements, &[],
            #[cfg(feature = "animated-models")] animated_placements,
            settings, grid)
    }

    #[cfg(feature = "irradiance-probes")]
    pub fn irradiance(&self) -> Option<&orr_render::IrradianceGrid> {
        self.imported.irradiance.as_ref()
    }

    /// Persistent probe payload, excluding existing renderer uniforms and driver overhead.
    #[cfg(feature = "irradiance-probes")]
    pub fn irradiance_uniform_bytes(&self) -> usize {
        let (static_count, animated_count) = self.model_cache_counts();
        (2 + static_count + animated_count) * std::mem::size_of::<orr_render::IrradianceUniform>()
    }

    /// Compose scene-owned static geometry with entity models in the same depth/shadow pass.
    #[cfg(any(feature = "terrain", feature = "mesh-navigation"))]
    #[allow(clippy::too_many_arguments)]
    pub fn render_scene(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        scene_models: &[SceneModel],
        #[cfg(feature = "animated-models")] animated_placements: &[AnimatedPlacement],
        settings: orr_render::PostProcessSettings,
        #[cfg(feature = "irradiance-probes")] grid: Option<&orr_render::IrradianceGrid>,
    ) -> Result<(), String> {
        self.render_composed(size, list, camera, placements, scene_models,
            #[cfg(feature = "animated-models")] animated_placements,
            settings,
            #[cfg(feature = "irradiance-probes")] grid)
    }

    #[cfg(feature = "models")]
    #[allow(clippy::too_many_arguments)] // Keep all admission inputs in one transaction.
    fn render_composed(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        scene_models: &[SceneModel],
        #[cfg(feature = "animated-models")] animated_placements: &[AnimatedPlacement],
        settings: orr_render::PostProcessSettings,
        #[cfg(feature = "irradiance-probes")] grid: Option<&orr_render::IrradianceGrid>,
    ) -> Result<(), String> {
        #[cfg(feature = "irradiance-probes")]
        if let Some(grid) = grid { grid.validate()?; }
        #[cfg(feature = "animated-models")]
        let entity_count = placements
            .len()
            .checked_add(animated_placements.len())
            .ok_or("Viewport model entity limit exceeded")?;
        #[cfg(not(feature = "animated-models"))]
        let entity_count = placements.len();
        let entity_count = entity_count.checked_add(scene_models.len()).ok_or("Viewport static input limit exceeded")?;
        if entity_count > MAX_MODEL_ENTITIES {
            return Err(format!("Viewport supports at most {MAX_MODEL_ENTITIES} model-bound entities"));
        }

        // Immutable appearance identity includes both model Arc and shading.
        // All table and count admission happens before any GPU/cache mutation.
        let groups = static_groups(placements, scene_models)?;

        #[cfg(feature = "animated-models")]
        let mut animated_groups: Vec<AnimatedGroup> = Vec::new();
        #[cfg(feature = "animated-models")]
        for placement in animated_placements {
            if let Some((_, instances)) = animated_groups
                .iter_mut()
                .find(|(model, _)| std::sync::Arc::ptr_eq(model, &placement.model))
            {
                instances.push((placement.pose.clone(), placement.instance));
            } else {
                if groups.len() + animated_groups.len() >= 8 {
                    return Err("Viewport supports at most eight distinct model assets".into());
                }
                animated_groups.push((
                    placement.model.clone(),
                    vec![(placement.pose.clone(), placement.instance)],
                ));
            }
        }
        #[cfg(feature = "animated-models")]
        if groups.len() + animated_groups.len() > 8 {
            return Err("Viewport supports at most eight distinct model assets".into());
        }
        #[cfg(not(feature = "animated-models"))]
        if groups.len() > 8 {
            return Err("Viewport supports at most eight distinct model assets".into());
        }

        let prepared: Vec<_> = groups
            .iter()
            .map(|(model, instances)| (model.as_ref(), instances.as_slice()))
            .collect();
        #[cfg(feature = "animated-models")]
        let skinned_instances: Vec<Vec<orr_render::SkinnedInstance<'_>>> = animated_groups
            .iter()
            .map(|(_, instances)| {
                instances
                    .iter()
                    .map(|(pose, transform)| orr_render::SkinnedInstance {
                        pose,
                        transform: *transform,
                    })
                    .collect()
            })
            .collect();
        #[cfg(feature = "animated-models")]
        let prepared_skinned: Vec<_> = animated_groups
            .iter()
            .zip(&skinned_instances)
            .map(|((model, _), instances)| (model.as_ref(), instances.as_slice()))
            .collect();
        // Preflight must see retained HDR resources to account for old + new
        // allocation budgets on resize. Restore the policy even on rejection.
        #[cfg(feature = "irradiance-probes")]
        let previous_grid = std::mem::replace(&mut self.imported.irradiance, grid.cloned());
        let previous_settings = self.imported.post_process;
        self.imported.post_process = settings;
        #[cfg(feature = "animated-models")]
        let admission = self
            .imported
            .preflight_mixed(
                size,
                camera,
                &list.lighting,
                &self.point_light,
                list,
                &prepared,
                &prepared_skinned,
            )
            .map_err(|e| e.to_string());
        #[cfg(not(feature = "animated-models"))]
        let admission = self
            .imported
            .preflight(
                size,
                camera,
                &list.lighting,
                &self.point_light,
                list,
                &prepared,
            )
            .map_err(|e| e.to_string());
        self.imported.post_process = previous_settings;
        #[cfg(feature = "irradiance-probes")]
        { self.imported.irradiance = previous_grid; }
        admission?;

        let format = if settings.enabled {
            TextureFormat::Rgba16Float
        } else {
            TARGET_FORMAT
        };
        let format_changed = self.renderer.format() != format;
        let rhi = self.renderer.rhi().clone();
        // Construct all missing/format-specific renderers off to the side. If an
        // upload fails, no admitted model cache, target, bounds or policy changed.
        let replacement_renderer =
            format_changed.then(|| Renderer3D::with_settings(rhi.clone(), format, Settings3D::LOW));
        let mut new_models = Vec::new();
        for (model, _) in &groups {
            if format_changed
                || !self
                    .models
                    .iter()
                    .any(|entry| entry.model.matches(model))
            {
                new_models.push(CachedModel {
                    model: model.clone(),
                    renderer: model.renderer(rhi.clone(), format)?,
                    instances: Vec::new(),
                    surface_versions: Vec::new(),
                    texture_versions: Vec::new(),
                });
            }
        }
        #[cfg(feature = "animated-models")]
        let mut new_animated = Vec::new();
        #[cfg(feature = "animated-models")]
        for (model, _) in &animated_groups {
            if format_changed
                || !self
                    .animated_models
                    .iter()
                    .any(|entry| std::sync::Arc::ptr_eq(&entry.model, model))
            {
                new_animated.push(CachedAnimatedModel {
                    model: model.clone(),
                    renderer: orr_render::SkinnedModelRenderer::new(
                        rhi.clone(),
                        format,
                        (**model).clone(),
                    )
                    .map_err(|error| error.to_string())?,
                    surface_versions: Vec::new(),
                    texture_versions: Vec::new(),
                });
            }
        }
        if let Some(renderer) = replacement_renderer {
            self.renderer = renderer;
            if let Some(game) = self.hull_game {
                self.renderer.set_hull_meshes(&game.hull_meshes());
            }
            // The new renderer gets the same surface shaders in the same order, so their ids stay valid.
            for (_, _, shader) in &self.surfaces {
                self.renderer.add_surface(shader);
            }
            for (_, _, texture) in &self.textures {
                self.renderer.add_texture(texture);
            }
            self.models.clear();
            #[cfg(feature = "animated-models")]
            self.animated_models.clear();
            self.pipeline_generation += 1;
        }
        self.models.extend(new_models);
        let mut ordered = Vec::with_capacity(groups.len());
        for (model, instances) in &groups {
            let index = self
                .models
                .iter()
                .position(|entry| entry.model.matches(model))
                .expect("admitted static cache");
            let mut entry = self.models.swap_remove(index);
            entry.instances.clone_from(instances);
            ordered.push(entry);
        }
        self.models = ordered;
        let entities: Vec<Vec<Option<Entity>>> = groups.iter().map(|(model, _)| group_entities(model, placements, scene_models)).collect();
        self.apply_model_surfaces(&entities);
        #[cfg(feature = "animated-models")]
        {
            self.animated_models.extend(new_animated);
            let mut ordered = Vec::with_capacity(animated_groups.len());
            for (model, _) in &animated_groups {
                let index = self
                    .animated_models
                    .iter()
                    .position(|entry| std::sync::Arc::ptr_eq(&entry.model, model))
                    .expect("admitted animated cache");
                ordered.push(self.animated_models.swap_remove(index));
            }
            self.animated_models = ordered;
            // Each skinned instance is one placement, in placement order within its model.
            let entities: Vec<Vec<Option<Entity>>> = animated_groups
                .iter()
                .map(|(model, _)| animated_placements.iter().filter(|p| std::sync::Arc::ptr_eq(&p.model, model)).map(|p| Some(p.entity)).collect())
                .collect();
            let uses_broken = self.model_surfaces.0.iter().any(|(_, choice)| *choice == SurfaceChoice::Broken);
            let broken = uses_broken.then(|| self.broken_model_surface());
            let (choices, time) = &self.model_surfaces;
            for (entry, entities) in self.animated_models.iter_mut().zip(&entities) {
                sync_surfaces(&mut entry.renderer, (&mut entry.surface_versions, &mut entry.texture_versions), &self.surfaces, &self.textures, entities, choices, broken, *time);
            }
        }
        #[cfg(feature = "outdoor")]
        {
            let rhi = self.renderer.rhi().clone();
            let (scene, time) = &self.outdoor;
            if let Some(pass) = self.imported.pass_mut::<orr_scenery::passes::OutdoorPass<Wgpu>>() {
                pass.set_scene(&rhi, scene);
                pass.set_time(*time);
            }
            let dragons = std::mem::take(&mut self.dragons);
            if let Some(pass) = self.imported.pass_mut::<orr_scenery::dragon::DragonPass<Wgpu>>() {
                pass.set_dragons(dragons);
            }
        }
        self.imported.post_process = settings;
        // The scene's lights reach every batch: procedural shapes, models and skinned models.
        self.imported.scene_lights = list.scene_lights;
        self.imported.decals.clone_from(&list.decals);
        #[cfg(feature = "irradiance-probes")]
        { self.imported.irradiance = grid.cloned(); }
        self.target.resize(size.0, size.1);
        let mut batches = vec![orr_render::ImportedBatch::Procedural {
            renderer: &mut self.renderer,
            list,
        }];
        for entry in &mut self.models {
            batches.push(orr_render::ImportedBatch::StaticInstances {
                renderer: &mut entry.renderer,
                instances: &entry.instances,
            });
        }
        #[cfg(feature = "animated-models")]
        for (entry, instances) in self.animated_models.iter_mut().zip(&skinned_instances) {
            batches.push(orr_render::ImportedBatch::Skinned {
                renderer: &mut entry.renderer,
                instances,
            });
        }
        self.imported
            .draw(
                orr_render::ImportedSceneTarget {
                    view: self.target.render_view(),
                    size,
                    format: TARGET_FORMAT,
                    sample_count: 1,
                },
                camera,
                &list.lighting,
                &self.point_light,
                &mut batches,
            )
            .map_err(|e| e.to_string())
    }
}
pub struct GpuViewport3d {
    gpu: Viewport3dGpu,
    state: egui_wgpu::RenderState,
    id: egui::TextureId,
    generation: u64,
    has_frame: bool,
}
impl GpuViewport3d {
    pub fn new(state: &egui_wgpu::RenderState, size: (u32, u32)) -> Self {
        Self::with_hdr_support(state, size, true)
    }
    /// `false` deliberately narrows the viewport capability; it cannot enable
    /// HDR on an unsupported adapter or change the underlying device.
    pub fn with_hdr_support(
        state: &egui_wgpu::RenderState,
        size: (u32, u32),
        allow_hdr: bool,
    ) -> Self {
        let rhi = Wgpu::from_parts(
            state.instance.clone(),
            state.adapter.clone(),
            state.device.clone(),
            state.queue.clone(),
        );
        let rhi = if allow_hdr {
            rhi
        } else {
            rhi.without_hdr_support()
        };
        let gpu = Viewport3dGpu::new(&rhi, size);
        let id = state.renderer.write().register_native_texture(
            &state.device,
            gpu.target().sample_view(),
            egui_wgpu::wgpu::FilterMode::Linear,
        );
        Self {
            generation: gpu.target().generation(),
            has_frame: false,
            gpu,
            state: state.clone(),
            id,
        }
    }
    pub fn last_texture(&self) -> Option<egui::TextureId> {
        self.has_frame.then_some(self.id)
    }

    #[cfg(feature = "models")]
    pub fn set_point_light_settings(&mut self, settings: orr_render::PointLightSettings) -> Result<(), String> {
        self.gpu.set_point_light_settings(settings)
    }
    pub fn gpu(&self) -> &Viewport3dGpu {
        &self.gpu
    }
    /// See [`Viewport3dGpu::texture_id`].
    pub fn texture_id(&mut self, key: &TextureKey, version: u64, texture: &std::sync::Arc<orr_render::SurfaceTexture>) -> orr_render::TextureId {
        self.gpu.texture_id(key, version, texture)
    }
    /// See [`Viewport3dGpu::surface_id`].
    pub fn surface_id(&mut self, shader: &orr_render::SurfaceShader, version: u64) -> orr_render::SurfaceId {
        self.gpu.surface_id(shader, version)
    }
    #[cfg(feature = "models")]
    pub fn set_model_surfaces(&mut self, choices: Vec<(Entity, SurfaceChoice)>, time: f32) {
        self.gpu.set_model_surfaces(choices, time);
    }
    #[cfg(feature = "outdoor")]
    pub fn set_outdoor(&mut self, scene: orr_scenery::passes::OutdoorScene, time: f32) {
        self.gpu.set_outdoor(scene, time);
    }
    #[cfg(feature = "outdoor")]
    pub fn set_dragons(&mut self, dragons: Vec<orr_scenery::dragon::DragonLook>) {
        self.gpu.set_dragons(dragons);
    }
    /// See [`Viewport3dGpu::set_game_hulls`].
    pub fn set_game_hulls(&mut self, game: crate::game::EditorGame) {
        self.gpu.set_game_hulls(game);
    }
    /// See [`Viewport3dGpu::set_shadow_cascades`].
    #[cfg(feature = "models")]
    pub fn set_shadow_cascades(&mut self, cascades: u32) {
        self.gpu.set_shadow_cascades(cascades);
    }
    /// See [`Viewport3dGpu::set_shadow_tuning`].
    #[cfg(feature = "models")]
    pub fn set_shadow_tuning(&mut self, softness: f32, sharp_range: f32) {
        self.gpu.set_shadow_tuning(softness, sharp_range);
    }
    #[cfg(feature = "models")]
    pub fn render_post_processed(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        settings: orr_render::PostProcessSettings,
    ) -> Result<egui::TextureId, String> {
        self.gpu
            .render_post_processed(size, list, camera, placements, settings)?;
        Ok(self.publish_texture())
    }
    #[cfg(feature = "animated-models")]
    pub fn render_mixed_post_processed(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        animated_placements: &[AnimatedPlacement],
        settings: orr_render::PostProcessSettings,
    ) -> Result<egui::TextureId, String> {
        self.gpu.render_mixed_post_processed(
            size,
            list,
            camera,
            placements,
            animated_placements,
            settings,
        )?;
        Ok(self.publish_texture())
    }
    #[cfg(feature = "irradiance-probes")]
    #[allow(clippy::too_many_arguments)] // One coherent composed frame plus its view-only policy.
    pub fn render_irradiance(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        #[cfg(feature = "animated-models")] animated_placements: &[AnimatedPlacement],
        settings: orr_render::PostProcessSettings,
        grid: Option<&orr_render::IrradianceGrid>,
    ) -> Result<egui::TextureId, String> {
        self.gpu.render_irradiance(size, list, camera, placements,
            #[cfg(feature = "animated-models")] animated_placements,
            settings, grid)?;
        Ok(self.publish_texture())
    }
    #[cfg(any(feature = "terrain", feature = "mesh-navigation"))]
    #[allow(clippy::too_many_arguments)]
    pub fn render_scene(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        scene_models: &[SceneModel],
        #[cfg(feature = "animated-models")] animated_placements: &[AnimatedPlacement],
        settings: orr_render::PostProcessSettings,
        #[cfg(feature = "irradiance-probes")] grid: Option<&orr_render::IrradianceGrid>,
    ) -> Result<egui::TextureId, String> {
        self.gpu.render_scene(size, list, camera, placements, scene_models,
            #[cfg(feature = "animated-models")] animated_placements,
            settings,
            #[cfg(feature = "irradiance-probes")] grid)?;
        Ok(self.publish_texture())
    }
    fn publish_texture(&mut self) -> egui::TextureId {
        if self.generation != self.gpu.target().generation() {
            self.generation = self.gpu.target().generation();
            self.state
                .renderer
                .write()
                .update_egui_texture_from_wgpu_texture(
                    &self.state.device,
                    self.gpu.target().sample_view(),
                    egui_wgpu::wgpu::FilterMode::Linear,
                    self.id,
                );
        }
        self.has_frame = true;
        self.id
    }

    pub fn render(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        #[cfg(feature = "models")] placements: &[ModelPlacement],
    ) -> Result<egui::TextureId, String> {
        self.gpu.render(
            size,
            list,
            camera,
            #[cfg(feature = "models")]
            placements,
        )?;
        Ok(self.publish_texture())
    }

    #[cfg(feature = "animated-models")]
    pub fn render_mixed(
        &mut self,
        size: (u32, u32),
        list: &RenderList3D,
        camera: &Camera3D,
        placements: &[ModelPlacement],
        animated_placements: &[AnimatedPlacement],
    ) -> Result<egui::TextureId, String> {
        self.gpu
            .render_mixed(size, list, camera, placements, animated_placements)?;
        Ok(self.publish_texture())
    }
}
impl Drop for GpuViewport3d {
    fn drop(&mut self) {
        self.state.renderer.write().free_texture(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yard_main_viewport_preserves_the_sample_sun_shadow_policy() {
        let list = YardFrame::default().list(&[], None);
        assert_eq!(list.lighting, orr_sample::yard3d_view::yard_lighting());
        assert!(list.lighting.shadows);
    }
}
