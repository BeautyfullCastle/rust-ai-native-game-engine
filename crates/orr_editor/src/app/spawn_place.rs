//! Where a new 3D body or light goes: on or above what the middle of the view looks at.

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
/// A new light hangs this far above the surface, or halfway to a ceiling that is nearer than twice this.
const LIGHT_HEIGHT: f32 = 4.0;
/// A solid that begins closer than this above the surface is no ceiling: the light goes above it.
const LIGHT_ROOM: f32 = 0.5;
/// A new light this near to another one would be hidden by its marker.
const LIGHT_GAP: f32 = 0.5;
/// How far along +X such a light moves at a time.
const LIGHT_STEP: f32 = 1.0;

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
    /// Call only while [`crate::Editor::yard_rows_coherent`]: older rows miss bodies.
    pub(super) fn spawn_place(&self, half: FPVec3, fixed: bool) -> FPVec3 {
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

        fixed_point(center)
    }

    /// The position for a new light: above what the view looks at, else the camera's focus point,
    /// and beside the lights that are already there.
    /// Call only while [`crate::Editor::yard_rows_coherent`]: older rows miss bodies and lights.
    pub(super) fn light_place(&self) -> FPVec3 {
        let frame = self.editor.yard_frame();
        let mut solids: Vec<(Entity, Bounds)> = frame.solids().collect();
        solids.sort_by(|a, b| a.1 .0[1].total_cmp(&b.1 .0[1]));
        let lights = frame.look.as_ref().map_or(&[][..], |look| &look.lights);
        let (looked, seen) = self.looked_at(&solids, [0.0; 3]);

        let mut at = looked;
        // The steps are wider than the gap, so each light takes at most one of these places.
        for n in 0..=lights.len() {
            at = looked;
            at[0] += LIGHT_STEP * n as f32;
            for axis in [0, 2] {
                at[axis] = nearest(at[axis].clamp(-LIMIT, LIMIT));
            }
            self.keep_on_terrain(&mut at, [0.0; 3]);
            let surface = self.underside(at, [0.0; 3], seen, false);
            at[1] = match seen {
                Seen::Nothing => surface,
                Seen::Collider(_) | Seen::Ground(_) => above(&solids, [at[0], surface, at[2]]),
            };
            at[1] = nearest(at[1].min(LIMIT));
            if !lights.iter().any(|light| (0..3).all(|i| (light.light.position[i] - at[i]).abs() < LIGHT_GAP)) {
                break;
            }
        }
        fixed_point(at)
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

fn fixed_point(at: [f32; 3]) -> FPVec3 {
    let [x, y, z] = at.map(|value| fp_of_f64(f64::from(value)).unwrap_or(FP::ZERO));
    FPVec3::new(x, y, z)
}

/// The height of a light over the surface at `point`: above what stands there, below a ceiling.
/// `solids` are in the order of where they begin.
fn above(solids: &[(Entity, Bounds)], point: [f32; 3]) -> f32 {
    let mut surface = point[1];
    for (_, (min, max)) in solids {
        if [0, 2].iter().any(|&i| point[i] <= min[i] || point[i] >= max[i]) || max[1] <= surface {
            continue;
        }
        let room = min[1] - surface;
        if room >= LIGHT_ROOM {
            return surface + LIGHT_HEIGHT.min(room * 0.5);
        }
        surface = max[1];
    }
    surface + LIGHT_HEIGHT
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
