//! Units of stored numbers.

/// The unit of a stored number. It changes nothing about what is stored or read; an editor
/// may show the number in a friendlier unit, and the schema states it as `x-unit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// An angle in radians.
    Radians,
    /// An angular velocity in radians per second.
    RadiansPerSecond,
}

impl Unit {
    /// Name in the schema and in `#[reflect(unit = "..")]`.
    pub fn name(self) -> &'static str {
        match self {
            Unit::Radians => "rad",
            Unit::RadiansPerSecond => "rad/s",
        }
    }
}
