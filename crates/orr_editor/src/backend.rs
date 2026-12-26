//! The connection between the editor and the simulation host.
//!
//! The editor owns no document and no play session. It talks to a **host**
//! (see `orr_remote::Host`): either a host thread it starts itself
//! ([`HostSpec::Local`]) or a host in another process it attaches to
//! ([`HostSpec::Remote`], `orr_remote_host` or another editor's ERP).
//! Either way it uses the same two channels:
//!
//! - an [`ErpClient`] for everything a person can do (edits, transactions,
//!   undo, history, proposals, sim control, schema, queries, activity);
//! - a [`orr_remote::RemoteBridge`] (`Bridge` + `SimControl` + `Snapshot`) for the
//!   frames the viewport draws.
//!
//! For a local host both channels are in-process links (no sockets, frames
//! as shared copies); for a remote one they are two WebSocket connections.

use std::path::{Path, PathBuf};
use std::time::Duration;

use orr_remote::sample::{spawn_arena_host_with_editor_work_status, spawn_phys_host_with_editor_work_status};
use orr_remote::{Auth, Caps, ErpClient, LocalHost, RemoteConfig, RemoteIdentity, ScreenshotOwner, ScreenshotService, ServerConfig, ViewDeliveryMode, USER_CLIENT};
use crate::game::{EditorGame, EditorStream};
use crate::hosted::Hosted;
use serde_json::{json, Value as J};

/// Where the simulation runs.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // one per editor, never in a collection
pub enum HostSpec {
    /// A host thread of this process on a scene file.
    Local {
        /// The scene file the host loads and saves.
        scene: PathBuf,
        /// Also listen for agents on this address (the `--erp` flag): the same
        /// host serves them, so they share the person's document and undo history.
        listen: Option<ServerConfig>,
        /// Enable the `debug.panic` test hook (tests of crash isolation).
        debug_hooks: bool,
    },
    /// A local host of the selected editor game, preserving `Local`'s legacy
    /// PhysGame behavior and public struct-literal shape.
    LocalGame {
        /// The scene file the host loads and saves.
        scene: PathBuf,
        /// The compiled game hosted on this thread.
        game: EditorGame,
        /// Optional ERP listener configuration.
        listen: Option<ServerConfig>,
        /// Enable the `debug.panic` test hook.
        debug_hooks: bool,
    },
    /// An Arena host admitted from a completely validated saved project.
    /// The first connection consumes the already checked scene bytes, not disk.
    #[cfg(feature = "sprites")]
    PreparedArena {
        scene: crate::project::PreparedArenaScene,
        listen: Option<ServerConfig>,
        debug_hooks: bool,
    },
    /// Initial CollectDodge project bytes already admitted before host startup.
    #[cfg(feature = "collect-dodge")]
    PreparedCollect {
        scene: PathBuf,
        text: String,
        listen: Option<ServerConfig>,
        debug_hooks: bool,
    },
    /// Initial RoomEscape project bytes admitted before host startup.
    #[cfg(feature = "room-project")]
    PreparedRoom { scene: PathBuf, text: String, listen: Option<ServerConfig>, debug_hooks: bool },
    /// A compiled registered project whose first startup consumes admitted bytes.
    #[cfg(feature = "static-gameplay")]
    PreparedRegistered {
        project: crate::registered_project::PreparedRegisteredProject,
        listen: Option<ServerConfig>,
        debug_hooks: bool,
    },
    /// A host in another process.
    Remote {
        /// `ws://host:port` of its ERP server.
        url: String,
        /// Its token (none for a dev-mode host).
        token: Option<String>,
    },
}

impl HostSpec {
    /// A local host on `scene`, no listener.
    pub fn local(scene: impl Into<PathBuf>) -> HostSpec {
        HostSpec::Local { scene: scene.into(), listen: None, debug_hooks: false }
    }

    /// A local host using a particular compiled game and scene.
    pub fn local_game(scene: impl Into<PathBuf>, game: EditorGame) -> HostSpec {
        HostSpec::LocalGame { scene: scene.into(), game, listen: None, debug_hooks: false }
    }

    /// Adds an ERP listener to an editor-owned local host.
    pub fn with_listener(mut self, listen: ServerConfig) -> HostSpec {
        match &mut self {
            #[cfg(feature = "static-gameplay")]
            HostSpec::PreparedRegistered { listen: current, .. } => *current = Some(listen),
            HostSpec::Local { listen: current, .. } | HostSpec::LocalGame { listen: current, .. } => *current = Some(listen),
            #[cfg(feature = "sprites")]
            HostSpec::PreparedArena { listen: current, .. } => *current = Some(listen),
            #[cfg(feature = "collect-dodge")]
            HostSpec::PreparedCollect { listen: current, .. } => *current = Some(listen),
            #[cfg(feature = "room-project")]
            HostSpec::PreparedRoom { listen: current, .. } => *current = Some(listen),
            HostSpec::Remote { .. } => {}
        }
        self
    }

    /// Updates the persisted scene path of a local host spec after open/save.
    pub fn set_local_scene_path(&mut self, path: PathBuf) -> bool {
        match self {
            #[cfg(feature = "static-gameplay")]
            HostSpec::PreparedRegistered { project, listen, debug_hooks } => {
                *self = HostSpec::LocalGame {
                    scene: path, game: EditorGame::Gameplay(project.game()),
                    listen: listen.clone(), debug_hooks: *debug_hooks,
                };
                true
            }
            HostSpec::Local { scene, .. } | HostSpec::LocalGame { scene, .. } => {
                *scene = path;
                true
            }
            #[cfg(feature = "sprites")]
            HostSpec::PreparedArena { listen, debug_hooks, .. } => {
                // A successful explicit scene open/save returns to the ordinary
                // local lifecycle; stale admission bytes must not replace it.
                *self = HostSpec::LocalGame {
                    scene: path,
                    game: EditorGame::Arena,
                    listen: listen.clone(),
                    debug_hooks: *debug_hooks,
                };
                true
            }
            #[cfg(feature = "collect-dodge")]
            HostSpec::PreparedCollect { listen, debug_hooks, .. } => {
                *self = HostSpec::LocalGame { scene:path,game:EditorGame::CollectDodge,listen:listen.clone(),debug_hooks:*debug_hooks }; true
            }
            #[cfg(feature = "room-project")]
            HostSpec::PreparedRoom { listen, debug_hooks, .. } => {
                *self = HostSpec::LocalGame { scene:path,game:EditorGame::RoomEscape,listen:listen.clone(),debug_hooks:*debug_hooks }; true
            }
            HostSpec::Remote { .. } => false,
        }
    }

    /// Attach to `url`.
    pub fn remote(url: &str, token: Option<&str>) -> HostSpec {
        HostSpec::Remote { url: url.to_string(), token: token.map(str::to_string) }
    }

    /// True for a host thread of this process.
    pub fn is_local(&self) -> bool {
        !matches!(self, HostSpec::Remote { .. })
    }
}

/// What to do when nothing answers.
const NOT_RUNNING: &str = "\nIf nothing is running there yet, a game of your own starts a host from its project folder:\n  cargo run --features orr_app/erp -- --erp --erp-dev";

/// How long a blocking call may take before the editor gives up.
const CALL_TIMEOUT: Duration = Duration::from_secs(20);

/// A live connection to a host. See the module docs.
pub struct Backend {
    /// How it was made (to restart or reconnect).
    pub spec: HostSpec,
    /// The ERP channel.
    pub erp: ErpClient,
    /// The frame channel of the scene (play frame, else the scene's preview frame).
    pub bridge: EditorStream,
    /// The host thread, for a local host.
    pub host: Option<LocalHost>,
    /// The name this editor's connections have on the host.
    pub own_client: String,
    /// The ERP address agents (or this editor) can connect to: the listener
    /// of a local host started with `--erp`, or the remote host's address.
    pub url: Option<String>,
    /// The game the host runs (`rpc.discover`).
    pub game: EditorGame,
    /// Checked descriptor identity shared by control and frame connections.
    identity: RemoteIdentity,
    /// The types of a game the editor was not compiled with.
    pub(crate) hosted: Option<Hosted>,
    pub(crate) managed_input: bool,
    /// The app-framebuffer capture endpoint, present only for an editor-owned local host.
    pub(crate) screenshot_owner: Option<ScreenshotOwner>,
    /// Sole publisher of this host-paired main editor observation. Never cloned.
    pub(crate) work_status_owner: Option<orr_remote::work_status::WorkStatusOwner>,
    #[cfg(feature = "static-gameplay")]
    pub(crate) editor_gameplay_owner: Option<orr_remote::editor_gameplay::EditorGameplayOwner>,
}

/// `ws://host:port` plus the path and query a dev-mode host needs to know
/// this is a person's view.
fn ws_url(url: &str, token: Option<&str>) -> String {
    if token.is_some() {
        return url.to_string();
    }
    let authority_end = url.find("://").map_or(0, |i| i + 3);
    let url = if url[authority_end..].contains('/') { url.to_string() } else { format!("{url}/") };
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}client={USER_CLIENT}")
}

impl Backend {
    /// Starts the host thread or attaches to the host, and opens both channels.
    pub fn connect(spec: &HostSpec) -> Result<Backend, String> {
        match spec {
            #[cfg(feature = "static-gameplay")]
            HostSpec::PreparedRegistered { project, listen, debug_hooks } => {
                let game = EditorGame::Gameplay(project.game());
                // Capture is used once. Restart follows the current saved file,
                // including a later Save made through the shared ERP document.
                let restart = HostSpec::LocalGame {
                    scene: project.scene_path().to_path_buf(), game,
                    listen: listen.clone(), debug_hooks: *debug_hooks,
                };
                Self::connect_local(&restart, project.scene_path(), project.scene_text().to_string(), game, listen, *debug_hooks)
            }
            HostSpec::Local { scene, listen, debug_hooks } => {
                let text = std::fs::read_to_string(scene).map_err(|e| format!("cannot read {}: {e}", scene.display()))?;
                Self::connect_local(spec, scene, text, EditorGame::PhysGame, listen, *debug_hooks)
            }
            HostSpec::LocalGame { scene, game, listen, debug_hooks } => {
                let text = std::fs::read_to_string(scene).map_err(|e| format!("cannot read {}: {e}", scene.display()))?;
                Self::connect_local(spec, scene, text, *game, listen, *debug_hooks)
            }
            #[cfg(feature = "sprites")]
            HostSpec::PreparedArena { scene, listen, debug_hooks } => {
                // Admission uses the captured bytes once. After successful startup,
                // restart keeps the established saved-on-disk local-host semantics
                // (including saves made by agents through ERP).
                let restart = HostSpec::LocalGame {
                    scene: scene.path().to_path_buf(), game: EditorGame::Arena,
                    listen: listen.clone(), debug_hooks: *debug_hooks,
                };
                Self::connect_local(&restart, scene.path(), scene.text().to_string(), EditorGame::Arena, listen, *debug_hooks)
            }
            #[cfg(feature = "collect-dodge")]
            HostSpec::PreparedCollect { scene, text, listen, debug_hooks } => {
                let restart = HostSpec::LocalGame { scene:scene.clone(),game:EditorGame::CollectDodge,listen:listen.clone(),debug_hooks:*debug_hooks };
                Self::connect_local(&restart,scene,text.clone(),EditorGame::CollectDodge,listen,*debug_hooks)
            }
            #[cfg(feature = "room-project")]
            HostSpec::PreparedRoom { scene, text, listen, debug_hooks } => {
                Self::connect_local(spec,scene,text.clone(),EditorGame::RoomEscape,listen,*debug_hooks)
            }
            HostSpec::Remote { url, token } => {
                let full = ws_url(url, token.as_deref());
                let mut erp = match token {
                    Some(t) => ErpClient::connect_pumped(url, Some(t)),
                    None => ErpClient::connect_pumped(&full, None),
                }
                .map_err(|e| format!("cannot connect to {url}: {e}{NOT_RUNNING}"))?;
                erp.call_timeout = CALL_TIMEOUT;
                let ((game, identity, own_client, managed_input), hosted) = match discover_hosted(&mut erp)? {
                    Some((found, hosted)) => (found, Some(hosted)),
                    None => (discover(&mut erp)?, None),
                };
                let mut rc = RemoteConfig::new(if token.is_some() { url } else { &full });
                rc.token.clone_from(token);
                rc.source = "view".to_string();
                rc.view_delivery = delivery(game, false);
                rc.expected_identity = Some(identity.clone());
                let bridge = EditorStream::connect(game, rc).map_err(|e| format!("frame stream of {url}: {e}"))?;
                Ok(Backend { spec: spec.clone(), erp, bridge, host: None, own_client, url: Some(url.clone()), game, identity, hosted, managed_input, screenshot_owner: None, work_status_owner: None,
                    #[cfg(feature = "static-gameplay")] editor_gameplay_owner: None })
            }
        }
    }

    fn connect_local(
        spec: &HostSpec,
        scene: &Path,
        text: String,
        selected_game: EditorGame,
        listen: &Option<ServerConfig>,
        debug_hooks: bool,
    ) -> Result<Backend, String> {
        #[cfg(feature = "static-gameplay")]
        if selected_game.gameplay().is_some_and(|game| !game.has_commands()) {
            return Err("unsupported gameplay capability: this startup requires commands; use the legacy registered path for held input".into());
        }
        let mut cfg = match listen {
            Some(c) => c.clone(),
            None => {
                let mut c = ServerConfig::new(Auth::DevNoAuth);
                c.listen = false;
                c
            }
        };
        cfg.listen = listen.is_some();
        cfg.limits.allow_scene_paths = true;
        cfg.limits.debug_hooks = debug_hooks;
        cfg.limits.max_step_per_call = 20_000;
        let (screenshot_service, screenshot_owner) = ScreenshotService::pair();
        cfg.screenshot = Some(screenshot_service);
        #[cfg(feature = "static-gameplay")]
        let (editor_gameplay_service, editor_gameplay_owner) = if selected_game.is_gameplay() {
            let (service, owner) = orr_remote::editor_gameplay::EditorGameplayService::pair();
            (Some(service), Some(owner))
        } else { (None, None) };
        let mut work_status_owner = None;
        let mut status_service = || {
            let (service, owner) = orr_remote::work_status::WorkStatusService::pair();
            work_status_owner = Some(owner);
            service
        };
        let host = match selected_game {
            #[cfg(feature = "static-gameplay")]
            EditorGame::Gameplay(game) => {
                cfg.limits.player_count = game.expected_input().max_players();
                let host = game.spawn(crate::static_adapter::StaticHostRequest {
                    scene_text: text, scene_path: scene.to_path_buf(), config: cfg,
                    work_status: status_service(), neutral_value: game.neutral_value(),
                    expected_input: game.expected_input(),
                })?;
                if listen.is_none() && host.url().is_some() {
                    return Err("gameplay factory unexpectedly enabled a listener".into());
                }
                host
            },
            #[cfg(feature = "static-games")]
            EditorGame::Registered(game) => {
                if listen.is_some() { return Err("registered startup does not support a listener".into()); }
                cfg.limits.player_count = game.expected_input().max_players();
                let host = game.spawn(crate::static_adapter::StaticHostRequest {
                    scene_text: text, scene_path: scene.to_path_buf(), config: cfg,
                    work_status: status_service(), neutral_value: game.neutral_value(),
                    expected_input: game.expected_input(),
                })?;
                if host.url().is_some() { return Err("registered factory unexpectedly enabled a listener".into()); }
                host
            },
            EditorGame::PhysGame => spawn_phys_host_with_editor_work_status(text, Some(scene.to_path_buf()), cfg, status_service())?,
            EditorGame::Arena => spawn_arena_host_with_editor_work_status(text, Some(scene.to_path_buf()), cfg, status_service())?,
            #[cfg(feature = "collect-dodge")]
            EditorGame::CollectDodge => orr_remote::collect_dodge::spawn_host_with_editor_work_status(text, Some(scene.to_path_buf()), cfg, status_service())?,
            #[cfg(feature = "room-project")]
            EditorGame::RoomEscape => orr_remote::room_escape::spawn_host(text,Some(scene.to_path_buf()),cfg)?,
            EditorGame::Yard3D => orr_remote::yard3d::spawn_yard3d_scene_host(scene.to_path_buf(), cfg)?,
            EditorGame::ViewYard3D => orr_remote::view_yard3d::spawn_view_yard3d_scene_host(scene.to_path_buf(), cfg)?,
            EditorGame::HullYard => orr_remote::hull_yard::spawn_hull_yard_scene_host(scene.to_path_buf(), cfg)?,
            #[cfg(feature = "terrain-physics")]
            EditorGame::TerrainYard3D => orr_remote::terrain_yard3d::spawn_terrain_yard3d_scene_host(scene.to_path_buf(), cfg)?,
            #[cfg(feature = "navigation")]
            EditorGame::NavigationYard3D => orr_remote::navigation_yard3d::spawn_navigation_yard3d_scene_host(scene.to_path_buf(), cfg)?,
            #[cfg(feature = "mesh-navigation")]
            EditorGame::MeshNavigation => orr_remote::mesh_navigation::spawn_mesh_navigation_scene_host(scene.to_path_buf(), cfg)?,
            #[cfg(feature = "mesh-hazards")]
            EditorGame::MeshHazardsV1 => orr_remote::mesh_navigation::hazards::spawn_mesh_hazards_scene_host(scene.to_path_buf(), cfg)?,
            EditorGame::Hosted { .. } => return Err("a game of your own runs its host itself; attach with --connect".into()),
        };
        #[cfg(feature = "static-gameplay")]
        if let Some(service) = editor_gameplay_service { host.install_editor_gameplay(service)?; }
        let connector = host.connector();
        let link = |what: &str| connector.connect(USER_CLIENT, Caps::ALL).map_err(|e| format!("{what}: {e}"));
        let mut erp = ErpClient::with_transport(Box::new(link("ERP")?));
        erp.call_timeout = CALL_TIMEOUT;
        let mut rc = RemoteConfig::new("");
        rc.source = "view".to_string();
        rc.view_delivery = ViewDeliveryMode::RequireFenced;
        // In process a frame is a copy, not a message: let an edit show at once instead of
        // waiting out a 60 Hz cap (the window draws at most as often as it likes anyway).
        rc.max_fps = 240;
        let (game, identity, own_client, managed_input) = discover_selected(&mut erp, selected_game)?;
        rc.expected_identity = Some(identity.clone());
        let bridge = EditorStream::connect_transport(game, Box::new(link("frames")?), rc)?;
        let url = host.url().map(str::to_string);
        Ok(Backend { spec: spec.clone(), erp, bridge, host: Some(host), own_client, url, game, identity, hosted: None, managed_input, screenshot_owner: Some(screenshot_owner), work_status_owner,
            #[cfg(feature = "static-gameplay")] editor_gameplay_owner })
    }

    /// Another frame stream, for what the viewport previews (`proposal:p3`).
    pub fn frame_stream(&self, source: &str) -> Result<EditorStream, String> {
        let mut rc = match &self.spec {
            #[cfg(feature = "static-gameplay")]
            HostSpec::PreparedRegistered { .. } => RemoteConfig::new(""),
            HostSpec::Local { .. } | HostSpec::LocalGame { .. } => RemoteConfig::new(""),
            #[cfg(feature = "room-project")]
            HostSpec::PreparedRoom { .. } => RemoteConfig::new(""),
            #[cfg(feature = "collect-dodge")]
            HostSpec::PreparedCollect { .. } => RemoteConfig::new(""),
            #[cfg(feature = "sprites")]
            HostSpec::PreparedArena { .. } => RemoteConfig::new(""),
            HostSpec::Remote { url, token } => {
                let mut c = RemoteConfig::new(&if token.is_some() { url.clone() } else { ws_url(url, None) });
                c.token.clone_from(token);
                c
            }
        };
        rc.source = source.to_string();
        rc.view_delivery = delivery(self.game, self.spec.is_local());
        rc.expected_identity = Some(self.identity.clone());
        match &self.host {
            Some(h) => {
                let t = h.connector().connect(USER_CLIENT, Caps::ALL).map_err(|e| e.to_string())?;
                EditorStream::connect_transport(self.game, Box::new(t), rc)
            }
            None => EditorStream::connect(self.game, rc),
        }
    }

    /// A second ERP client with its own name, like an agent's. Local hosts
    /// only (scripts use it to stage proposals the way an agent would).
    pub fn agent_client(&self, name: &str) -> Result<ErpClient, String> {
        let host = self.host.as_ref().ok_or("staging proposals as an agent needs the editor's own host")?;
        let caps = Caps::parse("read,scene_edit,sim_control").map_err(|e| e.to_string())?;
        let t = host.connector().connect(name, caps).map_err(|e| e.to_string())?;
        let mut c = ErpClient::with_transport(Box::new(t));
        c.call_timeout = CALL_TIMEOUT;
        Ok(c)
    }

    /// Explicit opt-in local SDK connection. This never upgrades an existing
    /// client, grants proposal approval, impersonates the human, or opens a socket.
    #[cfg(feature = "static-gameplay")]
    pub fn gameplay_api_client(&self, name: &str, caps: Caps) -> Result<ErpClient, String> {
        if self.editor_gameplay_owner.is_none() { return Err("gameplay_api_unavailable".into()); }
        if !sdk_client_allowed(name, caps) { return Err("gameplay_api_client_denied".into()); }
        let host = self.host.as_ref().ok_or("gameplay_api_requires_local_owner")?;
        let transport = host.connector().connect(name, caps).map_err(|_| "gameplay_api_connect_failed")?;
        let mut client = ErpClient::with_transport(Box::new(transport));
        client.call_timeout = CALL_TIMEOUT;
        Ok(client)
    }

    /// Subscribes to the notifications the editor shows.
    pub fn subscribe(&mut self) -> Result<(), String> {
        self.erp
            .call("watch.subscribe", json!({"topics": ["tick", "history", "proposals", "activity"], "include_reads": true}))
            .map(|_| ())
            .map_err(|e| format!("watch.subscribe: {e}"))
    }
}

#[cfg(feature = "static-gameplay")]
fn sdk_client_allowed(name: &str, caps: Caps) -> bool {
    !name.is_empty() && name.len() <= 64 && name != USER_CLIENT
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        && caps.has(orr_remote::Cap::Read) && !caps.has(orr_remote::Cap::Approve)
}

/// Tests: waits until the host has published the history it has now. A real publication, not a
/// delay: the host looks at its history only every 25 ms, so the notice can come after the answer
/// to the edit or save that caused it. `agent` must have subscribed to `history` before that
/// change. It gets the same broadcast as the editor, and the read after it makes sure that the
/// whole broadcast was sent, so the editor's next `sync` takes the notice in.
#[cfg(all(test, any(feature = "sprites", all(target_os = "linux", target_arch = "x86_64", feature = "navigation-export"))))]
pub(crate) fn wait_for_published_history(agent: &mut ErpClient) {
    let history = agent.call("history.list", serde_json::Value::Null).unwrap();
    let entries = history["entries"].as_array().unwrap();
    let last_id = entries.last().map(|entry| entry["id"].clone());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        agent.poll().unwrap();
        if agent.notifications.iter().any(|note| {
            note["method"] == "watch.history"
                && note["params"]["len"].as_u64() == Some(entries.len() as u64)
                && note["params"]["dirty"] == history["dirty"]
                && note["params"]["last"].get("id").cloned() == last_id
        }) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "host did not publish the committed history");
        std::thread::yield_now();
    }
    agent.call("sim.state", serde_json::Value::Null).unwrap();
}

#[cfg(all(test, feature = "static-gameplay"))]
mod gameplay_sdk_caps_tests {
    use super::*;
    #[test]
    fn explicit_sdk_caps_allow_readonly_and_refuse_human_impersonation_or_approval() {
        assert!(sdk_client_allowed("qa-reader", Caps::of(&[orr_remote::Cap::Read])));
        assert!(sdk_client_allowed("qa-driver", Caps::parse("read,scene_edit,sim_control").unwrap()));
        assert!(!sdk_client_allowed(USER_CLIENT, Caps::of(&[orr_remote::Cap::Read])));
        assert!(!sdk_client_allowed("qa-driver", Caps::ALL));
        assert!(!sdk_client_allowed("qa-driver", Caps::of(&[orr_remote::Cap::SimControl])));
        assert!(!sdk_client_allowed("", Caps::of(&[orr_remote::Cap::Read])));
    }
}

// Local selection is an explicit validated handle, never a name-based fallback.
fn discover_selected(erp: &mut ErpClient, selected: EditorGame) -> Result<(EditorGame, RemoteIdentity, String, bool), String> {
    #[cfg(feature = "static-gameplay")]
    if let EditorGame::Gameplay(game) = selected {
        let d = erp.call("rpc.discover", J::Null).map_err(|e| format!("rpc.discover: {e}"))?;
        let expected = game.expected_identity();
        if d["erp_version"].as_u64() != Some(1)
            || d.pointer("/engine/game").and_then(J::as_str) != Some(expected.game.as_str())
            || d.pointer("/engine/build_id").and_then(J::as_str) != Some(expected.build_id.as_str()) {
            return Err("gameplay game/build identity mismatch".into());
        }
        let schema = erp.call("registry.schema", J::Null).map_err(|e| format!("registry.schema: {e}"))?;
        if schema.get("schema") != Some(&expected.schema) { return Err("gameplay full reflection schema mismatch".into()); }
        let input = erp.call("registry.input", J::Null).map_err(|e| format!("registry.input: {e}"))?;
        game.expected_input().validate(&input)?;
        let own = d.pointer("/you/client").and_then(J::as_str).unwrap_or(USER_CLIENT).to_string();
        return Ok((selected, expected, own, true));
    }
    #[cfg(feature = "static-games")]
    if let EditorGame::Registered(game) = selected {
        let d = erp.call("rpc.discover", J::Null).map_err(|e| format!("rpc.discover: {e}"))?;
        let expected = game.expected_identity();
        if d["erp_version"].as_u64() != Some(1)
            || d.pointer("/engine/game").and_then(J::as_str) != Some(expected.game.as_str())
            || d.pointer("/engine/build_id").and_then(J::as_str) != Some(expected.build_id.as_str()) {
            return Err("registered game/build identity mismatch".into());
        }
        let schema = erp.call("registry.schema", J::Null).map_err(|e| format!("registry.schema: {e}"))?;
        if schema.get("schema") != Some(&expected.schema) { return Err("registered full reflection schema mismatch".into()); }
        let input = erp.call("registry.input", J::Null).map_err(|e| format!("registry.input: {e}"))?;
        game.expected_input().validate(&input)?;
        let own = d.pointer("/you/client").and_then(J::as_str).unwrap_or(USER_CLIENT).to_string();
        return Ok((selected, expected, own, true));
    }
    let result = discover(erp)?;
    if result.0 != selected { return Err("selected local game does not match the host".into()); }
    Ok(result)
}

type Discovered = (EditorGame, RemoteIdentity, String, bool);

/// A host that says it runs a game of its user's own: there is no decoder to choose and no
/// compiled schema to compare with, so the types are built from what the host says.
fn discover_hosted(erp: &mut ErpClient) -> Result<Option<(Discovered, Hosted)>, String> {
    let d = erp.call("rpc.discover", J::Null).map_err(|e| format!("rpc.discover: {e}"))?;
    if d.pointer("/engine/user_game") != Some(&J::Bool(true)) {
        return Ok(None);
    }
    if d["erp_version"].as_u64() != Some(1) {
        return Err("editor requires ERP version 1".into());
    }
    let name = d.pointer("/engine/game").and_then(J::as_str).ok_or("host discovery is missing explicit engine.game")?;
    let build_id = d.pointer("/engine/build_id").and_then(J::as_str).unwrap_or_default().to_string();
    let listed = erp.call("registry.types", J::Null).map_err(|e| format!("registry.types: {e}"))?;
    let schema = erp.call("registry.schema", J::Null).map_err(|e| format!("registry.schema: {e}"))?;
    let hosted = crate::hosted::types(&listed, &schema)?;
    let own_client = d.pointer("/you/client").and_then(J::as_str).unwrap_or(USER_CLIENT).to_string();
    let identity = RemoteIdentity { game: name.to_string(), build_id, schema: schema["schema"].clone() };
    Ok(Some(((EditorGame::Hosted { bodies: hosted.bodies }, identity, own_client, false), hosted)))
}

// Discover before choosing a native frame decoder. Schema comparison includes
// fields, ranges and descriptors, not just type names. The stream repeats the
// identity check on its own connection before subscribing. This checks game and
// build/schema compatibility, not a unique host instance or source-content hash.
fn discover(erp: &mut ErpClient) -> Result<(EditorGame, RemoteIdentity, String, bool), String> {
    let d = erp.call("rpc.discover", J::Null).map_err(|e| format!("rpc.discover: {e}"))?;
    if d["erp_version"].as_u64() != Some(1) {
        return Err("editor requires ERP version 1".into());
    }
    let name = d.pointer("/engine/game").and_then(J::as_str).ok_or("host discovery is missing explicit engine.game")?;
    let game = EditorGame::from_name(name)?;
    let build_id = d.pointer("/engine/build_id").and_then(J::as_str).filter(|s| !s.is_empty()).ok_or("host discovery is missing engine.build_id")?.to_string();
    let types = game.types();
    let schema_text = crate::advertised_scene_schema(&types);
    let schema: J = serde_json::from_str(&schema_text).map_err(|e| format!("compiled schema: {e}"))?;
    let actual = erp.call("registry.schema", J::Null).map_err(|e| format!("registry.schema: {e}"))?;
    if actual.get("schema") != Some(&schema) {
        return Err(format!("{name} reflected schema mismatch: host descriptors differ from this editor"));
    }
    let own_client = d.pointer("/you/client").and_then(J::as_str).unwrap_or(USER_CLIENT).to_string();
    let supports_input = game.has_keyboard() || game.has_mesh_view();
    let input = if supports_input { erp.call("registry.input", J::Null).ok() } else { None };
    let mut input_types = orr_reflect::TypeRegistry::new();
    input_types.register_component::<orr_sample::arena_game::ArenaInput>("ArenaInput");
    let expected_input: J = serde_json::from_str(&input_types.type_json_schema("ArenaInput").expect("registered input")).expect("valid reflected schema");
    #[cfg(feature = "collect-dodge")]
    let expected_input = if game.is_collect() {
        let mut types = orr_reflect::TypeRegistry::new();
        types.register_component::<orr_sample::collect_game::CollectInput>("CollectInput");
        serde_json::from_str(&types.type_json_schema("CollectInput").expect("registered input")).expect("reflected JSON schema")
    } else { expected_input };
    #[cfg(feature = "room-project")]
    let expected_input = if game.is_room() {
        let mut types = orr_reflect::TypeRegistry::new();
        types.register_component::<orr_sample::room_game::RoomInput>("RoomInput");
        serde_json::from_str(&types.type_json_schema("RoomInput").expect("registered room input")).expect("reflected room JSON schema")
    } else { expected_input };
    let expected_input = if game == EditorGame::Yard3D || game == EditorGame::ViewYard3D {
        let mut types = orr_reflect::TypeRegistry::new();
        types.register_component::<orr_sample::yard3d_game::YardInput>("YardInput");
        serde_json::from_str(&types.type_json_schema("YardInput").expect("registered Yard3D input")).expect("reflected Yard3D JSON schema")
    } else { expected_input };
    #[cfg(feature = "mesh-navigation")]
    let expected_input = if game.has_mesh_view() {
        let mut types = orr_reflect::TypeRegistry::new();
        types.register_component::<orr_sample::yard3d_game::YardInput>("MeshGoalInput");
        serde_json::from_str(&types.type_json_schema("MeshGoalInput").expect("registered mesh input")).expect("reflected mesh JSON schema")
    } else { expected_input };
    let managed_input = supports_input && input.as_ref().is_some_and(|v| v["schema"] == expected_input) && input.as_ref().and_then(|v| v.get("managed_held")).is_some_and(|v| v["version"] == 1 && v["lease_ms"] == 2000 && v["heartbeat_ms"] == 500);
    Ok((game, RemoteIdentity { game: name.to_string(), build_id, schema }, own_client, managed_input))
}

fn delivery(game: EditorGame, local: bool) -> ViewDeliveryMode {
    if local || (game.has_keyboard() || game.is_3d()) { ViewDeliveryMode::RequireFenced } else { ViewDeliveryMode::PreferFenced }
}

#[cfg(all(test, feature = "collect-dodge", not(feature = "linked-prefabs")))]
mod linked_unified_tests {
    use super::*;

    #[test]
    fn legacy_consumer_discovery_stays_legacy() {
        if std::env::var_os("ORR_REQUIRE_LINKED_PARSER").is_some() {
            let linked = include_str!("../../orr_remote/tests/linked_prefab_boundary.scene.yaml");
            assert!(orr_reflect::Scene::parse(linked, &orr_sample::collect_project::types()).is_ok());
        }
        let spec = HostSpec::PreparedCollect {
            scene: PathBuf::from("inert-discovery-fixture.scene.yaml"),
            text: include_str!("../../../scenes/collect_dodge_v1.scene.yaml").into(),
            listen: None,
            debug_hooks: false,
        };
        // This invokes actual local host discovery and exact schema comparison.
        let mut backend = Backend::connect(&spec).unwrap();
        let result = backend.erp.call("registry.schema", J::Null).unwrap();
        assert_eq!(result["schema"]["properties"]["schema"]["const"], "orr.scene/1");
        assert!(result["schema"]["properties"].get("prefabs").is_none());
    }
}

#[cfg(all(test, feature = "mesh-hazards"))]
mod mesh_hazards_profile_tests {
    use super::*;
    use orr_remote::mesh_navigation::hazards::{MeshHazardRun, MeshHazards, HAZARDS_NAME};

    #[test]
    fn explicit_hazards_profile_uses_distinct_schema_and_typed_stream() {
        let directory = tempfile::tempdir().unwrap();
        let scene = directory.path().join("blank.scene.yaml");
        std::fs::write(&scene, "schema: orr.scene/1\nsingletons: {}\nentities: {}\n").unwrap();
        let mut backend = Backend::connect(&HostSpec::local_game(&scene, EditorGame::MeshHazardsV1)).unwrap();
        assert_eq!(backend.game, EditorGame::MeshHazardsV1);
        assert_eq!(backend.identity.game, "MeshHazardsV1");
        assert!(backend.managed_input);
        assert!(matches!(backend.bridge, EditorStream::MeshHazards(_)));
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let snapshot = loop {
            backend.bridge.poll_view();
            if let Some(snapshot) = backend.bridge.snapshot() { break snapshot; }
            assert!(std::time::Instant::now() < deadline, "hazard typed snapshot missing");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(*snapshot.predicted().singleton::<MeshHazards>(), MeshHazards::default());
        assert_eq!(*snapshot.predicted().singleton::<MeshHazardRun>(), MeshHazardRun::default());
        assert!(backend.game.types().get(HAZARDS_NAME).is_some());
        drop(backend);
        let legacy = Backend::connect(&HostSpec::local_game(&scene, EditorGame::MeshNavigation)).unwrap();
        assert_eq!(legacy.identity.game, "MeshNavigation");
        assert!(matches!(legacy.bridge, EditorStream::MeshNavigation(_)));
        assert!(legacy.game.types().get(HAZARDS_NAME).is_none());
    }
}
