//! Headless GPU test: a collider hull drawn through `hull_meshes` is where
//! the physics has it, with outward faces.
//!
//! It skips (with a message) when no adapter exists. Set `ORR_REQUIRE_GPU=1`
//! to fail instead of skipping.
#![allow(clippy::float_arithmetic)]

use orr_fp::{fp, FPQuat, FPVec3, FP};
use orr_gfx_view::hull_meshes;
use orr_physics3d::{Hull, HullSet};
use orr_render::orr_rhi::{TextureFormat, Wgpu, WgpuOptions};
use orr_render::{Camera3D, Material, OffscreenTarget, RenderList3D, Renderer3D, IDENTITY_ROT};

const SIZE: u32 = 128;

fn v(x: FP, y: FP, z: FP) -> FPVec3 {
    FPVec3::new(x, y, z)
}

fn floats(v: FPVec3) -> [f32; 3] {
    [v.x.to_f32(), v.y.to_f32(), v.z.to_f32()]
}

/// A box of half extents 1 x 0.5 x 0.75 and a wedge whose slope falls toward +x.
fn set() -> HullSet {
    let cube: Vec<FPVec3> = (0..8)
        .map(|i| {
            let side = |bit: usize, h: FP| if i >> bit & 1 == 1 { h } else { -h };
            v(side(0, fp!(1)), side(1, fp!(0.5)), side(2, fp!(0.75)))
        })
        .collect();
    let (x, y, z) = (fp!(1), fp!(1), fp!(0.5));
    let wedge = [v(-x, -y, -z), v(x, -y, -z), v(-x, -y, z), v(x, -y, z), v(-x, y, -z), v(-x, y, z)];
    HullSet::new(vec![Hull::from_points(&cube).unwrap(), Hull::from_points(&wedge).unwrap()])
}

/// Adds hull `index` so that the points it was built from are where they were given.
fn place(list: &mut RenderList3D, set: &HullSet, index: u32, rot: FPQuat, material: &Material) {
    let (pos, rot) = set.get(index).unwrap().placement(FPVec3::ZERO, rot);
    let q = [rot.x.to_f32(), rot.y.to_f32(), rot.z.to_f32(), rot.w.to_f32()];
    list.hull(floats(pos), q, index, material);
}

fn differing(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(a, b)| a.iter().zip(*b).any(|(&a, &b)| a.abs_diff(b) > 3)).count()
}

#[test]
fn a_hull_is_drawn_where_the_collider_is_with_outward_faces() {
    let gpu = match Wgpu::headless(WgpuOptions::default()) {
        Ok(gpu) => gpu,
        Err(e) => {
            assert!(std::env::var_os("ORR_REQUIRE_GPU").is_none(), "ORR_REQUIRE_GPU is set but no adapter: {e}");
            eprintln!("SKIP: no GPU adapter ({e})");
            return;
        }
    };
    let target = OffscreenTarget::new(&gpu, SIZE, SIZE, TextureFormat::Rgba8UnormSrgb);
    let mut renderer = Renderer3D::new(gpu.clone(), target.format());
    let camera = Camera3D::orthographic([0.0, 0.0, 10.0], [0.0; 3], 2.0);
    let material = Material::new([0.8, 0.3, 0.1]);
    let set = set();
    let shot = |renderer: &mut Renderer3D<Wgpu>, list: &RenderList3D| {
        target.render3d(renderer, list, &camera);
        target.read_rgba8()
    };
    let empty = shot(&mut renderer, &RenderList3D::new());

    // Without meshes, and with an index outside the set, nothing is drawn.
    let mut unknown = RenderList3D::new();
    unknown.hull([0.0; 3], IDENTITY_ROT, 0, &material);
    assert_eq!(shot(&mut renderer, &unknown), empty);
    renderer.set_hull_meshes(&hull_meshes(&set));
    unknown.clear();
    unknown.hull([0.0; 3], IDENTITY_ROT, 2, &material);
    unknown.hull([0.0; 3], IDENTITY_ROT, u32::MAX, &material);
    assert_eq!(shot(&mut renderer, &unknown), empty);
    assert_eq!(renderer.last_frame_stats().mesh_instances, 0);

    // A box shaped hull, turned to show three faces, gives the picture of the built-in box.
    let turn = FPQuat::from_axis_angle(FPVec3::X, fp!(0.5)).hamilton_mul(FPQuat::from_axis_angle(FPVec3::Y, fp!(0.7)));
    let mut list = RenderList3D::new();
    let q = [turn.x.to_f32(), turn.y.to_f32(), turn.z.to_f32(), turn.w.to_f32()];
    list.cuboid([0.0; 3], q, [1.0, 0.5, 0.75], &material);
    let cuboid = shot(&mut renderer, &list);
    assert!(differing(&cuboid, &empty) > 1000);
    list.clear();
    place(&mut list, &set, 0, turn, &material);
    let hull = shot(&mut renderer, &list);
    let off = differing(&hull, &cuboid);
    assert!(off < 40, "{off} pixels differ from the built-in box");

    // The wedge covers its lower left and leaves the corner above the slope empty.
    // A second instance of the box, out of the way, shares the frame.
    list.clear();
    place(&mut list, &set, 1, FPQuat::IDENTITY, &material);
    list.hull([10.0, 0.0, 0.0], IDENTITY_ROT, 0, &material);
    let wedge = shot(&mut renderer, &list);
    let at = |image: &[u8], x: f32, y: f32| {
        let pixel = |c: f32| ((c / 2.0 * 0.5 + 0.5) * SIZE as f32) as u32;
        let offset = ((pixel(-y) * SIZE + pixel(x)) * 4) as usize;
        image[offset..offset + 4].to_vec()
    };
    assert_ne!(at(&wedge, -0.5, -0.5), at(&empty, -0.5, -0.5), "inside the wedge");
    assert_ne!(at(&wedge, 0.6, -0.8), at(&empty, 0.6, -0.8), "under the slope");
    assert_eq!(at(&wedge, 0.5, 0.5), at(&empty, 0.5, 0.5), "above the slope");
    assert_eq!(renderer.last_frame_stats().mesh_instances, 2);
}
