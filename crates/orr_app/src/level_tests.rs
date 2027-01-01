//! `App::levels`: the rules go through the scene files of a game.

use std::path::{Path, PathBuf};

use bytemuck::{Pod, Zeroable};
use orr_bridge::Bridge;
use orr_ecs::level;
use orr_games::physics_game::{register_reflect, PhysGame};
use orr_reflect::{Reflect, Scene, TypeRegistry};
use orr_sim::{fn_systems, ComponentRegistryBuilder, Frame, Game, SimContext, System};

use crate::app::App;
use crate::rules_test::RulesTest;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, Pod, Zeroable, Reflect)]
struct Door {
    opens_in: u32,
}

/// The score of the whole game.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, Pod, Zeroable)]
struct Passed {
    doors: u32,
    won: u32,
}

struct Doors;

impl Game for Doors {
    type Input = u32;
    type Command = ();
    type Event = u32;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Door>("Door");
        builder.register_singleton::<Passed>("Passed");
        level::register(builder);
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        fn_systems![open]
    }
}

/// A door that opens leads to the next level.
fn open(ctx: &mut SimContext<Doors>) {
    let mut opened = 0;
    for (_, (door,)) in ctx.frame.query::<(&mut Door,)>() {
        door.opens_in = door.opens_in.saturating_sub(1);
        opened += u32::from(door.opens_in == 0);
    }
    if opened > 0 && ctx.frame.singleton::<Passed>().won == 0 {
        let next = level::current(ctx.frame) + 1;
        let entered = level::enter(ctx.frame, next);
        let passed = ctx.frame.singleton_mut::<Passed>();
        passed.doors += opened;
        passed.won = u32::from(!entered);
        ctx.emit(next);
    }
}

fn types(types: &mut TypeRegistry) {
    types.register_component::<Door>("Door");
}

const ONE: &str = "schema: orr.scene/1\nentities:\n  e_00000001:\n    name: first\n    Door: { opens_in: 3 }\n";
const TWO: &str = "schema: orr.scene/1\nentities:\n  e_00000001:\n    Door: { opens_in: 5 }\n  e_00000002:\n    Door: { opens_in: 9 }\n";

fn files(texts: &[&str]) -> (tempfile::TempDir, Vec<PathBuf>) {
    let folder = tempfile::tempdir().unwrap();
    let paths = texts.iter().enumerate().map(|(number, text)| {
        let path = folder.path().join(format!("level{number}.scene.yaml"));
        std::fs::write(&path, text).unwrap();
        path
    });
    let paths = paths.collect();
    (folder, paths)
}

fn app(paths: &[PathBuf]) -> App<Doors> {
    App::new().scene(&paths[0], types).levels(&paths[1..])
}

#[test]
fn the_rules_go_from_level_to_level_as_in_a_rules_test() {
    let (_folder, paths) = files(&[ONE, TWO]);
    let mut app = app(&paths);
    let mut window = app.build_bridge().unwrap();
    let mut test = RulesTest::<Doors>::new(ONE, types, 1).levels(&[TWO]);
    let first = test.entity("first");
    let mut events = Vec::new();
    for tick in 1..=10 {
        window.step(1);
        events.extend(test.run(1));
        let snapshot = window.snapshot().unwrap();
        assert_eq!(snapshot.predicted().checksum(), test.frame().checksum(), "tick {tick}");
        assert_eq!(snapshot.predicted().level(), u32::from(tick >= 3), "tick {tick}");
    }
    assert_eq!(events, [1, 2], "the second level is the last one");
    assert!(!test.frame().exists(first));
    assert_eq!((test.frame().level_count(), test.frame().count::<Door>()), (2, 2));
    assert_eq!(*test.frame().singleton::<Passed>(), Passed { doors: 2, won: 1 });
    test.check_replay();

    // A restart of the window begins with the first level.
    let again = app.parts.take().unwrap().bridge_from_start();
    assert_eq!(again.snapshot().unwrap().predicted().level(), 0);
}

#[test]
fn a_registered_game_without_more_files_can_start_its_level_again() {
    let mut test = RulesTest::<Doors>::new(ONE, types, 1);
    test.run(1);
    test.edit(|frame| assert!(level::enter(frame, 0)));
    assert_eq!(test.frame().iter::<Door>().next().unwrap().1.opens_in, 3);
    let (_folder, paths) = files(&[ONE]);
    assert_eq!(app(&paths).build_bridge().unwrap().snapshot().unwrap().predicted().level_count(), 1);
}

#[test]
fn levels_that_cannot_work_are_errors_that_say_why() {
    let why = |mut app: App<Doors>| app.build_bridge().err().unwrap().to_string();
    let (_folder, mut paths) = files(&[ONE, "schema: orr.scene/1\nentities:\n  e_00000001:\n    Dor: {}\n"]);
    let broken = why(app(&paths));
    assert!(broken.contains("level1.scene.yaml") && broken.contains("Dor"), "{broken}");
    paths[1] = PathBuf::from("no/such.scene.yaml");
    assert!(why(app(&paths)).contains("no/such.scene.yaml"));
    assert!(why(App::new().levels(&paths[..1])).contains(".scene("));

    let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes/physics_demo.scene.yaml");
    let config = orr_games::physics_game::PhysConfig::new(40, orr_games::physics_game::SceneMode::Rain);
    let unregistered = App::<PhysGame>::with_config(config).scene(&demo, register_reflect).levels([&demo]).build_bridge().err().unwrap();
    assert!(unregistered.to_string().contains("level::register"), "{unregistered}");
}

/// A scene with settings of the physics, contacts, hidden fields and joints between entities.
#[test]
fn a_physics_scene_is_entered_as_it_is_baked() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes/joints_2d_demo.scene.yaml")).unwrap();
    let mut types = TypeRegistry::new();
    register_reflect(&mut types);
    let scene = Scene::parse(&text, &types).unwrap();
    let mut builder = ComponentRegistryBuilder::new();
    PhysGame::register(&mut builder);
    level::register(&mut builder);
    let registry = builder.build();

    let mut baked = Frame::new(registry.clone());
    let index = scene.bake(&types, &mut baked).unwrap();
    let mut entered = Frame::new(registry.clone());
    Scene::default().bake(&types, &mut entered).unwrap(); // the init hooks of the singletons
    level::install(&mut entered, &[scene.bake_level(&types, &registry).unwrap()]).unwrap();
    assert!(level::enter(&mut entered, 0));

    assert_eq!(Scene::unbake(&types, &entered, Some(&index)).unwrap().to_yaml(), Scene::unbake(&types, &baked, Some(&index)).unwrap().to_yaml());
}

#[cfg(feature = "erp")]
#[test]
fn a_game_that_tools_look_at_goes_through_the_levels_too() {
    use crate::cli::Args;
    use std::time::{Duration, Instant};

    let (_folder, paths) = files(&[ONE, TWO]);
    let args = Args::parse("--erp 127.0.0.1:0 --erp-dev".split_whitespace().map(String::from)).unwrap();
    let mut tools = app(&paths).build_tools(&args).unwrap();
    let mut test = RulesTest::<Doors>::new(ONE, types, 1).levels(&[TWO]);
    test.run(4);
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        tools.report().unwrap();
        if let Some(snapshot) = tools.snapshot().filter(|snapshot| snapshot.tick() >= 4 && snapshot.predicted().level() == 1) {
            test.run((snapshot.tick() - 4) as u32);
            assert_eq!(snapshot.predicted().checksum(), test.frame().checksum());
            break;
        }
        assert!(Instant::now() < end, "the window did not get the second level");
        std::thread::sleep(Duration::from_millis(2));
    }
}
