use super::*;

fn degrees(x: i64, y: i64, z: i64) -> [i64; 3] {
    [x, y, z].map(|v| v << 16)
}

#[test]
fn order_is_z_then_x_then_y() {
    let q = from_degrees(degrees(90, 90, 0));
    // x first tips +z down to -y, then the yaw about y leaves -y where it is.
    let ahead = q.rotate_vec3(orr_fp::FPVec3::Z);
    assert!((fp_to_f64(ahead.y) + 1.0).abs() < 1e-3, "{ahead:?}");
    let q = from_degrees(degrees(0, 90, 90));
    // roll first turns +x to +y, which the yaw keeps.
    let right = q.rotate_vec3(orr_fp::FPVec3::X);
    assert!((fp_to_f64(right.y) - 1.0).abs() < 1e-3, "{right:?}");
}

#[test]
fn whole_turns_give_the_same_bits() {
    assert_eq!(from_degrees(degrees(0, 370, 0)), from_degrees(degrees(0, 10, 0)));
    assert_eq!(from_degrees(degrees(0, 270, 0)), from_degrees(degrees(0, -90, 0)));
    assert_eq!(from_degrees(degrees(360, -360, 720)), FPQuat::IDENTITY);
}

/// The stored bits are a contract: a change here changes what a typed number writes.
#[test]
fn stored_bits_of_a_typed_rotation() {
    let q = from_degrees(degrees(30, 45, 60));
    assert_eq!([q.x, q.y, q.z, q.w].map(FP::raw), [25683, 13144, 23620, 53896]);
}

#[test]
fn angles_read_back_from_the_quaternion() {
    let mut worst = 0.0_f64;
    for x in (-90..=90).step_by(15) {
        for y in (-180..=180).step_by(15) {
            for z in (-180..=180).step_by(15) {
                let q = from_degrees(degrees(x, y, z));
                let back = from_degrees(Angles::of(q).shown);
                let parts = [(q.x, back.x), (q.y, back.y), (q.z, back.z), (q.w, back.w)].map(|(a, b)| (fp_to_f64(a), fp_to_f64(b)));
                let sum = |f: fn((f64, f64)) -> f64| parts.iter().copied().map(f).sum::<f64>();
                let cos = sum(|(a, b)| a * b).abs() / (sum(|(a, _)| a * a) * sum(|(_, b)| b * b)).sqrt();
                // Angle between the two rotations.
                let error = 2.0 * cos.min(1.0).acos().to_degrees();
                worst = worst.max(error);
            }
        }
    }
    assert!(worst < 0.02, "{worst}");
}

#[test]
fn single_axis_angles_read_back_exactly() {
    for angle in [-180, -135, -90, -45, -30, 0, 15, 30, 45, 90, 135, 180] {
        let yaw = Angles::of(from_degrees(degrees(0, angle, 0))).shown;
        let want = if angle == -180 { 180 } else { angle };
        assert_eq!(yaw, degrees(0, want, 0), "yaw {angle}");
    }
    for angle in [-90, -45, 0, 45, 90] {
        assert_eq!(Angles::of(from_degrees(degrees(angle, 0, 0))).shown, degrees(angle, 0, 0), "pitch {angle}");
    }
}
