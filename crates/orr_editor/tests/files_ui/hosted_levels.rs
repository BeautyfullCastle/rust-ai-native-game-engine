//! The levels of a connected game: the editor knows its types only from the host.

use super::*;
use bytemuck::{Pod, Zeroable};
use orr_edit::EditorDoc;
use orr_reflect::{Reflect, TypeRegistry};
use orr_remote::{GameHooks, LocalHost};
use orr_sim::{ComponentRegistryBuilder, Frame, Game, Simulation, System};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Coin {
    #[reflect(range = "0..=9")]
    pub worth: u32,
}

struct Coins;

impl Game for Coins {
    type Input = u32;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Coin>("Coin");
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        Vec::new()
    }
}

fn types() -> TypeRegistry {
    let mut types = TypeRegistry::new();
    types.register_component::<Coin>("Coin");
    types
}

fn level(coins: usize) -> String {
    let mut text = "schema: orr.scene/1\nentities:\n".to_owned();
    for coin in 1..=coins {
        text += &format!("  e_{coin:08x}:\n    name: coin{coin}\n    Coin: {{ worth: 1 }}\n");
    }
    text + "singletons: {}\n"
}

/// A host like the one of a game started with `--erp`.
fn serve(scene: PathBuf, folder: bool) -> LocalHost {
    LocalHost::spawn::<Coins>(move || {
        let mut config = ServerConfig::new(Auth::DevNoAuth);
        config.limits.scene_path = Some(scene.clone());
        config.limits.allow_scene_folder = folder;
        config.limits.game = GameHooks { user_game: true, ..GameHooks::new("Coins") };
        let text = std::fs::read_to_string(&scene).map_err(|e| e.to_string())?;
        let registry = Simulation::<Coins>::build_registry();
        let doc = EditorDoc::from_yaml(&text, types(), registry, 1).map_err(|e| e.to_string())?;
        Ok((doc, config))
    })
    .expect("start the host")
}

fn attach(host: &LocalHost) -> Editor {
    let mut editor = Editor::attach(host.url().expect("listening"), None).expect("attach");
    editor.sync();
    editor
}

fn last_error(h: &Harness<'_, EditorApp>) -> String {
    let log = h.state().editor.log();
    let error = log.iter().rfind(|message| message.error);
    error.map(|message| message.text.clone()).unwrap_or_default()
}

#[test]
fn a_level_of_the_connected_game_opens_from_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("동전 게임");
    let scenes = root.join("scenes");
    std::fs::create_dir_all(scenes.join("old")).unwrap();
    std::fs::write(root.join("orr.project.json"), b"{}").unwrap();
    let first = scenes.join("level.scene.yaml");
    let second = scenes.join("둘째 level.scene.yaml");
    std::fs::write(&first, level(1)).unwrap();
    std::fs::write(&second, level(2)).unwrap();
    std::fs::write(scenes.join("old").join("third.scene.yaml"), level(3)).unwrap();
    std::fs::write(scenes.join("bad.scene.yaml"), level(1).replace("worth: 1", "worth: 10")).unwrap();
    std::fs::copy(default_scene_path(), scenes.join("physics.scene.yaml")).unwrap();

    let host = serve(first.clone(), true);
    let mut h = harness(attach(&host), false);
    wait_for(&mut h, "the scan", |h| shows(h, "둘째 level.scene.yaml"));
    assert!(shows(&h, "level.scene.yaml") && shows(&h, "Other games' scenes (2)"));

    // The host refuses a scene outside its folder of levels, so the list says why.
    double_click(&mut h, "third.scene.yaml, not a level");
    assert!(last_error(&h).contains("opens only *.scene.yaml files in"), "{}", last_error(&h));
    assert_eq!(h.state().editor.path(), Some(first.clone()));

    // Unsaved edits are asked about, as for File > Open scene.
    assert!(h.state_mut().editor.spawn_entity());
    wait_for(&mut h, "the edit", |h| h.state().editor.rows().len() == 2);
    double_click(&mut h, "둘째 level.scene.yaml");
    h.get_by_label("Cancel").click();
    h.run_steps(4);
    assert_eq!(h.state().editor.path(), Some(first.clone()));
    double_click(&mut h, "둘째 level.scene.yaml");
    h.get_by_label("Save and open").click();
    wait_for(&mut h, "the second level", |h| h.state().editor.path() == Some(second.clone()));
    wait_for(&mut h, "its coins", |h| h.state().editor.rows().len() == 2 && !h.state().editor.is_dirty());
    assert_eq!(std::fs::read_to_string(&first).unwrap().matches("  e_").count(), 2, "saved");
    assert_eq!(std::fs::read_to_string(&second).unwrap(), level(2));

    wait_for(&mut h, "the scan", |h| shows(h, "Other games' scenes (2)"));
    h.get_by_label("Other games' scenes (2)").click();
    h.run_steps(4);
    assert!(shows(&h, "physics.scene.yaml, PhysGame"));
    double_click(&mut h, "bad.scene.yaml, cannot be read");
    assert!(last_error(&h).contains("10 is outside"), "{}", last_error(&h));
    assert_eq!(h.state().editor.path(), Some(second));
}

#[test]
fn a_connected_game_that_keeps_to_one_level_has_no_file_list() {
    let dir = tempfile::tempdir().unwrap();
    let scene = dir.path().join("level.scene.yaml");
    std::fs::write(&scene, level(1)).unwrap();
    let host = serve(scene, false);
    let h = harness(attach(&host), false);
    assert!(h.query_by_label_contains("remote host").is_some());
    assert!(h.query_by_label("Refresh files").is_none());
}
