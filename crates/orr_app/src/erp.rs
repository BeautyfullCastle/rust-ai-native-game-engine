//! `--erp`: the running game served over ERP, so that `orr` can look at it and change it.
//!
//! The level file becomes a document and the game runs as a play session of it, both in a host
//! on a thread of this process (the same host as the editor's). The window is one more client of
//! that host: it draws the frames it is sent and returns the player's input. All edits go through
//! the host, so they have its undo history, proposals and recording.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use orr_bridge::{Bridge, BridgeError, BridgeEvent, PlayerSlot, Snapshot, ViewUpdate};
use orr_ecs::level::{self, Level};
use orr_ecs::{ComponentRegistry, Frame};
use orr_edit::{BakeAdmission, EditError, EditorDoc};
use orr_reflect::{Scene, SceneIndex, TypeRegistry};
use orr_remote::{Auth, Caps, ErpClient, GameHooks, LocalHost, RemoteBridge, RemoteConfig, ServerConfig, TokenEntry, USER_CLIENT};
use orr_session::PlayMode;
use orr_sim::{Game, Simulation};
use serde_json::{json, Value as J};

use crate::app::{read_levels, read_scene, SceneSource};

/// What the host of a run needs.
pub(crate) struct Setup {
    pub(crate) bind: SocketAddr,
    /// `name:token:capabilities` each; empty: no token (loopback only).
    pub(crate) tokens: Vec<String>,
    pub(crate) scene: SceneSource,
    pub(crate) players: u8,
    pub(crate) local_players: u8,
    pub(crate) seed: u64,
    pub(crate) tick_rate: u32,
    pub(crate) player_data: Vec<u8>,
}

/// The window's side of the host: a [`Bridge`] whose simulation the tools can reach.
pub(crate) struct Tools<G: Game> {
    // Declared first: the connection closes before the host stops.
    bridge: RemoteBridge<G>,
    host: LocalHost,
    locals: Vec<PlayerSlot>,
    /// The last refusal printed, so that a repeated one is said once.
    refused: String,
}

fn config(setup: &Setup, game: &str, scene: PathBuf) -> Result<ServerConfig, String> {
    let auth = if setup.tokens.is_empty() {
        Auth::DevNoAuth
    } else {
        Auth::Tokens(setup.tokens.iter().map(|t| TokenEntry::parse(t).map_err(|e| format!("--erp-token: {e}"))).collect::<Result<_, _>>()?)
    };
    let mut cfg = ServerConfig::new(auth);
    cfg.bind = setup.bind;
    cfg.limits.player_count = setup.players;
    cfg.limits.tick_rate = setup.tick_rate;
    // What `orr save --write` writes. Clients on this machine may name another level next to it.
    // Absolute, because such a client may run in another folder.
    cfg.limits.scene_path = Some(std::path::absolute(&scene).unwrap_or(scene));
    cfg.limits.allow_scene_folder = setup.bind.ip().is_loopback();
    cfg.limits.game = GameHooks { user_game: true, ..GameHooks::new(game) };
    Ok(cfg)
}

/// The last part of the game's type name: `Collect` for `my_game::Collect`.
fn game_name<G>() -> &'static str {
    let full = std::any::type_name::<G>();
    full.split('<').next().unwrap_or(full).rsplit("::").next().unwrap_or(full)
}

/// Puts the levels into the frame that the host starts to play from. The first one is the document as it is now.
struct WithLevels {
    types: TypeRegistry,
    registry: Arc<ComponentRegistry>,
    others: Vec<Level>,
}

impl BakeAdmission for WithLevels {
    fn admit(&self, scene: &Scene, frame: &mut Frame, _index: &SceneIndex) -> Result<(), EditError> {
        let mut levels = vec![scene.bake_level(&self.types, &self.registry)?];
        levels.extend(self.others.iter().cloned());
        level::install(frame, &levels).map_err(|e| EditError::Invalid(e.to_string()))
    }
}

impl<G: Game> Tools<G> {
    /// Starts the host, connects the window to it and starts the game.
    pub(crate) fn start(setup: Setup) -> Result<Self, String> {
        let path = setup.scene.path.clone();
        let source = setup.scene.clone();
        let cfg = config(&setup, game_name::<G>(), path.clone())?;
        let (seed, tick_rate, players, local_players) = (setup.seed, setup.tick_rate, setup.players, setup.local_players);
        let data = setup.player_data;
        let host = LocalHost::spawn_with_play_setup::<G>(
            move || {
                let (scene, types) = read_scene::<G>(&source).map_err(|e| e.to_string())?;
                let levels = read_levels::<G>(&source, &scene, &types).map_err(|e| e.to_string())?;
                let registry = Simulation::<G>::build_registry();
                let admission = (!levels.is_empty()).then(|| {
                    Arc::new(WithLevels { types: types.clone(), registry: registry.clone(), others: levels[1..].to_vec() }) as Arc<dyn BakeAdmission>
                });
                let shown = source.path.display();
                let text = std::fs::read_to_string(&source.path).map_err(|e| format!("read {shown}: {e}"))?;
                let doc = EditorDoc::from_yaml_with_admission(&text, types, registry, seed, admission).map_err(|e| format!("{shown}: {e}"))?;
                Ok((doc, cfg))
            },
            // As an offline run does: the players are announced in the first tick.
            move |session| {
                let announced = session.announce_players_with(|slot| if slot.0 < local_players { data.clone() } else { Vec::new() });
                if let Err(e) = announced {
                    eprintln!("tools: the players were not announced: {e}");
                }
            },
        )?;
        let transport = host.connector().connect(USER_CLIENT, Caps::ALL).map_err(|e| e.to_string())?;
        let mut remote = RemoteConfig::new("");
        remote.source = "view".to_string();
        // Above the tick rate, so that a frame that comes a little early is not held back.
        remote.max_fps = tick_rate.saturating_mul(4);
        let bridge = RemoteBridge::<G>::connect_transport(Box::new(transport), remote)?;
        bridge.request("sim.start", json!({"run": true, "player_count": players})).map_err(|e| format!("start the game: {e:?}"))?;
        let locals = (0..local_players).map(PlayerSlot).collect();
        Ok(Self { bridge, host, locals, refused: String::new() })
    }

    /// `ws://address` for `orr --erp`.
    pub(crate) fn url(&self) -> &str {
        self.host.url().unwrap_or_default()
    }

    /// Whether a play session takes input now: not after `orr sim stop`, and not while it replays.
    fn takes_input(&self) -> bool {
        self.bridge.snapshot().is_some_and(|s| s.timeline().is_some_and(|t| t.mode == PlayMode::Record))
    }

    /// Changes when a tool stopped or started the game; see [`RemoteBridge::sessions`].
    pub(crate) fn sessions(&self) -> u64 {
        self.bridge.sessions()
    }

    /// Whether ticks run now.
    pub(crate) fn is_running(&self) -> bool {
        self.bridge.snapshot().is_some_and(|s| s.timeline().is_some_and(|t| t.playing))
    }

    /// `sim.pause` or `sim.play` for [`crate::App::pause_when`]. `false` while there is no session to tell.
    pub(crate) fn set_paused(&self, paused: bool) -> bool {
        self.takes_input() && self.bridge.request(if paused { "sim.pause" } else { "sim.play" }, J::Null).is_ok()
    }

    /// Whether the document differs from the level file.
    pub(crate) fn has_unsaved_edits(&self) -> bool {
        let Ok(transport) = self.host.connector().connect(USER_CLIENT, Caps::ALL) else { return false };
        let state = ErpClient::with_transport(Box::new(transport)).call("sim.state", J::Null);
        state.is_ok_and(|s| s["dirty"] == true)
    }

    /// Prints what the host refused. Fails when the host is gone (a panic in a system, for example).
    pub(crate) fn report(&mut self) -> Result<(), String> {
        for error in self.bridge.take_errors() {
            let text = error.to_string();
            if text != self.refused {
                eprintln!("tools: the game's own request was refused: {text}");
                self.refused = text;
            }
        }
        if self.bridge.is_alive() {
            return Ok(());
        }
        let why = self.host.stopped_reason(Duration::from_secs(1)).unwrap_or_else(|| "the connection closed".to_string());
        Err(format!("the tool host stopped: {why}"))
    }
}

impl<G: Game> Bridge<G> for Tools<G> {
    fn tick_rate(&self) -> u32 {
        self.bridge.tick_rate()
    }
    fn local_slot(&self) -> PlayerSlot {
        self.bridge.local_slot()
    }
    fn player_count(&self) -> u8 {
        self.bridge.player_count()
    }
    fn local_slots(&self) -> Vec<PlayerSlot> {
        self.locals.clone()
    }
    fn set_input(&mut self, player: PlayerSlot, input: G::Input) -> Result<(), BridgeError> {
        if !self.takes_input() {
            return Ok(());
        }
        if player == self.bridge.local_slot() {
            return self.bridge.set_input(player, input);
        }
        // The other players at this keyboard: a remote bridge takes one slot, the host takes all.
        let bytes = orr_remote::codec::hex_encode(bytemuck::bytes_of(&input));
        self.bridge.request("sim.input", json!({"player": player.0, "input": bytes}))
    }
    fn send_command(&mut self, command: G::Command) -> Result<(), BridgeError> {
        if self.takes_input() {
            self.bridge.send_command(command)
        } else {
            Ok(())
        }
    }
    fn update(&mut self, elapsed: Duration) {
        self.bridge.update(elapsed)
    }
    fn snapshot(&self) -> Option<Snapshot> {
        self.bridge.snapshot()
    }
    fn drain_events(&mut self) -> Vec<BridgeEvent<G::Event>> {
        self.bridge.drain_events()
    }
    fn poll_view(&mut self) -> ViewUpdate<G::Event> {
        self.bridge.poll_view()
    }
    fn is_alive(&self) -> bool {
        self.bridge.is_alive()
    }
}
