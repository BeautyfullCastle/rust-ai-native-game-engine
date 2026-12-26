//! Where a new 3D body goes: on what the middle of the view looks at, clear of other bodies.

use orr_ecs::Entity;
use orr_fp::{FPVec3, FP};
use orr_render::Camera3D;

use super::EditorApp;
use crate::editor::fp_of_f64;

/// New positions are multiples of this.
const STEP: f64 = 0.05;
/// A surface further than this is not what the view looks at.
const REACH: f32 = 200.0;
/// Inside the bounds of every game: terrain physics refuses bodies past 1024.
const LIMIT: f32 = 1000.0;
/// Boxes that only touch do not count as inside each other.
const TOUCH: f32 = 0.001;

type Bounds = ([f32; 3], [f32; 3]);

/// What the middle of the view meets, by the height of its surface.
#[derive(Clone, Copy)]
enum Seen {
    Collider(f32),
    Ground(f32),
    Nothing,
}

impl EditorApp {
    /// The center for a new body with these half extents. A dynamic body that finds its place
    /// taken goes up; a `fixed` one goes along +X, so that it does not end up as a roof.
    /// `None`, with the reason reported, while the view is behind the scene.
    pub(super) fn spawn_place(&mut self, half: FPVec3, fixed: bool) -> Option<FPVec3> {
        if !self.editor.yard_rows_coherent() {
            self.editor.error("Wait for the scene to update");
            return None;
        }
        let half = [half.x.to_f32(), half.y.to_f32(), half.z.to_f32()];
        let mut solids: Vec<(Entity, Bounds)> = self.editor.yard_frame().solids().collect();
        let (mut point, seen) = self.looked_at(&solids, half);
        for axis in [0, 2] {
            point[axis] = nearest(point[axis].clamp(-LIMIT, LIMIT));
        }
        self.keep_on_terrain(&mut point, half);

        let mut center = point;
        center[1] = up(self.underside(point, half, seen, fixed) + half[1]);
        if fixed {
            let moved = free_along(&mut solids, center, half, 0);
            if moved != center[0] {
                center[0] = moved;
                center[1] = up(self.underside([moved, point[1], center[2]], half, seen, fixed) + half[1]);
            }
        }
        center[1] = free_along(&mut solids, center, half, 1).min(LIMIT);

        let [x, y, z] = center.map(|value| fp_of_f64(f64::from(value)).unwrap_or(FP::ZERO));
        Some(FPVec3::new(x, y, z))
    }

    /// The point in the middle of the view, else the camera's focus point.
    fn looked_at(&self, solids: &[(Entity, Bounds)], half: [f32; 3]) -> ([f32; 3], Seen) {
        let camera = self.viewed_camera();
        // The center ray does not depend on the shape of the view.
        let (pixel, size) = ([1.0, 1.0], (2, 2));
        let (origin, direction) = camera.screen_ray(pixel, size);
        let along = |distance: f32| -> [f32; 3] { std::array::from_fn(|i| origin[i] + direction[i] * distance) };
        let collider = self.editor.yard_frame().cast(&camera, pixel, size, self.editor.rows())
            .filter(|hit| hit.distance <= REACH)
            .and_then(|hit| Some((hit.distance, solids.iter().find(|(entity, _)| *entity == hit.entity)?.1)));
        let terrain = self.terrain_distance(origin, direction)
            .filter(|distance| *distance <= REACH && collider.is_none_or(|(near, _)| *distance < near));
        if let Some(distance) = terrain {
            let point = along(distance);
            return (point, Seen::Ground(point[1]));
        }
        if let Some((distance, (min, max))) = collider {
            let mut point = along(distance);
            for axis in [0, 2] {
                point[axis] = within(point[axis], min[axis] + half[axis], max[axis] - half[axis]);
            }
            return (point, Seen::Collider(max[1]));
        }
        camera.screen_to_plane_y(pixel, size, 0.0)
            .filter(|point| !self.editor.game().is_terrain() && (0..3).all(|i| (point[i] - origin[i]).abs() <= REACH))
            .map_or((camera.target, Seen::Nothing), |point| (point, Seen::Ground(0.0)))
    }

    /// The height of the underside of a body in the column at `point`.
    fn underside(&self, point: [f32; 3], half: [f32; 3], seen: Seen, fixed: bool) -> f32 {
        let terrain = self.terrain_height(point, half);
        match seen {
            Seen::Collider(top) => terrain.map_or(top, |height| height.max(top)),
            Seen::Ground(height) => terrain.unwrap_or(height),
            // A dynamic body starts at the focus, a fixed one on the ground.
            Seen::Nothing => {
                let ground = terrain.or((!self.editor.game().is_terrain()).then_some(0.0));
                let focus = (point[1] - half[1]).clamp(-LIMIT, LIMIT);
                match ground {
                    Some(ground) if fixed => ground,
                    Some(ground) => focus.max(ground),
                    None => focus,
                }
            }
        }
    }

    /// The camera of the picture in the 3D view.
    fn viewed_camera(&self) -> Camera3D {
        let scene = self.ui.camera_view.then(|| self.editor.yard_frame().camera.as_ref()).flatten();
        scene.map(|(look, _)| look.camera)
            .or_else(|| self.editor.presentation_camera3d(self.ui.viewport_px).ok())
            .unwrap_or_else(|| self.editor.camera3d.camera())
    }

    #[cfg(feature = "terrain-physics")]
    fn collision_terrain(&self) -> Option<&orr_terrain::Terrain> {
        let terrain_game = self.editor.game().is_terrain();
        self.editor.admitted_terrain().terrain.as_deref().filter(|_| terrain_game)
    }

    fn terrain_distance(&self, origin: [f32; 3], direction: [f32; 3]) -> Option<f32> {
        #[cfg(feature = "terrain-physics")]
        return crate::terrain_pick::surface_distance(self.collision_terrain()?, origin, direction);
        #[cfg(not(feature = "terrain-physics"))]
        {
            let _ = (origin, direction);
            None
        }
    }

    /// Past the edge of the terrain a body would fall for ever.
    fn keep_on_terrain(&self, point: &mut [f32; 3], half: [f32; 3]) {
        #[cfg(feature = "terrain-physics")]
        if let Some(terrain) = self.collision_terrain() {
            for (axis, origin, cells) in [(0, terrain.origin()[0], terrain.width() - 1), (2, terrain.origin()[1], terrain.depth() - 1)] {
                let low = origin.to_f32();
                let high = low + terrain.spacing().to_f32() * cells as f32;
                point[axis] = within(point[axis], low + half[axis], high - half[axis]);
            }
        }
        #[cfg(not(feature = "terrain-physics"))]
        let _ = (point, half);
    }

    /// The highest terrain under the footprint, sampled.
    fn terrain_height(&self, center: [f32; 3], half: [f32; 3]) -> Option<f32> {
        #[cfg(feature = "terrain-physics")]
        {
            const SAMPLES: u16 = 8;
            let terrain = self.collision_terrain()?;
            let at = |axis: usize, n: u16| fp_of_f64(f64::from(center[axis] + half[axis] * (f32::from(n) / f32::from(SAMPLES) * 2.0 - 1.0)));
            (0..=SAMPLES)
                .flat_map(|x| (0..=SAMPLES).map(move |z| (x, z)))
                .filter_map(|(x, z)| Some(terrain.surface(at(0, x)?, at(2, z)?)?.height.to_f32()))
                .max_by(f32::total_cmp)
        }
        #[cfg(not(feature = "terrain-physics"))]
        {
            let _ = (center, half);
            None
        }
    }
}

/// `value` kept between `low` and `high`, or their middle when there is no room.
fn within(value: f32, low: f32, high: f32) -> f32 {
    if low <= high { value.clamp(low, high) } else { (low + high) * 0.5 }
}

fn nearest(value: f32) -> f32 {
    ((f64::from(value) / STEP).round() * STEP) as f32
}

/// The next step at or above `value`.
fn up(value: f32) -> f32 {
    ((f64::from(value) / STEP - 0.01).ceil() * STEP) as f32
}

/// The first position at or past `center[axis]` where a box of these half extents is inside no solid.
/// One pass in the order of where the solids begin: the position only grows.
fn free_along(solids: &mut [(Entity, Bounds)], center: [f32; 3], half: [f32; 3], axis: usize) -> f32 {
    solids.sort_by(|a, b| a.1 .0[axis].total_cmp(&b.1 .0[axis]));
    let mut at = center;
    for (_, (min, max)) in solids {
        if (0..3).all(|i| min[i] < at[i] + half[i] - TOUCH && max[i] > at[i] - half[i] + TOUCH) {
            at[axis] = up(max[axis] + half[axis]);
        }
    }
    at[axis]
}
