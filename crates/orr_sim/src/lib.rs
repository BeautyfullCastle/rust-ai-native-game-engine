//! `orr_sim`: the deterministic simulation layer of the Orrery engine.
//!
//! A [`Game`] bundles the fixed set of component/singleton/list types it
//! needs (via [`Game::register`]), an initial-state setup function, and a
//! fixed, ordered list of [`System`]s. [`Simulation<G>`] owns one
//! [`orr_ecs::Frame`] and steps it forward one tick at a time with
//! [`Simulation::step`], given that tick's [`TickInputs`].
//!
//! Nothing in this crate touches floating point, wall-clock time, or
//! non-deterministic hashing (`#![deny(clippy::disallowed_types)]`,
//! `#![deny(clippy::float_arithmetic)]`); the only numeric type used is
//! [`orr_fp::FP`], and the only source of randomness is
//! [`orr_fp::FrameRng`], stored *inside* the `Frame` as a singleton so it
//! rolls back with everything else.
#![deny(clippy::disallowed_types)]
#![deny(clippy::float_arithmetic)]

mod command;
mod context;
mod debug;
mod event;
mod game;
mod hotpatch;
mod input;
mod metrics;
mod observer;
mod signal;
mod simulation;
mod system;
mod tile_change;
mod tile_map;
mod tile_way;

pub use command::{decode_pod, encode_pod, SimCommand};
pub use context::SimContext;
pub use debug::{DebugCommand, DebugError};
pub use event::{EventKey, SimEvent};
pub use game::Game;
pub use hotpatch::{DirectCall, HotPatchHook};
pub use metrics::{MetricValue, Metrics, NoMetrics};
pub use observer::StepObserver;
pub use input::{
    register_player_link, register_player_link_reflect, PlayerFlags, PlayerLink, PlayerSlot, SimInput, TickInputs, PLAYER_LINK_NAME,
};
pub use signal::{insert_signal, keyed_signals, player_signals, signal_key, SIGNAL_SYSTEM_INDEX, PlayerSignal, Players, RawPlayerSignal, SignalKind};
pub use simulation::{build_hash_of, build_registry_with, frame_build_id, Simulation};
pub use system::{fn_systems, named_system, System};
pub use tile_change::{ChangedTiles, DrawnTiles, register_tile_changes, register_tile_changes_reflect, TileChange, TileLetters, TILE_CHANGE_NAME};
pub use tile_map::{Slide, TileMap};
pub use tile_way::TileWay;

// Re-exported so games don't need a direct `orr_ecs`/`orr_fp` dependency
// just to write systems.
pub use orr_ecs::{level, prefab, spawn_prefab, Commands, Component, ComponentId, ComponentRegistryBuilder, Entity, Frame, Prefab, PrefabId, SingletonId};
pub use orr_fp::{fp, FPVec2, FPVec3, FrameRng, FP};
