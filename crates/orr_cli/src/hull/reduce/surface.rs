//! Distance from a model point to the built hull, as the simulation has it
//! (with the rounding of its placement).

use orr_fp::{FPVec3, FP};
use orr_physics3d::Hull;

type Point = [f64; 3];

struct Face {
    normal: Point,
    /// Counter-clockwise seen from outside.
    corners: Vec<Point>,
}

pub struct Surface {
    faces: Vec<Face>,
    origin: Point,
    /// Rows of the rotation from the hull frame to the model axes.
    axes: [Point; 3],
}

impl Surface {
    pub fn of(hull: &Hull) -> Surface {
        let vertices: Vec<Point> = hull.vertices().iter().map(|&vertex| float(vertex)).collect();
        let faces = (0..hull.face_count())
            .filter_map(|index| hull.face(index))
            .map(|(normal, corners)| Face { normal: float(normal), corners: corners.iter().map(|&corner| vertices[usize::from(corner)]).collect() })
            .collect();
        let turn = hull.orientation();
        let axes = [FPVec3::X, FPVec3::Y, FPVec3::Z].map(|axis| float(turn.rotate_vec3(axis)));
        Surface { faces, origin: float(hull.origin()), axes }
    }

    /// Zero inside the hull.
    pub fn distance(&self, point: FPVec3) -> f64 {
        let offset = subtract(float(point), self.origin);
        // Inverse rotation: the parts along the turned hull axes.
        let local = self.axes.map(|axis| dot(axis, offset));
        let outside = self.faces.iter().filter(|face| dot(face.normal, subtract(local, face.corners[0])) > 0.0);
        let nearest = outside.map(|face| face.distance(local)).fold(f64::INFINITY, f64::min);
        if nearest.is_finite() {
            nearest
        } else {
            0.0
        }
    }
}

impl Face {
    /// Distance from a point in front of the face to the polygon.
    fn distance(&self, point: Point) -> f64 {
        let edges = || self.corners.iter().zip(self.corners.iter().cycle().skip(1));
        let over = edges().all(|(&from, &to)| dot(cross(subtract(to, from), subtract(point, from)), self.normal) >= 0.0);
        if over {
            return dot(self.normal, subtract(point, self.corners[0])) / length(self.normal);
        }
        edges().map(|(&from, &to)| segment_distance(point, from, to)).fold(f64::INFINITY, f64::min)
    }
}

fn segment_distance(point: Point, from: Point, to: Point) -> f64 {
    let along = subtract(to, from);
    let fraction = (dot(subtract(point, from), along) / dot(along, along)).clamp(0.0, 1.0);
    length(subtract(point, std::array::from_fn(|axis| from[axis] + along[axis] * fraction)))
}

fn float(vector: FPVec3) -> Point {
    [vector.x, vector.y, vector.z].map(|part| part.raw() as f64 / FP::SCALE as f64)
}

fn subtract(a: Point, b: Point) -> Point {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Point, b: Point) -> Point {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn length(a: Point) -> f64 {
    dot(a, a).sqrt()
}
