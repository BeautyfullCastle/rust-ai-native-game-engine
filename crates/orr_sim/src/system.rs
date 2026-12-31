use crate::context::SimContext;
use crate::game::Game;

/// One step of a [`crate::Simulation`]'s fixed, ordered pipeline.
///
/// Systems run strictly in registration order today
/// (`Simulation::step` — see its doc comment for the parallel-execution
/// hook this leaves for later: systems whose declared/inferred component
/// access sets don't overlap could run concurrently and still produce a
/// bit-identical result, per the design doc's determinism rules, but M0
/// keeps the executor single-threaded and sequential for simplicity).
pub trait System<G: Game>: Send {
    /// A stable name for diagnostics/profiling (NET panel, schedule view).
    fn name(&self) -> &'static str;
    fn run(&mut self, ctx: &mut SimContext<G>);
}

/// Any plain `fn(&mut SimContext<G>)` (or non-capturing closure coercible to
/// one) is a [`System`]. Its name is the function pointer type, so every
/// function system reports the same name; the macro [`crate::fn_systems!`]
/// keeps the names of the functions.
impl<G: Game> System<G> for fn(&mut SimContext<G>) {
    fn name(&self) -> &'static str {
        core::any::type_name::<Self>()
    }
    fn run(&mut self, ctx: &mut SimContext<G>) {
        (self)(ctx)
    }
}

/// A plain function with the name that the profilers show.
struct NamedFn<G: Game> {
    name: &'static str,
    run: fn(&mut SimContext<G>),
}

impl<G: Game> System<G> for NamedFn<G> {
    fn name(&self) -> &'static str {
        self.name
    }
    fn run(&mut self, ctx: &mut SimContext<G>) {
        (self.run)(ctx)
    }
}

/// One system of [`crate::fn_systems!`].
#[doc(hidden)]
pub fn named_system<G: Game>(name: &'static str, run: fn(&mut SimContext<G>)) -> Box<dyn System<G>> {
    Box::new(NamedFn { name, run })
}

/// Builds a [`crate::Game::systems`] pipeline from plain functions, run in
/// the order of the list. Each system has the name of its function, so
/// `orr profile` and `--times` of a game window tell them apart.
///
/// `use orr_sim::fn_systems;` brings this macro and the function of the same
/// name. The function `fn_systems([gravity, bounce])` runs the same, without
/// the names.
///
/// ```
/// # use orr_sim::{fn_systems, Game, SimContext, System};
/// # struct Demo;
/// # impl Game for Demo {
/// #     type Input = u32; type Command = (); type Event = (); type Config = ();
/// #     fn register(_: &mut orr_sim::ComponentRegistryBuilder) {}
/// #     fn setup(_: &mut orr_sim::Frame, _: &()) {}
/// fn systems() -> Vec<Box<dyn System<Self>>> {
///     fn_systems![gravity, bounce]
/// }
/// # }
/// # fn gravity(_: &mut SimContext<Demo>) {}
/// # fn bounce(_: &mut SimContext<Demo>) {}
/// # let names: Vec<_> = Demo::systems().iter().map(|system| system.name()).collect();
/// # assert_eq!(names, ["gravity", "bounce"]);
/// ```
#[macro_export]
macro_rules! fn_systems {
    ($($system:expr),* $(,)?) => {
        ::std::vec![$($crate::named_system(::core::stringify!($system), $system)),*]
    };
}

/// Like the macro [`crate::fn_systems!`], for functions in an array: they
/// lose their names, so a profiler cannot tell them apart.
///
/// ```
/// # use orr_sim::{fn_systems, Game, SimContext, System};
/// # struct Demo;
/// # impl Game for Demo {
/// #     type Input = u32; type Command = (); type Event = (); type Config = ();
/// #     fn register(_: &mut orr_sim::ComponentRegistryBuilder) {}
/// #     fn setup(_: &mut orr_sim::Frame, _: &()) {}
/// fn systems() -> Vec<Box<dyn System<Self>>> {
///     fn_systems([gravity, bounce])
/// }
/// # }
/// # fn gravity(_: &mut SimContext<Demo>) {}
/// # fn bounce(_: &mut SimContext<Demo>) {}
/// ```
pub fn fn_systems<G: Game, const N: usize>(
    systems: [fn(&mut SimContext<G>); N],
) -> Vec<Box<dyn System<G>>> {
    systems
        .into_iter()
        .map(|system| Box::new(system) as Box<dyn System<G>>)
        .collect()
}
