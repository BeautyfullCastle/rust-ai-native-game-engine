use super::*;

#[test]
fn degrees_of_stored_radians_convert_back_to_the_same_bits() {
    for raw in (-300_000..=300_000).step_by(7).chain([i64::from(i32::MAX) << 16, -(1_000 << 16)]) {
        assert_eq!(to_radians(to_degrees(raw)), raw);
    }
}

#[test]
fn a_number_with_two_decimals_reads_back_as_typed() {
    for hundredths in (-36_000..=36_000).step_by(1) {
        let typed = decimal::parse_fp(&format!("{}.{:02}", hundredths / 100, (hundredths % 100).abs())).unwrap().raw();
        // "-0.50" keeps its sign, which the integer part alone would lose.
        let typed = if hundredths < 0 { -typed.abs() } else { typed };
        assert_eq!(rounded(to_degrees(to_radians(typed))), typed, "{hundredths}");
    }
}
