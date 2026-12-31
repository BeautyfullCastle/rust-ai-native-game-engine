//! What a networked window shows before its game starts: the join runs on another thread, and the window says how
//! far it is, where the others connect to, and why it failed. The views of the game need a first frame and a seat,
//! so this screen is drawn without them.

use std::marker::PhantomData;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use orr_bridge::{Bridge, BridgeError, BridgeEvent, PlayerSlot, Snapshot};
use orr_session::Tape;
use orr_sim::Game;

use crate::net::{join, Join, Joined, NetScene, Stage, Watch};
use crate::overlay::Overlay;
use crate::times::StepTimes;
use crate::typeset::{Align, ScreenRect};

/// How long a window that closes waits for its unfinished join, so that the server hears that it left.
const LEAVE_TIME: Duration = Duration::from_millis(500);

/// The words of the screen that a `--host` or `--connect` window shows until its game starts (see
/// [`crate::App::join_words`]). The reason under `failed` is in English.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinWords {
    /// The window does not have a seat yet.
    pub connecting: String,
    /// The window has its seat, and other seats are free.
    pub waiting: String,
    /// The game runs already, and this window loads it.
    pub loading: String,
    pub failed: String,
    /// In the `--host` window; `{address}` is what the other players write after `--connect`.
    pub host: String,
    /// The same when only this computer can reach the address.
    pub host_here: String,
    /// In a `--connect` window; `{address}` is the server.
    pub server: String,
    /// Below the address of a `--host` window; Ctrl+C (or Command+C) copies the address.
    pub copy: String,
    /// Replaces `copy` when the address is in the clipboard.
    pub copied: String,
    pub hint: String,
}

impl Default for JoinWords {
    fn default() -> Self {
        Self {
            connecting: "CONNECTING".to_string(),
            waiting: "WAITING FOR THE OTHER PLAYERS".to_string(),
            loading: "JOINING THE GAME".to_string(),
            failed: "COULD NOT JOIN".to_string(),
            host: "OTHER PLAYERS CONNECT TO {address}".to_string(),
            host_here: "OTHER WINDOWS ON THIS COMPUTER CONNECT TO {address}".to_string(),
            server: "HOST: {address}".to_string(),
            copy: "CTRL C: COPY THE ADDRESS".to_string(),
            copied: "THE ADDRESS IS COPIED".to_string(),
            hint: "ESC: QUIT".to_string(),
        }
    }
}

/// What [`Lobby::poll`] found.
pub(crate) enum Progress<G: Game> {
    Waiting,
    Joined(Box<Joined<G>>),
    /// Said once; the screen goes on showing it.
    Failed(String),
}

/// A join that is under way, or one that failed.
pub(crate) struct Lobby<G: Game> {
    result: Receiver<Result<Joined<G>, String>>,
    watch: Watch,
    failure: Option<String>,
    words: JoinWords,
    /// The line with the address.
    address: String,
    /// What the other players need, in a `--host` window; `true` when it was copied.
    invite: Option<(String, bool)>,
}

impl<G: Game> Lobby<G> {
    /// `hosted`: where the server of this process listens; `None` for `--connect`.
    pub(crate) fn start(to: Join, hosted: Option<SocketAddr>, config: G::Config, scene: Option<NetScene>, tape: Option<Tape<G>>, steps: Option<Arc<StepTimes>>, words: JoinWords) -> Result<Self, String> {
        let invite = hosted.map(|addr| reachable(addr).to_string());
        let address = match (&invite, hosted) {
            (Some(invite), Some(addr)) if addr.ip().is_loopback() => words.host_here.replace("{address}", invite),
            (Some(invite), _) => words.host.replace("{address}", invite),
            (None, _) => words.server.replace("{address}", &to.addr),
        };
        let watch = Watch::default();
        let (tell, result) = channel();
        let watched = watch.clone();
        std::thread::Builder::new()
            .name("orr-join".to_string())
            .spawn(move || {
                // Nobody listens any more when the window closed: the bridge is dropped and leaves the room.
                let _ = tell.send(join::<G>(to, config, scene, tape, steps, &watched));
            })
            .map_err(|e| format!("start the join thread: {e}"))?;
        Ok(Self { result, watch, failure: None, words, address, invite: invite.map(|invite| (invite, false)) })
    }

    pub(crate) fn poll(&mut self) -> Progress<G> {
        if self.failure.is_some() {
            return Progress::Waiting;
        }
        let failure = match self.result.try_recv() {
            Ok(Ok(joined)) => return Progress::Joined(Box::new(joined)),
            Err(TryRecvError::Empty) => return Progress::Waiting,
            Ok(Err(reason)) => reason,
            Err(TryRecvError::Disconnected) => "the join ended without a result".to_string(),
        };
        self.failure = Some(failure.clone());
        Progress::Failed(failure)
    }

    /// The address for the other players, while they can still join.
    pub(crate) fn invite(&self) -> Option<&str> {
        self.invite.as_ref().filter(|_| self.failure.is_none()).map(|(address, _)| address.as_str())
    }

    /// The address is in the clipboard.
    pub(crate) fn copied(&mut self) {
        if let Some((_, copied)) = &mut self.invite {
            *copied = true;
        }
    }

    /// Fills `overlay` with the whole screen.
    pub(crate) fn draw(&self, overlay: &mut Overlay) {
        overlay.clear();
        let (scale, screen) = (overlay.ui_scale(), overlay.screen_rect());
        overlay.panel(screen, [0.05, 0.06, 0.09, 1.0]);
        let (white, soft, red) = ([1.0; 4], [0.75, 0.78, 0.85, 1.0], [0.95, 0.4, 0.35, 1.0]);
        let (head, color) = match (&self.failure, self.watch.stage()) {
            (Some(_), _) => (&self.words.failed, red),
            (None, Stage::Connecting) => (&self.words.connecting, white),
            (None, Stage::Waiting) => (&self.words.waiting, white),
            (None, Stage::Loading) => (&self.words.loading, white),
        };
        let mut area = screen.inset(24.0 * scale);
        area.y = screen.h * 0.3;
        let copy = match &self.invite {
            Some((_, copied)) if self.failure.is_none() => if *copied { &self.words.copied } else { &self.words.copy },
            _ => "",
        };
        let lines = [
            (head.as_str(), 24.0, color),
            (self.failure.as_deref().unwrap_or_default(), 14.0, white),
            (&self.address, 14.0, soft),
            (copy, 12.0, soft),
            (&self.words.hint, 12.0, soft),
        ];
        for (text, size, color) in lines {
            let [_, used] = overlay.text_box(ScreenRect { ..area }, size * scale, color, text, Align::Center);
            if used > 0.0 {
                area.y += used + 22.0 * scale;
            }
        }
    }
}

impl<G: Game> Drop for Lobby<G> {
    fn drop(&mut self) {
        self.watch.cancel();
        // A name that is still being looked up cannot be interrupted, so this does not wait for the thread itself.
        if let Err(RecvTimeoutError::Timeout) = self.result.recv_timeout(LEAVE_TIME) {
            eprintln!("[net] left before the join ended");
        }
    }
}

/// `addr` as another computer reaches it: for `0.0.0.0` the address of the network that this computer uses to get
/// out. With several networks (a VPN) it can be the wrong one.
fn reachable(addr: SocketAddr) -> SocketAddr {
    if !addr.ip().is_unspecified() {
        return addr;
    }
    // Addresses for documentation. Connecting a UDP socket sends nothing: the system only picks the way out.
    let (any, far) = if addr.is_ipv4() { ("0.0.0.0:0", "192.0.2.1:9") } else { ("[::]:0", "[2001:db8::1]:9") };
    let out = UdpSocket::bind(any).and_then(|socket| socket.connect(far).and_then(|()| socket.local_addr()));
    let ip = out.map(|own| own.ip()).ok().filter(|ip: &IpAddr| !ip.is_unspecified());
    SocketAddr::new(ip.unwrap_or(addr.ip()), addr.port())
}

/// A bridge without a game: no snapshot, no events, and nothing takes input.
pub(crate) struct NoGame<G>(pub(crate) PhantomData<G>);

impl<G: Game> Bridge<G> for NoGame<G> {
    fn tick_rate(&self) -> u32 {
        60
    }
    fn local_slot(&self) -> PlayerSlot {
        PlayerSlot(0)
    }
    fn player_count(&self) -> u8 {
        0
    }
    fn local_slots(&self) -> Vec<PlayerSlot> {
        Vec::new()
    }
    fn set_input(&mut self, _player: PlayerSlot, _input: G::Input) -> Result<(), BridgeError> {
        Err(BridgeError::Disconnected)
    }
    fn send_command(&mut self, _command: G::Command) -> Result<(), BridgeError> {
        Err(BridgeError::Disconnected)
    }
    fn update(&mut self, _elapsed: Duration) {}
    fn snapshot(&self) -> Option<Snapshot> {
        None
    }
    fn drain_events(&mut self) -> Vec<BridgeEvent<G::Event>> {
        Vec::new()
    }
    fn is_alive(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use orr_testgame::roster::Roster;

    use super::*;
    use crate::net::{room_config, Hosted};

    fn server(players: u8) -> Hosted {
        Hosted::start("127.0.0.1:0".parse().unwrap(), room_config::<Roster>(players, 60, 7, None), 7).unwrap()
    }

    fn enter(addr: String, slot: Option<u8>, hosted: Option<SocketAddr>) -> Lobby<Roster> {
        Lobby::start(Join { addr, slot, token: 0, player_data: Vec::new() }, hosted, (), None, None, None, JoinWords::default()).unwrap()
    }

    fn shown(lobby: &Lobby<Roster>) -> String {
        let mut overlay = Overlay::default();
        overlay.set_screen_size([900.0, 900.0]);
        lobby.draw(&mut overlay);
        overlay.texts().iter().map(|item| item.text.as_str()).collect::<Vec<_>>().join(" ")
    }

    /// Polls until `done` says so; fails the test after ten seconds.
    fn until(lobby: &mut Lobby<Roster>, mut done: impl FnMut(&Lobby<Roster>, &Progress<Roster>) -> bool) -> Progress<Roster> {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let progress = lobby.poll();
            if done(lobby, &progress) {
                return progress;
            }
            assert!(Instant::now() < end, "still: {}", shown(lobby));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_window_shows_that_it_waits_and_gets_its_seat_when_the_room_is_full() {
        let server = server(2);
        let mut first = enter(server.client_address(), Some(0), Some(server.addr()));
        until(&mut first, |lobby, _| shown(lobby).contains("WAITING FOR THE OTHER PLAYERS"));
        assert!(shown(&first).contains(&format!("THIS COMPUTER CONNECT TO {}", server.addr())), "{}", shown(&first));

        assert_eq!(first.invite(), Some(server.addr().to_string().as_str()));
        assert!(shown(&first).contains("CTRL C: COPY THE ADDRESS"), "{}", shown(&first));
        first.copied();
        assert!(shown(&first).contains("IS COPIED") && !shown(&first).contains("CTRL C"), "{}", shown(&first));

        let mut second = enter(server.client_address(), None, None);
        assert!(second.invite().is_none() && !shown(&second).contains("CTRL C"), "only the host has an address to give");
        assert!(shown(&second).contains(&format!("HOST: {}", server.addr())), "{}", shown(&second));
        for (lobby, slot) in [(&mut first, 0), (&mut second, 1)] {
            let Progress::Joined(joined) = until(lobby, |_, progress| !matches!(progress, Progress::Waiting)) else { panic!("{}", shown(lobby)) };
            assert_eq!((joined.slot, joined.players), (slot, 2));
        }
    }

    #[test]
    fn a_window_that_closes_while_it_waits_leaves_its_seat_to_another() {
        let server = server(2);
        let mut quits = enter(server.client_address(), Some(0), None);
        until(&mut quits, |lobby, _| shown(lobby).contains("WAITING"));
        let start = Instant::now();
        drop(quits);
        assert!(start.elapsed() < LEAVE_TIME, "the join was canceled, not waited for");

        // The server may need a moment to see it.
        std::thread::sleep(Duration::from_millis(300));
        let mut windows = [enter(server.client_address(), Some(0), None), enter(server.client_address(), Some(1), None)];
        for lobby in &mut windows {
            let progress = until(lobby, |_, progress| !matches!(progress, Progress::Waiting));
            assert!(matches!(progress, Progress::Joined(_)), "{}", shown(lobby));
        }
    }

    #[test]
    fn a_failed_join_is_told_once_and_stays_on_the_screen() {
        let mut nobody = enter("127.0.0.1:1".to_string(), None, None);
        until(&mut nobody, |_, progress| matches!(progress, Progress::Failed(_)));
        assert!(matches!(nobody.poll(), Progress::Waiting));
        assert!(shown(&nobody).contains("COULD NOT JOIN"), "{}", shown(&nobody));
        assert!(shown(&nobody).contains("could not reach the host"), "{}", shown(&nobody));

        let server = server(2);
        let mut first = enter(server.client_address(), Some(0), None);
        until(&mut first, |lobby, _| shown(lobby).contains("WAITING"));
        let mut same_seat = enter(server.client_address(), Some(0), None);
        until(&mut same_seat, |_, progress| matches!(progress, Progress::Failed(_)));
        assert!(shown(&same_seat).contains("the seat is taken"), "{}", shown(&same_seat));
    }

    #[test]
    fn the_host_names_an_address_that_others_can_use() {
        let fixed: SocketAddr = "192.168.0.5:7777".parse().unwrap();
        assert_eq!(reachable(fixed), fixed);
        assert_eq!(reachable("0.0.0.0:7777".parse().unwrap()).port(), 7777);
    }
}
