//! A hook that tells tools when each system of a tick has run.

/// Is told about the progress of every tick a [`crate::Simulation`] runs
/// (see [`crate::Simulation::set_step_observer`]).
///
/// It exists for tools such as a profiler. This crate has no clock, so the
/// observer brings its own. It gets no access to the `Frame`, the inputs or
/// the events, so it cannot change a tick: a run with an observer has the
/// same checksums as one without.
///
/// Ticks that are run again (a seek, a rollback) are reported again.
pub trait StepObserver: Send {
    /// The systems of `tick` are about to run. Debug commands of the tick
    /// are already applied.
    fn tick_started(&mut self, tick: u64);
    /// The system at `index` (its place in [`crate::Game::systems`]) has
    /// run, and its deferred commands are applied.
    fn system_finished(&mut self, index: u16, name: &'static str);
    /// Every system of `tick` has run.
    fn tick_finished(&mut self, tick: u64);
}
