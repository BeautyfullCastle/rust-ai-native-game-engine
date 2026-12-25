//! [`StepObserver`]: the seam a host uses to watch a step, for example to time it.
//!
//! This crate reads no clock. The observer only hears where the step is, never
//! sees the frame, and so cannot change the simulation.

/// Told how [`Simulation::step`](crate::Simulation::step) runs. See
/// [`Simulation::set_step_observer`](crate::Simulation::set_step_observer).
///
/// One step calls `tick_started`, then `system_started` and `system_finished`
/// for each system in schedule order, then `tick_finished`.
pub trait StepObserver: Send + Sync {
    /// A step begins.
    fn tick_started(&self);
    /// System `index` of the schedule, named [`System::name`](crate::System::name), begins.
    fn system_started(&self, index: usize, name: &'static str);
    /// System `index` returned and its deferred commands are applied.
    fn system_finished(&self, index: usize);
    /// The step is done.
    fn tick_finished(&self);
}
