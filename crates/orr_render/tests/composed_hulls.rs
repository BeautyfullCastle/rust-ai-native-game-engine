//! Headless GPU test: a composed frame with an imported model draws box shaped
//! hulls as it draws the built-in boxes, with shadows and motion vectors.
//! Set `ORR_REQUIRE_GPU=1` to fail instead of skipping without an adapter.
#![cfg(feature = "imported-scene")]
#![allow(clippy::float_arithmetic)]

use orr_model::{StaticModel, Vertex, IDENTITY};
use orr_render::imported_scene::model_draw_budget;
use orr_render::mesh::Mesh;
use orr_render::orr_rhi::{Rhi, TextureDesc, TextureFormat, TextureUsage, Wgpu, WgpuOptions};
use orr_render::{
    Camera3D, ImportedBatch, ImportedSceneRenderer, ImportedSceneTarget, Lighting, Material, MeshKind, ModelRenderer, PointLightSettings, PostProcessSettings,
    RenderList3D, Renderer3D, ScreenEffect, Settings3D, StaticInstance, IDENTITY_ROT,
};

const SIZE: u32 = 128;
const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
/// Half extents of the two hull meshes, hull 0 and hull 1.
const HALVES: [[f32; 3]; 2] = [[1.0, 0.5, 0.75], [0.4, 0.9, 0.4]];
/// A turn that shows three faces of a box.
const TURN: [f32; 4] = [0.233, 0.327, 0.082, 0.912];

fn gpu() -> Option<Wgpu> {
    match Wgpu::headless(WgpuOptions::default()) {
        Ok(g) if g.texture_format_capabilities(TextureFormat::Rgba16Float).supports_hdr_postprocessing => Some(g),
        Ok(_) => {
            eprintln!("SKIP: no HDR post processing on this adapter");
            None
        }
        Err(e) => {
            assert!(std::env::var_os("ORR_REQUIRE_GPU").is_none(), "required GPU unavailable: {e}");
            eprintln!("SKIP: {e}");
            None
        }
    }
}

fn box_mesh(half: [f32; 3]) -> Mesh {
    let mut mesh = orr_render::mesh::build(MeshKind::Box);
    for vertex in &mut mesh.vertices {
        vertex.pos = std::array::from_fn(|i| vertex.pos[i] * half[i]);
    }
    mesh
}

/// A floor of 16 x 16 meters at y = -1.5, made from the imported test model.
fn floor() -> StaticModel {
    let imported = orr_model::import::import_with_resolver("fixtures/model.glb", include_bytes!("../../orr_model/tests/fixtures/model.glb"), |_| {
        panic!("fixture embeds every dependency")
    })
    .unwrap();
    let mut source = StaticModel::from_bytes(&imported.to_bytes().unwrap()).unwrap().source().clone();
    source.primitives.truncate(1);
    let p = &mut source.primitives[0];
    p.vertices = [[-8.0, -1.5, 8.0], [8.0, -1.5, 8.0], [8.0, -1.5, -8.0], [-8.0, -1.5, -8.0]]
        .into_iter()
        .map(|position| Vertex { position, normal: [0.0, 1.0, 0.0], uv: [0.25, 0.25] })
        .collect();
    p.indices = vec![0, 1, 2, 0, 2, 3];
    p.transform = IDENTITY;
    p.material = 0;
    source.materials[0].base_color = [0.7, 0.7, 0.7, 1.0];
    for image in &mut source.images {
        image.rgba8.fill(255);
    }
    StaticModel::new(source).unwrap()
}

struct Scene {
    gpu: Wgpu,
    composer: ImportedSceneRenderer<Wgpu>,
    meshes: Renderer3D<Wgpu>,
    model: ModelRenderer<Wgpu>,
}

impl Scene {
    fn new(g: &Wgpu, effects: &[ScreenEffect]) -> Self {
        let mut composer = ImportedSceneRenderer::new(g.clone(), FORMAT).unwrap();
        composer.post_process = PostProcessSettings { enabled: true, bloom: false, ..Default::default() };
        for (slot, effect) in composer.post_process.effects.iter_mut().zip(effects) {
            *slot = Some(*effect);
        }
        Self {
            gpu: g.clone(),
            composer,
            meshes: Renderer3D::with_settings(g.clone(), TextureFormat::Rgba16Float, Settings3D::LOW),
            model: ModelRenderer::new(g.clone(), TextureFormat::Rgba16Float, floor()).unwrap(),
        }
    }

    fn shot(&mut self, list: &RenderList3D, shadows: bool) -> Vec<u8> {
        let texture = self.gpu.create_texture(&TextureDesc {
            label: "composed hull test",
            width: SIZE,
            height: SIZE,
            format: FORMAT,
            usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
            sample_count: 1,
            view_formats: &[],
        });
        let view = self.gpu.create_texture_view(&texture, None);
        let lighting = Lighting { shadows, shadow_radius: 12.0, ..Default::default() };
        let floor = [StaticInstance::default()];
        self.composer
            .draw(
                ImportedSceneTarget { view: &view, size: (SIZE, SIZE), format: FORMAT, sample_count: 1 },
                &Camera3D::perspective([0.0, 4.0, 7.0], [0.0, -0.5, 0.0], 50.0),
                &lighting,
                &PointLightSettings::default(),
                &mut [ImportedBatch::StaticInstances { renderer: &mut self.model, instances: &floor }, ImportedBatch::Procedural { renderer: &mut self.meshes, list }],
            )
            .unwrap();
        self.gpu.read_texture(&texture)
    }
}

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(a, b)| a.iter().zip(*b).any(|(&a, &b)| a.abs_diff(b) > 3)).count()
}

/// Boxes as `(hull, position)`, drawn as hulls or as the built-in box of the same size.
fn boxes(items: &[(u32, [f32; 3])], hulls: bool) -> RenderList3D {
    let material = Material::new([0.8, 0.3, 0.1]);
    let mut list = RenderList3D::new();
    for &(hull, at) in items {
        if hulls {
            list.hull(at, TURN, hull, &material);
        } else {
            list.cuboid(at, TURN, HALVES[hull as usize], &material);
        }
    }
    list
}

#[test]
fn box_shaped_hulls_give_the_picture_and_shadows_of_the_built_in_boxes() {
    let Some(g) = gpu() else { return };
    let mut scene = Scene::new(&g, &[]);
    scene.meshes.set_hull_meshes(&HALVES.map(box_mesh));
    // The first one is far up toward the sun: out of view, with its shadow on the floor in view.
    let items = [(0, [8.0, 12.9, 5.0]), (1, [1.8, 0.0, 0.0]), (0, [-1.2, 0.0, 0.0])];
    let empty = scene.shot(&RenderList3D::new(), true);
    for cascades in [1, 3] {
        scene.composer.shadow_cascades = cascades;
        let built_in = scene.shot(&boxes(&items, false), true);
        let expected = scene.meshes.last_frame_stats();
        let hull = scene.shot(&boxes(&items, true), true);
        let stats = scene.meshes.last_frame_stats();
        assert!(differing(&built_in, &empty) > 1000);
        let off = differing(&hull, &built_in);
        assert!(off < 40, "{off} pixels differ from the built-in boxes with {cascades} cascades");
        assert_eq!((stats.mesh_instances, stats.culled_instances), (expected.mesh_instances, expected.culled_instances));
        assert_eq!((stats.mesh_instances, stats.culled_instances), (3, 1));
        assert_eq!((stats.main.instances, stats.shadow.instances), (expected.main.instances, expected.shadow.instances));
    }

    // Shadows are in the picture, and the hull out of view casts one of them.
    scene.composer.shadow_cascades = 1;
    let all = scene.shot(&boxes(&items, true), true);
    assert!(differing(&all, &scene.shot(&boxes(&items, true), false)) > 300, "the hulls cast shadows");
    assert!(differing(&all, &scene.shot(&boxes(&items[1..], true), true)) > 50, "the hidden hull casts a shadow");
}

#[test]
fn a_hull_without_a_mesh_draws_nothing_in_a_composed_frame() {
    let Some(g) = gpu() else { return };
    let mut scene = Scene::new(&g, &[]);
    let empty = scene.shot(&RenderList3D::new(), true);
    let unknown = boxes(&[(0, [0.0; 3])], true);
    assert_eq!(scene.shot(&unknown, true), empty, "no meshes set");
    scene.meshes.set_hull_meshes(&HALVES.map(box_mesh));
    let mut unknown = RenderList3D::new();
    let material = Material::new([0.8, 0.3, 0.1]);
    unknown.hull([0.0; 3], IDENTITY_ROT, 2, &material);
    unknown.hull([0.0; 3], IDENTITY_ROT, u32::MAX, &material);
    assert_eq!(scene.shot(&unknown, true), empty);
    assert_eq!(scene.meshes.last_frame_stats().mesh_instances, 0);
}

#[test]
fn each_hull_index_takes_one_model_draw_of_the_budget() {
    let free = model_draw_budget(&RenderList3D::new());
    let list = boxes(&[(1, [0.0; 3]), (0, [1.0; 3]), (1, [2.0; 3])], true);
    assert_eq!(model_draw_budget(&list), free - 2);
}

#[test]
fn a_moving_hull_is_blurred_like_the_built_in_box() {
    let Some(g) = gpu() else { return };
    let blur = [ScreenEffect::MotionBlur { strength: 1.0, limit: 32.0 }];
    // Three frames of a box moving to the right; the hull list also holds one without a mesh.
    let last = |effects: &[ScreenEffect], hulls: bool| {
        let mut scene = Scene::new(&g, effects);
        scene.meshes.set_hull_meshes(&HALVES.map(box_mesh));
        let mut picture = Vec::new();
        for frame in 0..3 {
            let mut list = boxes(&[(0, [0.4 * frame as f32 - 0.8, 0.0, 0.0])], hulls);
            if hulls {
                list.hull([0.0; 3], IDENTITY_ROT, 9, &Material::new([1.0; 3]));
            }
            picture = scene.shot(&list, false);
        }
        picture
    };
    let built_in = last(&blur, false);
    let hull = last(&blur, true);
    assert!(differing(&built_in, &last(&[], false)) > 200, "the moving box is blurred");
    let off = differing(&hull, &built_in);
    assert!(off < 40, "{off} pixels differ from the blurred built-in box");
}
