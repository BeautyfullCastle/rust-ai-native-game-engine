//! Frame-owned deterministic body contacts for one bounded static heightfield.
//!
//! Spheres use the closest point on each finite triangle, and so do the two end
//! spheres of a capsule. Box and hull corners use the plane of the triangle
//! under them. Ridges and rims that reach between those points go through the
//! narrow phase of body pairs as bare segments. Flat and hollow mesh edges give
//! no contact of their own, so nothing catches on inner edges.
//!
//! External canonical assets are resolved only at admission. Physics reads the
//! registered frame state, so snapshots and replay carry their complete terrain.
#![deny(clippy::disallowed_types)]
#![deny(clippy::float_arithmetic)]
#![warn(missing_docs)]

pub mod asset;
mod convex;
pub mod geometry;
mod ridges;
pub mod step;

pub use asset::*;
pub use geometry::*;
pub use step::*;
