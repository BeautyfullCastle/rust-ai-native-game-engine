use std::sync::Arc;

use orr_ecs::{Commands, ComponentRegistry, ComponentRegistryBuilder, Frame};
use orr_fp::FrameRng;

use crate::context::SimContext;
use crate::debug::{DebugCommand, DebugError};
use crate::event::SimEvent;
use crate::game::Game;
use crate::hotpatch::invoke_system;
use crate::input::TickInputs;
use crate::observer::StepObserver;
use crate::system::System;

/// Owns one game's registry, current `Frame`, fixed system list and tick
/// rate, and advances it one tick at a time.
///
/// `Frame(t+1) = step(Frame(t), Inputs(t), Commands(t))` — this is the
/// entire simulation contract. The same `Simulation<G>` runs identically on
/// a client, a headless authoritative server, in a replay verifier, and in
/// CI, given the same tick rate, seed and input sequence.
pub struct Simulation<G: Game> {
    registry: Arc<ComponentRegistry>,
    frame: Frame,
    systems: Vec<Box<dyn System<G>>>,
    tick_rate: u32,
    commands: Commands,
    /// User-provided build identity (e.g. a hash of the game binary/DLL, a
    /// git commit, or a content-addressed build id). Combined with
    /// `patch_generation` by [`Simulation::build_hash`]. Defaults to `0`
    /// (meaning: "not tracking a build id" — see
    /// [`Simulation::build_hash`]'s doc for what that implies for replay
    /// verification).
    build_id: u64,
    /// Incremented once per applied hot patch (see
    /// [`Simulation::on_patch_applied`]). Folded into
    /// [`Simulation::build_hash`] so a peer or replay verifier that hasn't
    /// seen the same patches never silently compares state against a
    /// simulation that has.
    patch_generation: u32,
    /// Told when systems start and finish. Not simulation state.
    observer: Option<Arc<dyn StepObserver>>,
}

/// A fixed, deterministic 64-bit mix (SplitMix64's finalizer, integer-only)
/// used by [`build_hash_of`] to combine `build_id` and `patch_generation`.
/// Not a general-purpose hash — just a cheap, portable way to make the two
/// inputs collide as rarely as a 64-bit space allows, with no external
/// hashing dependency needed in this crate.
const fn mix64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    x
}

/// Binds a game's build identity to the engine's frame/checksum format.
///
/// Built-in clients and hosts use this for their build ids, so changing
/// [`orr_ecs::FRAME_FORMAT_VERSION`] also changes their handshake and replay
/// identities. Callers supplying their own ids can opt in here, or must
/// change those ids themselves when incompatible engine/game changes occur.
/// This does not identify game-code changes: `game_build_id` still must.
///
/// Zero preserves the explicit "not tracking a build id" wildcard. A
/// nonzero input always produces a nonzero identity, even if the mix is zero.
pub const fn frame_build_id(game_build_id: u64) -> u64 {
    if game_build_id == 0 {
        return 0;
    }
    // "ORRF" plus the sole frame/checksum format version, using only
    // fixed-width integer operations on every target (including wasm32).
    let format_id = 0x4f52_5246_0000_0000 | orr_ecs::FRAME_FORMAT_VERSION as u64;
    let id = mix64(game_build_id ^ mix64(format_id));
    if id == 0 { 1 } else { id }
}

/// The registry of a game that registers its types with `register`: what
/// [`Simulation::build_registry`] makes for `G::register`. A converter of old
/// saves uses it to describe the layout of an earlier version of a game.
pub fn build_registry_with(register: impl FnOnce(&mut ComponentRegistryBuilder)) -> Arc<ComponentRegistry> {
    let mut builder = ComponentRegistryBuilder::new();
    builder.register_singleton::<FrameRng>("orr_sim::FrameRng");
    register(&mut builder);
    builder.build()
}

/// Computes the `build_hash` a `Simulation` with this `build_id` and
/// `patch_generation` would report (see [`Simulation::build_hash`]),
/// without needing a live `Simulation<G>` instance. Used by
/// `orr_session::replay_verify_checked` to check a replay's recorded
/// build_hash against a caller-supplied `build_id` before resimulating
/// anything.
pub fn build_hash_of(build_id: u64, patch_generation: u32) -> u64 {
    if build_id == 0 {
        return 0;
    }
    mix64(build_id ^ mix64(patch_generation as u64).rotate_left(17))
}

impl<G: Game> Simulation<G> {
    /// Builds a fresh simulation: registers `G`'s types (after the engine's
    /// own, so `SimContext::rng` always has a slot), constructs an empty
    /// `Frame`, seeds its RNG, runs `G::setup`, and instantiates `G`'s
    /// system pipeline. `build_id` defaults to `0`; use
    /// [`Simulation::with_build_id`] when the caller has a real one (a
    /// networked session or anything that will write/verify a `.orrp`
    /// replay against a build-hash check should).
    pub fn new(config: G::Config, tick_rate: u32, seed: u64) -> Self {
        Self::with_build_id(config, tick_rate, seed, 0)
    }

    /// Like [`Simulation::new`], but with an explicit `build_id` (see
    /// [`Simulation::build_hash`]).
    pub fn with_build_id(config: G::Config, tick_rate: u32, seed: u64, build_id: u64) -> Self {
        Self::with_setup(tick_rate, seed, build_id, |frame| G::setup(frame, &config))
    }

    /// Registers `G`'s types (after the engine's own) and returns the
    /// registry a `Simulation<G>` uses. Two calls give registries with the
    /// same layout, so a `Frame` built against one can be moved into another
    /// simulation with `Frame::to_bytes`/`from_bytes` (see
    /// [`Simulation::from_frame`]).
    pub fn build_registry() -> Arc<ComponentRegistry> {
        build_registry_with(G::register)
    }

    /// Like [`Simulation::with_build_id`], but `setup` fills the fresh
    /// `Frame` (RNG already seeded) instead of `G::setup`. An editor uses
    /// this to start from a baked scene.
    pub fn with_setup(tick_rate: u32, seed: u64, build_id: u64, setup: impl FnOnce(&mut Frame)) -> Self {
        let registry = Self::build_registry();
        let mut frame = Frame::new(registry.clone());
        frame.set_singleton(FrameRng::new(seed));
        setup(&mut frame);
        Self::from_parts(registry, frame, tick_rate, build_id)
    }

    /// Starts from a copy of `initial` (any tick; any registry with the
    /// same layout as `G`'s). Fails if the layout differs.
    pub fn from_frame(initial: &Frame, tick_rate: u32, build_id: u64) -> Result<Self, orr_ecs::FrameDecodeError> {
        let registry = Self::build_registry();
        let frame = Frame::from_bytes(registry.clone(), &initial.to_bytes())?;
        Ok(Self::from_parts(registry, frame, tick_rate, build_id))
    }

    fn from_parts(registry: Arc<ComponentRegistry>, frame: Frame, tick_rate: u32, build_id: u64) -> Self {
        Self {
            registry,
            frame,
            systems: G::systems(),
            tick_rate,
            commands: Commands::new(),
            build_id,
            patch_generation: 0,
            observer: None,
        }
    }

    /// A `u64` identifying this simulation's exact running code: a
    /// deterministic mix of the user-provided `build_id` and how many hot
    /// patches ([`Simulation::on_patch_applied`]) have been applied since
    /// start. Two simulations only ever agree on `build_hash` when they
    /// are running the *same* build with the *same* patches applied (or
    /// neither is tracking a build id at all — `build_id == 0` on both
    /// sides is treated by callers, e.g. [`crate::Simulation::new`]'s
    /// default, as "not tracking", so it deliberately does *not* mix in
    /// `patch_generation` in that case, keeping `build_hash() == 0` stable
    /// for tests/tools that never call `with_build_id`).
    ///
    /// Multiplayer sessions and `.orrp` replays are expected to record
    /// this value and refuse to mix peers/resimulate a recording whose
    /// `build_hash` disagrees (see `orr_session`'s `SessionConfig` and
    /// `replay_verify_checked`) — a patch changes what code a tick's
    /// inputs run through, so a mismatched build_hash means "not
    /// comparable", exactly like a version mismatch.
    pub fn build_hash(&self) -> u64 {
        build_hash_of(self.build_id, self.patch_generation)
    }

    /// Records that a hot patch was applied (see `orr_sim::hotpatch`
    /// module docs / the design doc's decision #10): bumps
    /// `patch_generation`, which changes [`Simulation::build_hash`] from
    /// this point on. Call this from whatever applies the patch (a
    /// `subsecond::register_handler` callback in a real dev loop, or a
    /// test that wants to simulate one).
    pub fn on_patch_applied(&mut self) {
        self.patch_generation = self.patch_generation.wrapping_add(1);
    }

    /// Installs (or with `None` removes) the observer of later steps. It gets
    /// no access to the frame and is not part of snapshots, checksums or the
    /// build hash.
    pub fn set_step_observer(&mut self, observer: Option<Arc<dyn StepObserver>>) {
        self.observer = observer;
    }

    pub fn build_id(&self) -> u64 {
        self.build_id
    }

    pub fn patch_generation(&self) -> u32 {
        self.patch_generation
    }

    pub fn registry(&self) -> &Arc<ComponentRegistry> {
        &self.registry
    }

    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    pub fn frame_mut(&mut self) -> &mut Frame {
        &mut self.frame
    }

    pub fn tick(&self) -> u64 {
        self.frame.tick()
    }

    pub fn tick_rate(&self) -> u32 {
        self.tick_rate
    }

    pub fn checksum(&self) -> u64 {
        self.frame.checksum()
    }

    /// Overwrites this simulation's frame with `snapshot`'s contents (used
    /// by `orr_session` to restore a ring-buffer snapshot before
    /// resimulating). Both frames must share the same registry.
    pub fn restore(&mut self, snapshot: &Frame) {
        self.frame.copy_from(snapshot);
    }

    /// Runs every system once, in fixed registration order, applying each
    /// system's deferred [`Commands`] immediately after it runs (so
    /// entity/component changes are visible to the *next* system this
    /// tick, and structural changes are always applied in
    /// `(system order, recorded order)` — deterministic regardless of any
    /// future parallel execution).
    ///
    /// **Parallel execution hook**: systems whose declared component access
    /// sets don't overlap could run concurrently (per the design doc, plain
    /// integer arithmetic is order-independent) as long as command-buffer
    /// application stays serialized in `(system order, entity id)` order.
    /// `Simulation` intentionally exposes `systems` as a linear `Vec` and
    /// runs them sequentially so that hook can be added later (e.g. a
    /// rayon-backed executor keyed on `QueryTuple::component_ids`) without
    /// changing this method's external behavior for non-overlapping
    /// systems.
    pub fn step(&mut self, inputs: &TickInputs<G::Input, G::Command>) -> Vec<SimEvent<G::Event>> {
        self.step_with_debug(inputs, &[])
    }

    /// Applies one debug command to the current frame, at the boundary
    /// between two ticks. See [`DebugCommand`].
    pub fn apply_debug(&mut self, cmd: &DebugCommand) -> Result<Option<orr_ecs::Entity>, DebugError> {
        cmd.apply(&mut self.frame)
    }

    /// Like [`Simulation::step`], but first applies `debug` in order, at the
    /// tick boundary. A command that fails its check is skipped. The error
    /// depends only on the frame, so every replay skips it too.
    pub fn step_with_debug(
        &mut self,
        inputs: &TickInputs<G::Input, G::Command>,
        debug: &[DebugCommand],
    ) -> Vec<SimEvent<G::Event>> {
        let observer = self.observer.as_deref();
        if let Some(observer) = observer {
            observer.tick_started();
        }
        for cmd in debug {
            let _ = cmd.apply(&mut self.frame);
        }
        let tick = self.frame.tick() + 1;
        self.frame.set_tick(tick);
        let mut events = Vec::new();

        for (i, sys) in self.systems.iter_mut().enumerate() {
            if let Some(observer) = observer {
                observer.system_started(i, sys.name());
            }
            let mut ctx = SimContext {
                frame: &mut self.frame,
                inputs,
                tick,
                system_index: i as u16,
                seq: 0,
                events: &mut events,
                commands: &mut self.commands,
            };
            // Every system call goes through this one indirection point —
            // see `crate::hotpatch` for why (function-level hot patching,
            // off by default behind the `hotpatch` feature).
            invoke_system::<G>(sys.as_mut(), &mut ctx);
            self.commands.apply(&mut self.frame);
            if let Some(observer) = observer {
                observer.system_finished(i);
            }
        }

        if let Some(observer) = observer {
            observer.tick_finished();
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::{build_hash_of, frame_build_id, mix64};

    #[test]
    fn frame_build_ids_are_format_bound_and_nonzero() {
        const ARENA: u64 = frame_build_id(0x0A2E_4A00_0001);
        const PHYSICS: u64 = frame_build_id(0x0A2E_4A00_0002);
        assert_ne!(ARENA, PHYSICS);
        for (raw, versioned) in [(0x0A2E_4A00_0001, ARENA), (0x0A2E_4A00_0002, PHYSICS)] {
            assert_ne!(versioned, 0);
            assert_ne!(versioned, raw);
            assert_ne!(build_hash_of(versioned, 0), build_hash_of(raw, 0));
            let old_format_id = 0x4f52_5246_0000_0000 | u64::from(orr_ecs::FRAME_FORMAT_VERSION - 1);
            assert_ne!(versioned, mix64(raw ^ mix64(old_format_id)));
        }
        // The one nonzero input that would otherwise mix to zero must
        // never turn build checking off by accident.
        let zero_mix_input = mix64(0x4f52_5246_0000_0000 | u64::from(orr_ecs::FRAME_FORMAT_VERSION));
        assert_ne!(zero_mix_input, 0);
        assert_ne!(frame_build_id(zero_mix_input), 0);
    }

    #[test]
    fn zero_build_identity_remains_explicitly_untracked() {
        assert_eq!(frame_build_id(0), 0);
        assert_eq!(build_hash_of(frame_build_id(0), 0), 0);
        assert_eq!(build_hash_of(frame_build_id(0), 99), 0);
    }
}
