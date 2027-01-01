//! The rules of a game in a `#[test]`: no window, no clock, one tick after the other (see [`RulesTest`]).

use std::collections::{BTreeMap, VecDeque};

use orr_bridge::{FrameView, PlayerSlot, RawPlayerSignal};
use orr_ecs::level::{self, Level};
use orr_ecs::{Entity, Frame, FramePart};
use orr_reflect::{Scene, TypeRegistry};
use orr_session::ReplayReader;
use orr_sim::{Game, Simulation, TickInputs};

use crate::app::{bake_start, parse_scene, DEFAULT_SEED, DEFAULT_TICK_RATE};
use crate::recording;

/// Runs the rules of a game from its level in a test, as [`crate::App`] runs them without a server: every player joins
/// in the first tick. A game that calls [`crate::App::seed`] gives the test the same seed, with [`RulesTest::seed`].
/// [`crate::App::tick_rate`] changes nothing here: rules count ticks and cannot read how many of them make a second.
///
/// ```ignore
/// let mut game = RulesTest::<Collect>::new(include_str!("../scenes/level.scene.yaml"), scene_types, 1);
/// let player = game.entity("player");              // a name in the scene file
/// game.hold(PlayerSlot(0), Move { dx: 1, dy: 0 }); // until the next `hold`
/// let events = game.run(30);
/// assert_eq!(game.frame().get::<Pos>(player).unwrap().x, fp!(3));
/// game.check_replay();
/// ```
///
/// A game that starts from [`Game::setup`] and has no scene file starts with [`RulesTest::from_setup`]. A game that
/// somebody played with `--record` runs again with [`RulesTest::from_recording`].
///
/// It is for tests, so what goes wrong is a panic that says why.
pub struct RulesTest<G: Game> {
    /// Makes the first frame again, for another seed. A recording has only the one it was played with.
    make: Option<Make<G>>,
    seed: u64,
    /// The levels that the rules can enter, and the function that registers the types of their files.
    levels: Vec<Level>,
    register: Option<fn(&mut TypeRegistry)>,
    /// A tick or an edit came after the first frame.
    begun: bool,
    sim: Simulation<G>,
    names: Names,
    /// The names of each level's entities, in the order of its file.
    level_names: Vec<Vec<Option<String>>>,
    /// The entities that `names` knows from the last level that the rules entered.
    entered: Vec<Entity>,
    /// The inputs, commands and signals of the next tick.
    next: TickInputs<G::Input, G::Command>,
    /// The ticks of a recording that did not run yet. They come before `next`.
    recorded: VecDeque<TickInputs<G::Input, G::Command>>,
    parts: Vec<Part<G>>,
}

/// The entities by their names in the level, or `None` for a game that did not start from one.
type Names = Option<BTreeMap<String, Option<Entity>>>;

/// The first frame, from the seed and the levels.
type Make<G> = Box<dyn Fn(u64, &[Level]) -> (Simulation<G>, Names) + Send>;

/// What one tick got, and the state after it.
type Ticked<G> = (TickInputs<<G as Game>::Input, <G as Game>::Command>, State);

/// The checksum of a frame and those of its parts.
#[derive(PartialEq)]
struct State {
    checksum: u64,
    parts: Vec<(FramePart, u64)>,
}

impl State {
    fn of(frame: &Frame) -> Self {
        Self { checksum: frame.checksum(), parts: frame.part_checksums() }
    }

    /// What differs from `other`, a state of the same game, in words.
    fn difference(&self, other: &Self) -> String {
        let parts = self.parts.iter().zip(&other.parts).filter(|(one, two)| one != two);
        let names: Vec<_> = parts.map(|((part, _), _)| in_words(*part)).collect();
        if names.is_empty() { "the tick number".into() } else { names.join(", ") }
    }
}

fn in_words(part: FramePart) -> String {
    match part {
        FramePart::Entities => "the entities (another one was spawned or despawned)".into(),
        FramePart::Singleton("orr_sim::FrameRng") => "the random numbers (`ctx.rng()` was used another number of times)".into(),
        FramePart::Component(name) | FramePart::Singleton(name) => format!("`{name}`"),
        FramePart::List(name) => format!("the lists of `{name}`"),
    }
}

/// The ticks from the start, or from one [`RulesTest::edit`], up to the next one.
struct Part<G: Game> {
    first: Frame,
    ticks: Vec<Ticked<G>>,
}

/// Gives the names of one scene file to its entities. A name that two of them have names none of them.
fn named<'a>(entities: impl IntoIterator<Item = (Option<&'a String>, Entity)>) -> BTreeMap<String, Option<Entity>> {
    let mut names = BTreeMap::new();
    for (name, entity) in entities {
        if let Some(name) = name {
            names.entry(name.clone()).and_modify(|known| *known = None).or_insert(Some(entity));
        }
    }
    names
}

fn names_of(scene: &Scene) -> Vec<Option<String>> {
    scene.entities.values().map(|entity| entity.name.clone()).collect()
}

fn baked<G: Game>(scene: &Scene, types: &TypeRegistry, name: &str) -> Level {
    scene.bake_level(types, &Simulation::<G>::build_registry()).unwrap_or_else(|why| panic!("{name}: {why}"))
}

impl<G: Game> RulesTest<G> {
    /// The first frame of `level`, the text of a scene file. `register` is the function that [`crate::App::scene`]
    /// takes, and `players` the number of seats.
    pub fn new(level: &str, register: fn(&mut TypeRegistry), players: u8) -> Self {
        let (scene, types) = parse_scene::<G>(level, "the level", register).unwrap_or_else(|why| panic!("{why}"));
        let levels = if level::is_registered(&Frame::new(Simulation::<G>::build_registry())) { vec![baked::<G>(&scene, &types, "the level")] } else { Vec::new() };
        let level_names = vec![names_of(&scene)];
        let make = move |seed, levels: &[Level]| {
            let mut names = BTreeMap::new();
            let sim = Simulation::<G>::with_setup(DEFAULT_TICK_RATE, seed, 0, |frame| {
                let index = bake_start(&scene, &types, levels, frame).unwrap_or_else(|why| panic!("the level: {why}"));
                names = named(scene.entities.iter().filter_map(|(guid, entity)| Some((entity.name.as_ref(), index.entity(guid)?))));
            });
            (sim, Some(names))
        };
        Self { register: Some(register), level_names, ..Self::start(Box::new(make), levels, players) }
    }

    /// The texts of the scene files that the game gives to [`crate::App::levels`], the levels after the one of
    /// [`RulesTest::new`]. Right after the start, as [`RulesTest::seed`].
    ///
    /// ```ignore
    /// let mut game = RulesTest::<Collect>::new(LEVEL_1, scene_types, 1).levels(&[LEVEL_2, LEVEL_3]);
    /// // ... collect all coins ...
    /// assert_eq!(game.frame().level(), 1);
    /// ```
    ///
    /// After the rules enter a level, [`RulesTest::entity`] knows the names of its file.
    pub fn levels(mut self, others: &[&str]) -> Self {
        let register = self.register.expect("`levels` needs the first level: start the test with `RulesTest::new`");
        assert!(!self.levels.is_empty(), "{}", level::LevelError::NotRegistered);
        self.levels.truncate(1);
        self.level_names.truncate(1);
        for (number, text) in (1..).zip(others) {
            let name = format!("level {number}");
            let (scene, types) = parse_scene::<G>(text, &name, register).unwrap_or_else(|why| panic!("{why}"));
            self.levels.push(baked::<G>(&scene, &types, &name));
            self.level_names.push(names_of(&scene));
        }
        self.start_again("levels");
        self
    }

    /// Makes the first frame again, for the method `what`.
    fn start_again(&mut self, what: &str) {
        assert!(!self.begun, "`{what}` comes right after the start of the test, before the first `run` or `edit`");
        let make = self.make.as_ref().expect("a recording has the seed that it was played with");
        (self.sim, self.names) = make(self.seed, &self.levels);
        self.parts = vec![Part { first: self.sim.frame().clone(), ticks: Vec::new() }];
    }

    /// The first frame that [`Game::setup`] makes from `config`, for a game that calls no [`crate::App::scene`].
    ///
    /// ```ignore
    /// let mut game = RulesTest::<StarPick>::from_setup((), 1);
    /// let (player, _) = game.frame().iter::<Score>().next().unwrap(); // a setup gives no names
    /// ```
    pub fn from_setup(config: G::Config, players: u8) -> Self {
        let make = move |seed, _: &[Level]| {
            let sim = Simulation::with_setup(DEFAULT_TICK_RATE, seed, 0, |frame| G::setup(frame, &config));
            (sim, None)
        };
        Self::start(Box::new(make), Vec::new(), players)
    }

    /// The game that somebody played with `--record`, from its first frame. [`RulesTest::run`] gives the rules of this
    /// build what the players did in each tick, so a bug that was played once is a test: it fails until the rule is
    /// right, and stays as a check of it. `file` is what the recording holds.
    ///
    /// ```ignore
    /// let mut game = RulesTest::<Collect>::from_recording(include_bytes!("bug.orrp"));
    /// game.run(game.recorded_ticks()); // or only up to the tick that matters
    /// let (_, score) = game.frame().iter::<Score>().next().unwrap(); // a recording gives no names
    /// ```
    ///
    /// After the last recorded tick the players keep holding what they held in it, and the test goes on as any other.
    /// Changes of the level file do not show: the first frame is in the recording. A change of the components, inputs
    /// or commands makes the file unreadable; then play and record it again.
    pub fn from_recording(file: &[u8]) -> Self {
        let recording = ReplayReader::<G>::parse(file).unwrap_or_else(|e| panic!("the recording: {}", recording::in_words(&e)));
        assert!(!recording.has_debug_commands(), "the recording has edits of a live game (`orr set`), which a test cannot run");
        let sim = recording.start().unwrap_or_else(|e| panic!("the recording: {}", recording::in_words(&e)));
        let sim = sim.expect("the recording has no first frame: record the game with `--record`");
        let players = recording.header.player_count;
        assert!(players > 0, "the recording has no players");
        let recorded: VecDeque<_> = (sim.tick() + 1..=recording.last_tick())
            .map(|tick| recording.tick_inputs(tick).unwrap_or_else(|| panic!("the recording has no tick {tick}: the file is damaged")))
            .collect();
        let next = TickInputs::new(sim.tick() + 1, players);
        let parts = vec![Part { first: sim.frame().clone(), ticks: Vec::new() }];
        Self { make: None, seed: recording.header.seed, levels: Vec::new(), register: None, begun: false, sim, names: None, next, recorded, parts, level_names: Vec::new(), entered: Vec::new() }
    }

    /// How many ticks of the recording did not run yet: 0 after its end, and in a test without a recording.
    pub fn recorded_ticks(&self) -> u32 {
        u32::try_from(self.recorded.len()).unwrap_or(u32::MAX)
    }

    fn start(make: Make<G>, levels: Vec<Level>, players: u8) -> Self {
        assert!(players > 0, "a game has at least one player");
        let mut next = TickInputs::new(1, players);
        (0..players).for_each(|slot| next.push_signal(RawPlayerSignal::added(PlayerSlot(slot))));
        let (sim, names) = make(DEFAULT_SEED, &levels);
        let parts = vec![Part { first: sim.frame().clone(), ticks: Vec::new() }];
        Self { make: Some(make), seed: DEFAULT_SEED, levels, register: None, begun: false, sim, names, next, recorded: VecDeque::new(), parts, level_names: Vec::new(), entered: Vec::new() }
    }

    /// The seed of the random numbers, as in [`crate::App::seed`] (default 42). Right after the start, before the
    /// first [`RulesTest::run`] or [`RulesTest::edit`]: the first frame is made again.
    ///
    /// ```ignore
    /// for seed in 0..20 {
    ///     let mut game = RulesTest::<Collect>::new(LEVEL, scene_types, 1).seed(seed);
    /// }
    /// ```
    pub fn seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self.start_again("seed");
        self
    }

    /// Learns the names of the level that the rules entered since the last call.
    fn learn_names(&mut self) {
        let frame = self.sim.frame();
        let entered = level::entered(frame);
        if entered == self.entered {
            return;
        }
        if let (Some(names), Some(level)) = (&mut self.names, self.level_names.get(level::current(frame) as usize)) {
            names.extend(named(level.iter().map(Option::as_ref).zip(entered.iter().copied())));
        }
        self.entered = entered;
    }

    /// The entity with this name in the scene file of the level that is played. A name that this file does not have is
    /// the one of an earlier level, for a player that [`level::enter_keeping`] took along. The entity may be gone by
    /// now: `frame().exists(entity)` says so. Ask again after the rules entered a level, also the same one: its
    /// entities are new.
    pub fn entity(&self, name: &str) -> Entity {
        let Some(names) = &self.names else {
            panic!("no entity has the name {name:?}: `Game::setup` gives no names, and a recording has none. Find it by its components, with `frame().iter()`")
        };
        match names.get(name) {
            Some(Some(entity)) => *entity,
            Some(None) => panic!("the level has more than one entity with the name {name:?}"),
            None => panic!("the level has no entity {name:?}, only {:?}", names.keys().collect::<Vec<_>>()),
        }
    }

    /// The state of the game now.
    pub fn frame(&self) -> FrameView<'_> {
        FrameView::of(self.sim.frame())
    }

    /// The player at `slot` gives this input in every tick from the next one on.
    pub fn hold(&mut self, slot: PlayerSlot, input: G::Input) {
        self.check(slot);
        self.next.set_input(slot, input);
    }

    /// The player at `slot` sends a command, which the next tick gets.
    pub fn send(&mut self, slot: PlayerSlot, command: G::Command) {
        self.check(slot);
        self.next.push_command(slot, command);
    }

    /// A player joins, loses the connection, comes back or is removed in the next tick. All of them join in the first.
    pub fn signal(&mut self, signal: RawPlayerSignal) {
        self.check(signal.slot);
        self.next.push_signal(signal);
    }

    fn check(&self, slot: PlayerSlot) {
        let players = self.next.player_count();
        assert!(slot.0 < players, "there is no {slot:?}: the test has {players} player(s), from PlayerSlot(0)");
        let left = self.recorded.len();
        assert!(left == 0, "the recording says what the players do for {left} more tick(s): `run` them first");
    }

    /// Changes the state between two ticks, to set up what the test is about.
    pub fn edit(&mut self, change: impl FnOnce(&mut Frame)) {
        self.begun = true;
        change(self.sim.frame_mut());
        self.learn_names();
        let first = self.sim.frame().clone();
        match self.parts.last_mut() {
            Some(part) if part.ticks.is_empty() => part.first = first,
            _ => self.parts.push(Part { first, ticks: Vec::new() }),
        }
    }

    /// Runs `ticks` ticks and returns their events, the oldest first.
    pub fn run(&mut self, ticks: u32) -> Vec<G::Event> {
        let mut events = Vec::new();
        for _ in 0..ticks {
            self.begun = true;
            let inputs = self.recorded.pop_front().unwrap_or_else(|| self.next.clone());
            // Inputs stay for the ticks after this one, commands and signals do not.
            self.next = TickInputs::new(inputs.tick() + 1, inputs.player_count());
            for slot in (0..inputs.player_count()).map(PlayerSlot) {
                self.next.set_input(slot, *inputs.input(slot));
            }
            events.extend(self.sim.step(&inputs).into_iter().map(|event| event.payload));
            let part = self.parts.last_mut().expect("there is always a part");
            part.ticks.push((inputs, State::of(self.sim.frame())));
            self.learn_names();
        }
        events
    }

    /// Runs every tick so far a second time, from the first frame and with the same inputs, and panics at the first
    /// tick that comes out different. The message names the components that differ: look at the rules that write them.
    ///
    /// The engine does the same when it corrects a guess in a networked game. Rules pass when they use only the
    /// frame, the inputs, the commands and `ctx.rng()`. A `static`, a field of a [`orr_sim::System`], the clock or the
    /// order of a `HashMap` makes them fail.
    pub fn check_replay(&mut self) {
        for part in &self.parts {
            self.sim.restore(&part.first);
            for (inputs, before) in &part.ticks {
                self.sim.step(inputs);
                let now = State::of(self.sim.frame());
                assert!(
                    now == *before,
                    "tick {} came out different the second time, in: {}. The rules use something that is not in the frame, such \
                     as a static, a field of a system, the clock or the order of a HashMap",
                    inputs.tick(),
                    now.difference(before)
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use bytemuck::{Pod, Zeroable};
    use orr_reflect::Reflect;
    use orr_sim::{decode_pod, encode_pod, fn_systems, player_signals, ComponentRegistryBuilder, PlayerSignal, Players, SimCommand, SimContext, System};

    use super::*;

    const ONE: PlayerSlot = PlayerSlot(0);
    const TWO: PlayerSlot = PlayerSlot(1);

    /// Counts what reaches the rules.
    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Pod, Zeroable, Reflect)]
    struct Count {
        inputs: u32,
        commands: u32,
        joined: u32,
        left: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Pod, Zeroable)]
    struct Ping(u32);

    impl SimCommand for Ping {
        fn encode(&self, out: &mut Vec<u8>) {
            encode_pod(self, out);
        }
        fn decode(bytes: &[u8]) -> Option<Self> {
            decode_pod(bytes)
        }
    }

    thread_local! {
        /// What the rules must not have: a state outside of the frame.
        static HIDDEN: Cell<u32> = const { Cell::new(0) };
    }

    struct Counting;

    impl Game for Counting {
        type Input = u32;
        type Command = Ping;
        type Event = u32;
        type Config = u32;
        fn register(builder: &mut ComponentRegistryBuilder) {
            builder.register_component::<Count>("Count");
        }
        /// Not called for a level: its counter starts at 0.
        fn setup(frame: &mut Frame, start: &u32) {
            let counter = frame.spawn();
            frame.add(counter, Count { inputs: *start, ..Count::default() });
        }
        fn systems() -> Vec<Box<dyn System<Self>>> {
            let mut systems = vec![player_signals::<Self>()];
            systems.extend(fn_systems![count]);
            systems
        }
    }

    impl Players for Counting {
        type Player = ();
        fn on_player(frame: &mut Frame, signal: PlayerSignal<()>) {
            for (_, (count,)) in frame.query::<(&mut Count,)>() {
                match signal {
                    PlayerSignal::Added { .. } => count.joined += 1,
                    _ => count.left += 1,
                }
            }
        }
    }

    /// An input of 100 uses the hidden state, one of 200 a random number. With 300 and 400 the hidden state decides
    /// about a random number and a spawn.
    fn count(ctx: &mut SimContext<Counting>) {
        let (one, two) = (*ctx.inputs.input(ONE), *ctx.inputs.input(TWO));
        let sent: u32 = ctx.inputs.commands().iter().map(|(slot, ping)| ping.0 * u32::from(slot.0)).sum();
        for (_, (count,)) in ctx.frame.query::<(&mut Count,)>() {
            count.inputs += one + 10 * two;
            count.commands += sent;
            if one == 100 {
                count.inputs += HIDDEN.replace(HIDDEN.get() + 1);
            }
        }
        if one == 300 && HIDDEN.replace(1) == 0 {
            ctx.rng().next_u32();
        }
        if one == 400 && HIDDEN.replace(1) == 0 {
            ctx.frame.spawn();
        }
        if one == 200 {
            let drawn = ctx.rng().next_u32();
            ctx.emit(drawn);
        }
        if sent > 0 {
            ctx.emit(sent);
        }
    }

    const LEVEL: &str = "schema: orr.scene/1\nentities:\n  e_00000001:\n    name: counter\n    Count: { inputs: 0, commands: 0, joined: 0, left: 0 }\n  e_00000002:\n    name: twin\n  e_00000003:\n    name: twin\n";

    fn types(types: &mut TypeRegistry) {
        types.register_component::<Count>("Count");
    }

    fn start() -> (RulesTest<Counting>, impl Fn(&RulesTest<Counting>) -> Count) {
        let game = RulesTest::new(LEVEL, types, 2);
        let counter = game.entity("counter");
        (game, move |game| *game.frame().get::<Count>(counter).unwrap())
    }

    #[test]
    fn an_input_stays_and_a_command_and_a_signal_reach_one_tick() {
        let (mut game, count) = start();
        game.hold(ONE, 1);
        assert!(game.run(3).is_empty());
        assert_eq!(count(&game), Count { inputs: 3, joined: 2, ..Count::default() });
        game.hold(TWO, 1);
        game.send(TWO, Ping(7));
        game.signal(RawPlayerSignal::disconnected(TWO));
        assert_eq!(game.run(2), [7]);
        assert_eq!(count(&game), Count { inputs: 25, commands: 7, joined: 2, left: 1 });
        assert_eq!(game.frame().tick(), 5);
    }

    #[test]
    fn rules_that_use_only_the_frame_pass_the_replay_also_after_an_edit() {
        let (mut game, count) = start();
        let counter = game.entity("counter");
        game.hold(ONE, 2);
        game.edit(|frame| frame.get_mut::<Count>(counter).unwrap().inputs = 1000);
        game.run(4);
        game.edit(|frame| frame.get_mut::<Count>(counter).unwrap().inputs = 0);
        game.send(TWO, Ping(3));
        game.run(4);
        let before = (count(&game), game.frame().tick());
        game.check_replay();
        assert_eq!((count(&game), game.frame().tick()), before, "and the test goes on from where it was");
        game.run(1);
        assert_eq!(count(&game).inputs, 10);
        game.check_replay();
    }

    /// What `App` runs without a server.
    fn window(seed: u64, start: u32) -> orr_session::PlaySession<Counting> {
        let config = orr_session::PlayConfig::new(2, seed, DEFAULT_TICK_RATE);
        let mut window = orr_session::PlaySession::new(config, start);
        window.announce_players().unwrap();
        window
    }

    #[test]
    fn a_game_without_a_level_starts_from_its_setup_and_plays_like_the_window() {
        let mut game = RulesTest::<Counting>::from_setup(500, 2);
        let mut window = window(DEFAULT_SEED, 500);
        assert_eq!(game.sim.checksum(), window.simulation().checksum(), "the first frame");
        for input in 1..=5 {
            game.hold(TWO, input);
            window.set_input(TWO, input);
            game.run(1);
            window.step_now().unwrap();
            assert_eq!(game.sim.checksum(), window.simulation().checksum(), "tick {input}");
        }
        let (_, count) = game.frame().iter::<Count>().next().unwrap();
        assert_eq!(*count, Count { inputs: 650, joined: 2, ..Count::default() });
        game.check_replay();
    }

    #[test]
    fn a_seed_gives_the_random_numbers_that_the_window_gives_with_it() {
        let drawn = |mut game: RulesTest<Counting>| {
            game.hold(ONE, 200);
            let events = game.run(4);
            game.check_replay();
            events
        };
        let level = || RulesTest::<Counting>::new(LEVEL, types, 2);
        assert_eq!(drawn(level()), drawn(level().seed(DEFAULT_SEED)));
        assert_ne!(drawn(level()), drawn(level().seed(7)));
        let named = level().seed(7);
        assert!(named.frame().get::<Count>(named.entity("counter")).is_some(), "the names stay");

        let mut game = RulesTest::<Counting>::from_setup(3, 2).seed(7);
        let mut window = window(7, 3);
        assert_eq!(game.sim.checksum(), window.simulation().checksum(), "the first frame");
        game.hold(ONE, 200);
        window.set_input(ONE, 200);
        for tick in 1..=4 {
            game.run(1);
            window.step_now().unwrap();
            assert_eq!(game.sim.checksum(), window.simulation().checksum(), "tick {tick}");
        }
        game.check_replay();
    }

    /// A game with random numbers, a command and a player that leaves, as `--record` writes it.
    fn played() -> (orr_session::PlaySession<Counting>, Vec<u32>) {
        let (mut window, mut events) = (window(7, 3), Vec::new());
        for tick in 1..=30 {
            window.set_input(ONE, if tick < 20 { 200 } else { 1 });
            window.set_input(TWO, tick);
            if tick == 9 {
                window.push_command(TWO, Ping(7)).unwrap();
                window.push_signal(RawPlayerSignal::disconnected(TWO)).unwrap();
            }
            events.extend(window.step_now().unwrap().into_iter().map(|event| event.payload));
        }
        (window, events)
    }

    #[test]
    fn a_recording_runs_as_it_was_played_and_the_test_goes_on_after_it() {
        let (mut window, events) = played();
        let mut game = RulesTest::<Counting>::from_recording(&window.save_replay());
        assert_eq!((game.frame().tick(), game.recorded_ticks()), (0, 30));
        let mut again = Vec::new();
        for tick in 1..=30 {
            again.extend(game.run(1));
            assert_eq!(Some(game.sim.checksum()), window.checksum_at(tick), "tick {tick}");
        }
        assert_eq!((again, game.recorded_ticks()), (events, 0));

        // What the players held last stays, the command and the signals do not come again.
        window.step_now().unwrap();
        game.run(1);
        assert_eq!(game.sim.checksum(), window.simulation().checksum());
        window.set_input(TWO, 5);
        window.step_now().unwrap();
        game.hold(TWO, 5);
        game.run(1);
        assert_eq!(game.sim.checksum(), window.simulation().checksum());
        game.check_replay();
    }

    #[test]
    fn a_recording_that_starts_from_a_save_starts_at_its_tick() {
        let (window, _) = played();
        let config = orr_session::PlayConfig::new(2, 7, DEFAULT_TICK_RATE);
        let mut loaded = orr_session::PlaySession::<Counting>::from_frame(config, window.frame()).unwrap();
        loaded.set_input(ONE, 200);
        (0..5).for_each(|_| drop(loaded.step_now().unwrap()));
        let mut game = RulesTest::<Counting>::from_recording(&loaded.save_replay());
        assert_eq!((game.frame().tick(), game.recorded_ticks()), (30, 5));
        game.run(game.recorded_ticks());
        assert_eq!((game.frame().tick(), game.sim.checksum()), (35, loaded.simulation().checksum()));
    }

    #[test]
    #[should_panic(expected = "the recording says what the players do for 28 more tick(s)")]
    fn an_input_in_the_middle_of_a_recording_is_refused() {
        let mut game = RulesTest::<Counting>::from_recording(&played().0.save_replay());
        game.run(2);
        game.hold(ONE, 1);
    }

    #[test]
    #[should_panic(expected = "a recording has the seed that it was played with")]
    fn a_seed_for_a_recording_is_refused() {
        let _ = RulesTest::<Counting>::from_recording(&played().0.save_replay()).seed(1);
    }

    #[test]
    #[should_panic(expected = "the recording: not an ORRP replay file")]
    fn a_file_that_is_no_recording_says_so() {
        RulesTest::<Counting>::from_recording(b"this is the text of some other file, long enough for a header");
    }

    #[test]
    #[should_panic(expected = "`seed` comes right after the start")]
    fn a_seed_after_a_tick_is_refused() {
        let (mut game, _) = start();
        game.run(1);
        let _ = game.seed(7);
    }

    #[test]
    #[should_panic(expected = "`seed` comes right after the start")]
    fn a_seed_after_an_edit_is_refused() {
        let (mut game, _) = start();
        game.edit(|_| {});
        let _ = game.seed(7);
    }

    #[test]
    #[should_panic(expected = "`Game::setup` gives no names")]
    fn a_name_in_a_game_without_a_level_says_how_to_find_the_entity() {
        RulesTest::<Counting>::from_setup(0, 2).entity("counter");
    }

    #[test]
    #[should_panic(expected = "tick 3 came out different the second time, in: `Count`. The rules use")]
    fn rules_with_a_state_outside_of_the_frame_fail_the_replay() {
        let (mut game, _) = start();
        game.run(2);
        game.hold(ONE, 100);
        game.run(5);
        game.check_replay();
    }

    #[test]
    #[should_panic(expected = "tick 1 came out different the second time, in: the random numbers (`ctx.rng()` was used")]
    fn a_random_number_that_is_not_drawn_again_is_named() {
        let (mut game, _) = start();
        HIDDEN.set(0);
        game.hold(ONE, 300);
        game.run(1);
        game.check_replay();
    }

    #[test]
    #[should_panic(expected = "tick 1 came out different the second time, in: the entities (another one was spawned")]
    fn an_entity_that_is_not_spawned_again_is_named() {
        let (mut game, _) = start();
        HIDDEN.set(0);
        game.hold(ONE, 400);
        game.run(1);
        game.check_replay();
    }

    #[test]
    #[should_panic(expected = "the level has no entity \"count\", only [\"counter\", \"twin\"]")]
    fn a_wrong_name_lists_the_names() {
        start().0.entity("count");
    }

    #[test]
    #[should_panic(expected = "more than one entity with the name \"twin\"")]
    fn a_name_of_two_entities_is_refused() {
        start().0.entity("twin");
    }

    #[test]
    #[should_panic(expected = "the test has 2 player(s)")]
    fn a_seat_that_is_not_there_is_refused() {
        start().0.hold(PlayerSlot(2), 1);
    }

    #[test]
    #[should_panic(expected = "the level: ")]
    fn a_broken_level_says_so() {
        RulesTest::<Counting>::new("schema: orr.scene/1\nentities:\n  e_00000001:\n    Nothing: {}\n", types, 1);
    }
}
