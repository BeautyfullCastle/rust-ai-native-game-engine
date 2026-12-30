//! One room: player slots, the tick clock, input collection, tick
//! finalization, confirmed-tick delivery, time-sync feedback, checksum
//! comparison and late join. A room can be *authoritative* (see
//! `authoritative` and `AuthoritativeConfig`): then it also runs the game's
//! simulation on the confirmed bundles.
//!
//! # Tick finalize rule
//!
//! A running room has a clock origin `t0` (server time of tick 0). Tick `T`
//! is *finalized* when server time reaches its deadline
//! `t0 + ceil(T * 1_000_000 / tick_rate)` microseconds, in tick order, no
//! earlier and no later than the caller's `update(now)` calls allow. At that
//! moment, for each slot:
//!
//! - the slot has a player and an accepted input for `T` is buffered: the
//!   input (and its commands) goes into the bundle as is;
//! - otherwise the slot's previous input is used, without commands, and the
//!   bundle marks the slot `FLAG_REPEATED` (and `FLAG_ABSENT` when nobody
//!   plays the slot).
//!
//! The bundle is then final. Inputs for `T` that arrive later are dropped
//! (counted, and reported to the sender as negative slack in its
//! `TimeSync`); the sender learns the truth from the bundle.
use std::collections::{BTreeMap, BTreeSet};

use std::collections::VecDeque;

use orr_proto::{
    confirmed_encoded_len, Bundle, Channel, ConnId, Endpoint, Hello, InputEntry, RejectReason, ServerMsg, SlotConfirmed, TimeSync, Welcome,
    BYE_KICKED_CHEAT, BYE_KICKED_DESYNC, FLAG_ABSENT, FLAG_REPEATED, MAX_PLAYER_DATA, NO_SLOT, SERVER_SLOT, WELCOME_AUTHORITATIVE,
};
use orr_session::DesyncDump;

use crate::authoritative::{DumpWriter, ServerSim, Violation};
use crate::validate::{InputCtx, InputValidator, Verdict};

/// How long a kicked connection is kept open so the `Bye` can arrive
/// (microseconds).
const KICK_GRACE_US: u64 = 2_000_000;

/// Authoritative-mode settings of a room (see the crate docs).
#[derive(Clone, Debug)]
pub struct AuthoritativeConfig {
    /// Slots the server plays itself (AI players, scripted events). Nobody
    /// can join them; their input and commands come from
    /// [`ServerSim::drive`]. The room starts without them.
    pub server_slots: Vec<u8>,
    /// A client whose checksum is wrong this many times within
    /// `kick_window_secs` is kicked on the last one (`0` = never kick).
    pub kick_after_corrections: u32,
    pub kick_window_secs: u32,
    /// A client with this many audit violations (or a `Verdict::Kick`) is
    /// kicked (`0` = violations are only logged).
    pub violation_limit: u32,
}

impl Default for AuthoritativeConfig {
    fn default() -> Self {
        Self { server_slots: Vec::new(), kick_after_corrections: 3, kick_window_secs: 60, violation_limit: 5 }
    }
}

/// What a slot's input is while nobody plays it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VacantPolicy {
    /// Keep repeating the last input the slot had (the design's rule).
    #[default]
    RepeatLast,
    /// Use the room's default input.
    Default,
}

/// Room settings. Every client learns them from `Welcome`.
#[derive(Clone, Debug)]
pub struct RoomConfig {
    pub player_count: u8,
    pub tick_rate: u32,
    pub seed: u64,
    /// Build hash every client must have; `0` accepts any.
    pub build_hash: u64,
    /// Byte size of one input.
    pub input_size: u32,
    /// Input of a slot before its player sent one (`input_size` bytes).
    pub default_input: Vec<u8>,
    /// Opaque game configuration, handed to clients in `Welcome`.
    pub config_blob: Vec<u8>,
    /// Clients report a checksum every this many verified ticks.
    pub checksum_interval: u32,
    /// The room starts once this many clients are ready and no connected
    /// client is still syncing.
    pub min_players_to_start: u8,
    /// Confirmed ticks kept for late joiners and resends.
    pub retain_ticks: u32,
    /// A `TimeSync` goes to each client every this many finalized ticks.
    pub sync_interval_ticks: u32,
    /// Each confirmed bundle is sent in this many consecutive packets to a
    /// client that has not acked it (loss cover), then again after a
    /// resend timeout.
    pub bundle_redundancy: u8,
    /// After the first `bundle_redundancy` copies, an unacked bundle rides
    /// in every this-many-th packet until the client acks it (`0` = off:
    /// wait for the resend timeout of 1.5 round trips instead).
    pub repeat_gap_ticks: u32,
    /// Round trip assumed for a client before its first ping.
    pub default_rtt_us: u32,
    /// Payload budget of one unreliable message.
    pub max_unreliable_payload: u32,
    /// A donor that does not upload a snapshot within this many ticks is
    /// replaced.
    pub join_timeout_ticks: u32,
    /// A departed player's slot is kept for its token this many ticks.
    pub reserve_ticks: u32,
    /// A player signal (`Disconnected`, `Reconnected`, `Removed`, or `Added`
    /// after the start) takes effect this many ticks after the tick in which
    /// the server announces it. The announcement travels on the reliable
    /// channel and the confirmed bundles on the unreliable one, so a lost
    /// packet could let a client verify the tick before the announcement
    /// arrives. The lead gives the reliable channel time to resend.
    pub signal_lead_ticks: u32,
    /// A running room with nobody in it for this many ticks is closed.
    pub idle_close_ticks: u32,
    /// Inputs for ticks further than this ahead of the clock are ignored.
    pub max_ticks_ahead: u32,
    pub vacant_policy: VacantPolicy,
    /// Keep every confirmed bundle (for replays and tests) in
    /// [`Room::recorded`](crate::RelayServer::recorded).
    pub record_all: bool,
}

impl RoomConfig {
    pub fn new(player_count: u8, tick_rate: u32, seed: u64, input_size: u32) -> Self {
        Self {
            player_count,
            tick_rate,
            seed,
            build_hash: 0,
            input_size,
            default_input: vec![0; input_size as usize],
            config_blob: Vec::new(),
            checksum_interval: 30,
            min_players_to_start: player_count,
            retain_ticks: 900,
            sync_interval_ticks: 6,
            bundle_redundancy: 3,
            repeat_gap_ticks: 1,
            default_rtt_us: 100_000,
            max_unreliable_payload: 1100,
            join_timeout_ticks: 300,
            reserve_ticks: 600,
            signal_lead_ticks: 10,
            idle_close_ticks: 1800,
            max_ticks_ahead: 120,
            vacant_policy: VacantPolicy::RepeatLast,
            record_all: false,
        }
    }
}

/// Things that happened, for logs and tests. Drain with
/// [`RelayServer::drain_notes`](crate::RelayServer::drain_notes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerNote {
    RoomStarted { room: u64, t0_us: u64 },
    PlayerJoined { room: u64, slot: u8, from_tick: u64 },
    PlayerLeft { room: u64, slot: u8, from_tick: u64 },
    Rejected { conn: ConnId, reason: RejectReason },
    /// `finalized` is the server tick when the mismatch was found.
    Desync { room: u64, tick: u64, finalized: u64, reports: Vec<(u8, u64)> },
    SnapshotRequested { room: u64, donor: u8, joiner: u8, tick: u64 },
    /// A donor's snapshot went to the joiner. `verified`: its checksum matched
    /// the majority of the checksums the other clients reported for `tick`.
    /// `false` when no other client had a report to compare with (a two
    /// player room, or the snapshot tick is no checksum tick).
    SnapshotRelayed { room: u64, donor: u8, joiner: u8, tick: u64, backlog_ticks: u32, verified: bool },
    /// A donor's snapshot was not forwarded: its checksum differed from the
    /// majority of the other clients' reports for `tick` (`majority` is that
    /// value, `None` when the other reports did not agree with each other).
    /// The donor is skipped for this join and the next donor is asked.
    SnapshotRejected { room: u64, donor: u8, joiner: u8, tick: u64, checksum: u64, majority: Option<u64> },
    JoinFailed { room: u64, joiner: u8, reason: RejectReason },
    BadMessage { conn: ConnId },
    RoomClosed { room: u64 },
    /// Authoritative mode: the server sent `slot` its frame of `tick`
    /// (`bytes` compressed) because its checksum at `from_tick` was wrong.
    Correction { room: u64, slot: u8, from_tick: u64, tick: u64, bytes: u32 },
    /// Authoritative mode: a late joiner got the server's own snapshot.
    ServerSnapshot { room: u64, joiner: u8, tick: u64, bytes: u32 },
    /// Authoritative mode: an input or a tick broke a rule of the game.
    Violation { room: u64, slot: u8, tick: u64, reason: String },
    /// A player was removed (`orr_proto::BYE_KICKED_*`).
    Kicked { room: u64, slot: u8, code: u8, reason: String },
}

/// Per-slot counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlotStats {
    /// Ticks confirmed with this slot's own input.
    pub delivered: u64,
    /// Ticks confirmed with a repeated input while a player was present.
    pub repeated: u64,
    /// Input entries that arrived after their tick was final and had not
    /// been seen before.
    pub late_dropped: u64,
    pub rejected_by_validator: u64,
    pub bundles_sent: u64,
}

/// Room counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomStats {
    pub finalized: u64,
    pub slots: Vec<SlotStats>,
    pub desyncs: u64,
    pub snapshots_relayed: u64,
    /// Relayed snapshots that no other client's checksum could confirm.
    pub snapshots_unverified: u64,
    /// Donor snapshots refused because the checksum was not the majority's.
    pub snapshots_rejected: u64,
    /// Authoritative mode: corrections sent, kicks, violations, snapshots
    /// the server made itself, ticks the server simulated.
    pub corrections: u64,
    pub kicks: u64,
    pub violations: u64,
    pub server_snapshots: u64,
    pub server_ticks: u64,
}

pub(crate) struct Out<'a, E: Endpoint> {
    pub ep: &'a mut E,
    pub notes: &'a mut Vec<ServerNote>,
    pub now_us: u64,
    /// Connections to close at a time (microseconds).
    pub closing: &'a mut BTreeMap<ConnId, u64>,
    pub dumps: &'a mut dyn DumpWriter,
}

impl<E: Endpoint> Out<'_, E> {
    pub fn send(&mut self, conn: ConnId, channel: Channel, msg: &ServerMsg) {
        self.ep.send(conn, channel, &msg.encode());
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    /// Welcome sent, still syncing its clock.
    Lobby,
    /// Synced, waiting for the room to start.
    LobbyReady,
    /// Late join: waiting for a donor's snapshot.
    AwaitSnapshot,
    /// Late join: snapshot and backlog sent, waiting for `Ready`.
    CatchUp,
    Playing,
}

/// What the players of the room know about the seat of a slot (see
/// `Room::announce_seat`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Seat {
    /// No player was announced, or the seat was removed.
    Empty,
    /// A player is in the room and was announced.
    Present,
    /// The player left and the seat is reserved for its token.
    Away,
}

/// A change of a seat, in the order the room announced it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SeatEvent {
    Added,
    Disconnected,
    Reconnected,
    Removed,
}

impl SeatEvent {
    /// `data`: the start data of the player, for `Added`.
    fn message(self, slot: u8, from_tick: u64, seq: u32, data: &[u8]) -> ServerMsg {
        match self {
            SeatEvent::Added => ServerMsg::Presence { slot, present: true, from_tick, seq, data: data.to_vec() },
            SeatEvent::Disconnected => ServerMsg::Presence { slot, present: false, from_tick, seq, data: Vec::new() },
            SeatEvent::Reconnected => ServerMsg::SeatChange { slot, change: orr_proto::SEAT_RECONNECTED, from_tick, seq },
            SeatEvent::Removed => ServerMsg::SeatChange { slot, change: orr_proto::SEAT_REMOVED, from_tick, seq },
        }
    }
}

struct SeatRec {
    /// Number of the signal, from 1 (see `Room::signal_seq`).
    seq: u32,
    from_tick: u64,
    slot: u8,
    event: SeatEvent,
    /// The start data of the player, for `Added`; empty for the other events.
    data: Vec<u8>,
}

struct Player {
    conn: ConnId,
    token: u64,
    phase: Phase,
    /// The start data of the `Hello` of this connection. The room announces it with `Added`
    /// only. A player who comes back to a seat that was announced (`Reconnected`) keeps the
    /// data that the seat was announced with, because every sim has applied it already.
    data: Vec<u8>,
}

#[derive(Clone, Copy)]
struct SendRec {
    count: u8,
    last_us: u64,
}

#[derive(Default)]
struct Window {
    from: u64,
    min: i32,
    sum: i64,
    n: u32,
    late: u32,
}

impl Window {
    fn reset(&mut self, from: u64) {
        *self = Window { from, min: i32::MAX, ..Window::default() };
    }
    fn sample(&mut self, slack_us: i64) {
        let s = slack_us.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        self.min = self.min.min(s);
        self.sum += i64::from(s);
        self.n += 1;
    }
}

struct Slot {
    player: Option<Player>,
    /// Authoritative mode: the server plays this slot.
    server_owned: bool,
    /// `(token, until finalized tick)`: the slot is kept for a returning
    /// player.
    reserved: Option<(u64, u64)>,
    seat: Seat,
    last_input: Vec<u8>,
    pending: BTreeMap<u64, (Vec<u8>, Vec<Vec<u8>>)>,
    /// Ticks whose input this slot already delivered (or that were judged).
    seen: BTreeSet<u64>,
    acked: u64,
    sent: BTreeMap<u64, SendRec>,
    rtt_hint_us: u32,
    win: Window,
    stats: SlotStats,
}

struct PendingJoin {
    joiner: u8,
    started_tick: u64,
    /// Donors that failed this join.
    tried: BTreeSet<u8>,
    /// The snapshot request that is out. `None` while no donor has a checksum
    /// tick the server can ask for yet (see `Room::snapshot_tick`).
    ask: Option<SnapshotAsk>,
}

/// A `SnapshotRequest` that waits for its answer.
struct SnapshotAsk {
    donor: u8,
    request_id: u32,
    /// The tick the server chose.
    tick: u64,
}

/// What the other clients' checksums say about a donor snapshot.
enum SnapCheck {
    /// Matches the majority of the reports.
    Match,
    Mismatch { majority: Option<u64> },
    /// Nobody can confirm it.
    Unverified,
}

pub(crate) struct Room {
    pub id: u64,
    cfg: RoomConfig,
    running: bool,
    t0_us: u64,
    finalized: u64,
    slots: Vec<Slot>,
    log: BTreeMap<u64, Bundle>,
    recorded: Vec<Bundle>,
    checksums: BTreeMap<u64, BTreeMap<u8, u64>>,
    notified: BTreeSet<u64>,
    join: Option<PendingJoin>,
    next_request: u32,
    empty_since: Option<u64>,
    last_sync_tick: u64,
    desyncs: u64,
    snapshots_relayed: u64,
    snapshots_unverified: u64,
    snapshots_rejected: u64,
    auth: Option<Auth>,
    pending_violations: Vec<(u64, Violation)>,
    /// Every seat change announced, oldest first (pruned like `log`). A late
    /// joiner gets the ones after its snapshot tick.
    seat_log: Vec<SeatRec>,
    /// Signals announced so far. The signal of `seat_log` number `seq` is
    /// the `seq`-th one; a bundle tells the clients how many signals have a
    /// tick up to its own (the signal fence), see `Room::signals_up_to`.
    signal_seq: u32,
}

struct AnchorRec {
    tick: u64,
    checksum: u64,
    frame: Vec<u8>,
}

#[derive(Default)]
struct AuthSlot {
    /// Reports for ticks up to this one came from a timeline the server
    /// already corrected.
    corrected_through: u64,
    /// Server ticks of the recent corrections, for the kick rule.
    correction_ticks: VecDeque<u64>,
    violations: u32,
}

/// Authoritative-mode state of a room.
struct Auth {
    cfg: AuthoritativeConfig,
    sim: Box<dyn ServerSim>,
    /// The server's checksum at each checkpoint tick still judged.
    checks: BTreeMap<u64, u64>,
    /// Frames at the last checkpoints, for dumps.
    anchors: VecDeque<AnchorRec>,
    slots: Vec<AuthSlot>,
    corrections: u64,
    kicks: u64,
    violations: u64,
    server_snapshots: u64,
    server_ticks: u64,
    /// Every checkpoint checksum of the server (when the room records all).
    history: Vec<(u64, u64)>,
}

fn compress(bytes: &[u8]) -> Vec<u8> {
    lz4_flex::block::compress_prepend_size(bytes)
}

fn require_same_build_hash(a: u64, b: u64) -> bool {
    a == 0 || b == 0 || a == b
}

impl Room {
    pub fn new(id: u64, cfg: RoomConfig) -> Self {
        assert!(cfg.player_count > 0 && cfg.player_count <= orr_proto::msg::MAX_SLOTS, "player_count out of range");
        assert!(cfg.tick_rate > 0, "tick_rate must be positive");
        assert_eq!(cfg.default_input.len() as u32, cfg.input_size, "default_input must have input_size bytes");
        let slots = (0..cfg.player_count)
            .map(|_| Slot {
                player: None,
                server_owned: false,
                reserved: None,
                seat: Seat::Empty,
                last_input: cfg.default_input.clone(),
                pending: BTreeMap::new(),
                seen: BTreeSet::new(),
                acked: 0,
                sent: BTreeMap::new(),
                rtt_hint_us: cfg.default_rtt_us,
                win: Window { min: i32::MAX, ..Window::default() },
                stats: SlotStats::default(),
            })
            .collect();
        Self {
            id,
            cfg,
            running: false,
            t0_us: 0,
            finalized: 0,
            slots,
            log: BTreeMap::new(),
            recorded: Vec::new(),
            checksums: BTreeMap::new(),
            notified: BTreeSet::new(),
            join: None,
            next_request: 1,
            empty_since: None,
            last_sync_tick: 0,
            desyncs: 0,
            snapshots_relayed: 0,
            snapshots_unverified: 0,
            snapshots_rejected: 0,
            auth: None,
            pending_violations: Vec::new(),
            seat_log: Vec::new(),
            signal_seq: 0,
        }
    }

    /// An authoritative room: besides relaying, the server simulates `sim`
    /// on the confirmed bundles. Panics when `sim` does not fit `cfg`.
    pub fn new_authoritative(id: u64, mut cfg: RoomConfig, auth: AuthoritativeConfig, sim: Box<dyn ServerSim>) -> Self {
        assert_eq!(sim.input_size(), cfg.input_size, "the sim's input size must equal the room's");
        assert_eq!(sim.player_count(), cfg.player_count, "the sim's player count must equal the room's");
        assert_eq!(sim.tick(), 0, "the server sim starts at tick 0");
        let mut server_slots = auth.server_slots.clone();
        server_slots.sort_unstable();
        server_slots.dedup();
        assert!(server_slots.iter().all(|&s| s < cfg.player_count), "server slot out of range");
        let humans = cfg.player_count - server_slots.len() as u8;
        assert!(humans > 0, "an authoritative room needs at least one player slot");
        cfg.min_players_to_start = cfg.min_players_to_start.clamp(1, humans);
        let n = usize::from(cfg.player_count);
        let mut room = Self::new(id, cfg);
        for &s in &server_slots {
            room.slots[usize::from(s)].server_owned = true;
        }
        room.auth = Some(Auth {
            cfg: AuthoritativeConfig { server_slots, ..auth },
            sim,
            checks: BTreeMap::new(),
            anchors: VecDeque::new(),
            slots: (0..n).map(|_| AuthSlot::default()).collect(),
            corrections: 0,
            kicks: 0,
            violations: 0,
            server_snapshots: 0,
            server_ticks: 0,
            history: Vec::new(),
        });
        room
    }

    pub fn stats(&self) -> RoomStats {
        RoomStats {
            finalized: self.finalized,
            slots: self.slots.iter().map(|s| s.stats).collect(),
            desyncs: self.desyncs,
            snapshots_relayed: self.snapshots_relayed,
            snapshots_unverified: self.snapshots_unverified,
            snapshots_rejected: self.snapshots_rejected,
            corrections: self.auth.as_ref().map_or(0, |a| a.corrections),
            kicks: self.auth.as_ref().map_or(0, |a| a.kicks),
            violations: self.auth.as_ref().map_or(0, |a| a.violations),
            server_snapshots: self.auth.as_ref().map_or(0, |a| a.server_snapshots),
            server_ticks: self.auth.as_ref().map_or(0, |a| a.server_ticks),
        }
    }

    pub fn recorded(&self) -> &[Bundle] {
        &self.recorded
    }

    /// The server's own checksum at every checkpoint tick so far (needs
    /// `record_all` and an authoritative room).
    pub fn server_checksums(&self) -> &[(u64, u64)] {
        self.auth.as_ref().map_or(&[], |a| &a.history)
    }

    pub fn finalized(&self) -> u64 {
        self.finalized
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn connected_count(&self) -> usize {
        self.slots.iter().filter(|s| s.player.is_some()).count()
    }

    /// Seats that a new player gets: not taken, not kept for a player who may come back, not the server's own.
    pub fn free_count(&self) -> usize {
        self.slots.iter().filter(|s| self.is_free(s)).count()
    }

    fn is_free(&self, s: &Slot) -> bool {
        s.player.is_none() && !s.reserved.is_some_and(|(_, until)| until > self.finalized) && !s.server_owned
    }

    pub fn slot_of(&self, conn: ConnId) -> Option<u8> {
        self.slots.iter().position(|s| s.player.as_ref().is_some_and(|p| p.conn == conn)).map(|i| i as u8)
    }

    fn tick_us_ceil(&self, tick: u64) -> u64 {
        let n = u128::from(tick) * 1_000_000 + u128::from(self.cfg.tick_rate) - 1;
        (n / u128::from(self.cfg.tick_rate)) as u64
    }

    /// Server time at which `tick` is finalized.
    pub fn deadline(&self, tick: u64) -> u64 {
        self.t0_us.saturating_add(self.tick_us_ceil(tick))
    }

    // ---- joining and leaving -------------------------------------------

    /// Picks the slot for a `Hello`. Returns the slot, the token to hand
    /// out, and a stale connection of the same player that must be closed.
    fn pick_slot(&mut self, h: &Hello, new_token: u64) -> Result<(u8, u64, Option<ConnId>), RejectReason> {
        let n = self.slots.len();
        // Reclaim by token: a vacant slot reserved for it, or a still
        // "connected" slot of the same token (the old connection is stale).
        if h.token != 0 {
            for (i, s) in self.slots.iter().enumerate() {
                if let Some(p) = &s.player {
                    if p.token == h.token {
                        return Ok((i as u8, h.token, Some(p.conn)));
                    }
                } else if s.reserved.is_some_and(|(t, _)| t == h.token) {
                    return Ok((i as u8, h.token, None));
                }
            }
        }
        if h.want_slot != NO_SLOT {
            let i = h.want_slot as usize;
            if i >= n {
                return Err(RejectReason::BadRequest);
            }
            if !self.is_free(&self.slots[i]) {
                return Err(RejectReason::SlotTaken);
            }
            return Ok((h.want_slot, new_token, None));
        }
        for (i, s) in self.slots.iter().enumerate() {
            if self.is_free(s) {
                return Ok((i as u8, new_token, None));
            }
        }
        Err(RejectReason::RoomFull)
    }

    /// Handles an accepted-or-refused `Hello`. On success returns the slot
    /// and the stale connection to close, if any.
    pub fn hello<E: Endpoint>(
        &mut self,
        out: &mut Out<'_, E>,
        conn: ConnId,
        h: &Hello,
        new_token: u64,
    ) -> Result<(u8, Option<ConnId>), RejectReason> {
        if !require_same_build_hash(self.cfg.build_hash, h.build_hash) {
            return Err(RejectReason::BuildHashMismatch { server: self.cfg.build_hash, client: h.build_hash });
        }
        if h.input_size != self.cfg.input_size {
            return Err(RejectReason::InputSizeMismatch { server: self.cfg.input_size, client: h.input_size });
        }
        if h.player_data.len() > MAX_PLAYER_DATA {
            return Err(RejectReason::PlayerDataTooLarge { max: MAX_PLAYER_DATA as u32, len: h.player_data.len() as u32 });
        }
        let (slot, token, stale) = self.pick_slot(h, new_token)?;
        if stale.is_some() {
            // The old connection is gone for the others too: they see
            // `Disconnected` now and `Reconnected` when this join is done.
            self.vacate(out, slot, true);
        }
        let phase = if self.running { Phase::AwaitSnapshot } else { Phase::Lobby };
        let s = &mut self.slots[slot as usize];
        s.player = Some(Player { conn, token, phase, data: h.player_data.clone() });
        s.reserved = None;
        s.pending.clear();
        s.seen.clear();
        s.sent.clear();
        s.acked = self.finalized;
        s.win.reset(self.finalized + 1);
        self.empty_since = None;
        let welcome = Welcome {
            room: self.id,
            slot,
            player_count: self.cfg.player_count,
            tick_rate: self.cfg.tick_rate,
            seed: self.cfg.seed,
            build_hash: self.cfg.build_hash,
            input_size: self.cfg.input_size,
            checksum_interval: self.cfg.checksum_interval,
            token,
            running: self.running,
            t0_us: if self.running { self.t0_us } else { 0 },
            server_time_us: out.now_us,
            finalized_tick: self.finalized,
            config: self.cfg.config_blob.clone(),
            flags: if self.auth.is_some() { WELCOME_AUTHORITATIVE } else { 0 },
        };
        out.send(conn, Channel::Reliable, &ServerMsg::Welcome(welcome));
        if self.running {
            self.pump_join(out);
        }
        Ok((slot, stale))
    }

    /// Removes the player of `slot` (left, disconnected or replaced).
    /// `announce` tells the others.
    pub fn vacate<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, announce: bool) {
        let running = self.running;
        let finalized = self.finalized;
        let reserve = u64::from(self.cfg.reserve_ticks);
        let lead = u64::from(self.cfg.signal_lead_ticks);
        let s = &mut self.slots[slot as usize];
        let Some(p) = s.player.take() else { return };
        s.reserved = if running { Some((p.token, finalized + reserve)) } else { None };
        s.pending.clear();
        s.sent.clear();
        let was_playing = matches!(p.phase, Phase::Playing | Phase::CatchUp);
        if self.cfg.vacant_policy == VacantPolicy::Default {
            self.slots[slot as usize].last_input = self.cfg.default_input.clone();
        }
        if announce && was_playing {
            let from_tick = finalized + 1;
            out.notes.push(ServerNote::PlayerLeft { room: self.id, slot, from_tick });
            self.announce_seat(out, slot, SeatEvent::Disconnected, from_tick + lead);
        }
        // A join that depended on this slot.
        if let Some(j) = &self.join {
            if j.joiner == slot {
                self.join = None;
            } else if j.ask.as_ref().is_some_and(|a| a.donor == slot) {
                self.donor_failed(out);
            }
        }
        if self.connected_count() == 0 {
            self.empty_since = Some(finalized);
        }
        if running {
            self.pump_join(out);
        } else {
            self.maybe_start(out);
        }
    }

    fn broadcast<E: Endpoint>(&self, out: &mut Out<'_, E>, msg: &ServerMsg) {
        for s in &self.slots {
            if let Some(p) = &s.player {
                if matches!(p.phase, Phase::Playing | Phase::CatchUp) {
                    out.send(p.conn, Channel::Reliable, msg);
                }
            }
        }
    }

    /// Tells every player in the game that the seat of `slot` changes from
    /// `from_tick` on, and keeps the change for late joiners. Every client
    /// turns it into a player signal of that tick, so the order of the calls
    /// is the order of the signals.
    fn announce_seat<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, event: SeatEvent, from_tick: u64) {
        self.slots[usize::from(slot)].seat = match event {
            SeatEvent::Added | SeatEvent::Reconnected => Seat::Present,
            SeatEvent::Disconnected => Seat::Away,
            SeatEvent::Removed => Seat::Empty,
        };
        if self.auth.is_some() {
            // The server sim of an authoritative room gets no player
            // signals, so the clients must not apply any either. Only the
            // old `Presence` messages go out (the clients need them to know
            // when a late join is done).
            let present = match event {
                SeatEvent::Added | SeatEvent::Reconnected => true,
                SeatEvent::Disconnected => false,
                SeatEvent::Removed => return,
            };
            self.broadcast(out, &ServerMsg::Presence { slot, present, from_tick, seq: 0, data: Vec::new() });
            return;
        }
        // The count of `signals_up_to` needs the ticks to be in the order of the numbers.
        debug_assert!(self.seat_log.last().is_none_or(|r| r.from_tick <= from_tick));
        self.signal_seq += 1;
        let seq = self.signal_seq;
        let data = match event {
            SeatEvent::Added => self.slots[usize::from(slot)].player.as_ref().map(|p| p.data.clone()).unwrap_or_default(),
            _ => Vec::new(),
        };
        let msg = event.message(slot, from_tick, seq, &data);
        self.seat_log.push(SeatRec { seq, from_tick, slot, event, data });
        self.broadcast(out, &msg);
    }

    /// How many signals have a tick at or before `tick`: the clients must
    /// have all of them before they verify `tick`. The signals after
    /// `tick` are never pruned from `seat_log` (the log keeps every signal
    /// after the oldest bundle it keeps). Signals are announced for ticks
    /// after the finalized one, so the count of a finalized tick never grows.
    fn signals_up_to(&self, tick: u64) -> u32 {
        let later = self.seat_log.iter().filter(|r| r.from_tick > tick).count() as u32;
        self.signal_seq - later
    }

    // ---- start ----------------------------------------------------------

    pub fn ready<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8) {
        let finalized = self.finalized;
        let Some(p) = self.slots[slot as usize].player.as_mut() else { return };
        match p.phase {
            Phase::Lobby => {
                p.phase = Phase::LobbyReady;
                self.maybe_start(out);
            }
            Phase::CatchUp => {
                p.phase = Phase::Playing;
                let from_tick = finalized + 1;
                self.slots[slot as usize].win.reset(from_tick);
                out.notes.push(ServerNote::PlayerJoined { room: self.id, slot, from_tick });
                let event = if self.slots[slot as usize].seat == Seat::Empty { SeatEvent::Added } else { SeatEvent::Reconnected };
                self.announce_seat(out, slot, event, from_tick + u64::from(self.cfg.signal_lead_ticks));
            }
            _ => {}
        }
    }

    fn maybe_start<E: Endpoint>(&mut self, out: &mut Out<'_, E>) {
        if self.running {
            return;
        }
        let ready = self.slots.iter().filter(|s| s.player.as_ref().is_some_and(|p| p.phase == Phase::LobbyReady)).count();
        let syncing = self.slots.iter().any(|s| s.player.as_ref().is_some_and(|p| p.phase == Phase::Lobby));
        if ready < usize::from(self.cfg.min_players_to_start) || syncing {
            return;
        }
        self.running = true;
        self.t0_us = out.now_us;
        self.finalized = 0;
        self.last_sync_tick = 0;
        out.notes.push(ServerNote::RoomStarted { room: self.id, t0_us: self.t0_us });
        for i in 0..self.slots.len() {
            let t0 = self.t0_us;
            let now = out.now_us;
            let s = &mut self.slots[i];
            s.win.reset(1);
            if let Some(p) = s.player.as_mut() {
                p.phase = Phase::Playing;
                let conn = p.conn;
                out.send(conn, Channel::Reliable, &ServerMsg::Start { t0_us: t0, server_time_us: now });
                out.notes.push(ServerNote::PlayerJoined { room: self.id, slot: i as u8, from_tick: 1 });
            }
        }
        // Everybody who plays from the first tick is a new player of tick 1.
        // (Authoritative rooms have no player signals, see `announce_seat`.)
        for i in 0..self.slots.len() {
            if self.auth.is_none() && self.slots[i].player.is_some() {
                self.announce_seat(out, i as u8, SeatEvent::Added, 1);
            }
        }
    }

    // ---- pings, inputs, checksums ----------------------------------------

    pub fn ping<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, seq: u32, client_time_us: u64, rtt_hint_us: u32) {
        let Some(p) = &self.slots[slot as usize].player else { return };
        let conn = p.conn;
        if rtt_hint_us > 0 {
            self.slots[slot as usize].rtt_hint_us = rtt_hint_us;
        }
        let t0 = if self.running { self.t0_us } else { u64::MAX };
        out.send(
            conn,
            Channel::Unreliable,
            &ServerMsg::Pong { seq, client_time_us, server_time_us: out.now_us, t0_us: t0, finalized_tick: self.finalized },
        );
    }

    pub fn input<V: InputValidator, E: Endpoint>(
        &mut self,
        out: &mut Out<'_, E>,
        validator: &mut V,
        slot: u8,
        claimed_slot: u8,
        ack_tick: u64,
        entries: Vec<InputEntry>,
    ) {
        if claimed_slot != slot || !self.running {
            return;
        }
        let finalized = self.finalized;
        let max_tick = finalized + u64::from(self.cfg.max_ticks_ahead);
        let now = out.now_us;
        let room = self.id;
        let s = &mut self.slots[slot as usize];
        if s.player.as_ref().is_none_or(|p| p.phase != Phase::Playing) {
            return;
        }
        s.acked = s.acked.max(ack_tick.min(finalized));
        let mut kick_for: Option<u64> = None;
        for e in entries {
            if e.tick == 0 || e.tick > max_tick || e.input.len() as u32 != self.cfg.input_size {
                continue;
            }
            if !s.seen.insert(e.tick) {
                continue;
            }
            let deadline = self.t0_us.saturating_add(tick_us(e.tick, self.cfg.tick_rate));
            let slack = deadline as i64 - now as i64;
            s.win.sample(slack);
            if e.tick <= finalized {
                s.stats.late_dropped += 1;
                continue;
            }
            let ctx = InputCtx { room, slot, tick: e.tick, finalized, last_input: &s.last_input, now_us: now };
            match validator.validate(&ctx, &e.input, &e.commands) {
                Verdict::Accept => {
                    s.pending.insert(e.tick, (e.input, e.commands));
                }
                Verdict::DropCommands => {
                    s.pending.insert(e.tick, (e.input, Vec::new()));
                }
                Verdict::Reject => s.stats.rejected_by_validator += 1,
                Verdict::Kick => {
                    s.stats.rejected_by_validator += 1;
                    kick_for.get_or_insert(e.tick);
                }
            }
        }
        if let Some(tick) = kick_for {
            self.record_violation(out, slot, tick, "input refused by the validator".to_string(), true);
        }
    }

    pub fn checksum<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, tick: u64, checksum: u64) {
        self.record_checksum(out, slot, tick, checksum);
        // A new report may give a waiting join a tick to ask for.
        self.ask_donor(out);
    }

    fn record_checksum<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, tick: u64, checksum: u64) {
        if !self.running || tick > self.finalized {
            return;
        }
        if self.auth.is_some() {
            self.auth_checksum(out, slot, tick, checksum);
            return;
        }
        let reports = self.checksums.entry(tick).or_default();
        reports.insert(slot, checksum);
        let mismatch = reports.values().any(|&c| c != checksum);
        if mismatch && self.notified.insert(tick) {
            let list: Vec<(u8, u64)> = reports.iter().map(|(&s, &c)| (s, c)).collect();
            self.desyncs += 1;
            out.notes.push(ServerNote::Desync { room: self.id, tick, finalized: self.finalized, reports: list.clone() });
            self.broadcast(out, &ServerMsg::Desync { tick, reports: list });
        }
    }

    // ---- clock ------------------------------------------------------------

    /// Finalizes every tick whose deadline has passed and sends out what
    /// that produced.
    pub fn advance<E: Endpoint>(&mut self, out: &mut Out<'_, E>) {
        if !self.running {
            return;
        }
        let mut any = false;
        while self.deadline(self.finalized + 1) <= out.now_us {
            self.finalize_next();
            any = true;
        }
        if any {
            self.expire_seats(out);
            self.process_violations(out);
            self.send_confirmed(out);
            self.send_time_sync(out);
            self.prune();
        }
        if let Some(j) = &self.join {
            if self.finalized.saturating_sub(j.started_tick) > u64::from(self.cfg.join_timeout_ticks) {
                if j.ask.is_some() {
                    self.donor_failed(out);
                    self.pump_join(out);
                } else {
                    let joiner = j.joiner;
                    self.fail_join(out, joiner, RejectReason::JoinTimedOut);
                }
            }
        }
    }

    /// Removes the seats whose reservation ran out (the slot is free for
    /// other players from now on) and tells the players.
    fn expire_seats<E: Endpoint>(&mut self, out: &mut Out<'_, E>) {
        let finalized = self.finalized;
        let lead = u64::from(self.cfg.signal_lead_ticks);
        for i in 0..self.slots.len() {
            let s = &mut self.slots[i];
            if s.player.is_none() && s.seat == Seat::Away && s.reserved.is_some_and(|(_, until)| until <= finalized) {
                s.reserved = None;
                self.announce_seat(out, i as u8, SeatEvent::Removed, finalized + 1 + lead);
            }
        }
    }

    /// Whether the room has been empty long enough to close.
    pub fn should_close(&self) -> bool {
        self.running
            && self.empty_since.is_some_and(|t| self.finalized.saturating_sub(t) >= u64::from(self.cfg.idle_close_ticks))
    }

    fn finalize_next(&mut self) {
        let tick = self.finalized + 1;
        let policy = self.cfg.vacant_policy;
        let mut driven = match self.auth.as_mut() {
            Some(a) => a.sim.drive(tick, &a.cfg.server_slots),
            None => Vec::new(),
        };
        let mut slots = Vec::with_capacity(self.slots.len());
        for (i, s) in self.slots.iter_mut().enumerate() {
            if s.server_owned {
                let at = driven.iter().position(|(slot, _, _)| usize::from(*slot) == i);
                let (input, mut commands) = match at {
                    Some(at) => {
                        let (_, input, commands) = driven.swap_remove(at);
                        (input, commands)
                    }
                    None => (Vec::new(), Vec::new()),
                };
                let input = if input.len() as u32 == self.cfg.input_size { input } else { self.cfg.default_input.clone() };
                commands.truncate(orr_proto::msg::MAX_COMMANDS_PER_SLOT);
                commands.retain(|c| c.len() <= orr_proto::msg::MAX_COMMAND_BYTES);
                s.stats.delivered += 1;
                s.last_input = input.clone();
                slots.push(SlotConfirmed { input, commands, flags: 0 });
                continue;
            }
            let playing = s.player.as_ref().is_some_and(|p| p.phase == Phase::Playing);
            let got = if playing { s.pending.remove(&tick) } else { None };
            let (input, commands, flags) = match got {
                Some((input, commands)) => {
                    s.stats.delivered += 1;
                    s.last_input = input.clone();
                    (input, commands, 0)
                }
                None => {
                    let mut flags = FLAG_REPEATED;
                    if playing {
                        s.stats.repeated += 1;
                        s.win.late += 1;
                    } else {
                        flags |= FLAG_ABSENT;
                        if policy == VacantPolicy::Default {
                            s.last_input = self.cfg.default_input.clone();
                        }
                    }
                    (s.last_input.clone(), Vec::new(), flags)
                }
            };
            s.pending.retain(|&t, _| t > tick);
            slots.push(SlotConfirmed { input, commands, flags });
        }
        let bundle = Bundle { tick, signals: self.signals_up_to(tick), slots };
        if let Some(a) = self.auth.as_mut() {
            for v in a.sim.step(&bundle) {
                self.pending_violations.push((tick, v));
            }
            a.server_ticks += 1;
            if tick % u64::from(self.cfg.checksum_interval.max(1)) == 0 {
                let checksum = a.sim.checksum();
                a.checks.insert(tick, checksum);
                if self.cfg.record_all {
                    a.history.push((tick, checksum));
                }
                a.anchors.push_back(AnchorRec { tick, checksum, frame: a.sim.frame_bytes() });
                while a.anchors.len() > 3 {
                    a.anchors.pop_front();
                }
            }
        }
        if self.cfg.record_all {
            self.recorded.push(bundle.clone());
        }
        self.log.insert(tick, bundle);
        self.finalized = tick;
    }

    fn prune(&mut self) {
        let finalized = self.finalized;
        for s in &mut self.slots {
            let floor = finalized.saturating_sub(64);
            s.seen = s.seen.split_off(&floor);
        }
        let keep = finalized.saturating_sub(u64::from(self.cfg.checksum_interval) * 16);
        self.checksums = self.checksums.split_off(&keep);
        self.notified = self.notified.split_off(&keep);
        if let Some(a) = self.auth.as_mut() {
            a.checks = a.checks.split_off(&keep);
        }
        // Never prune while a join is being arranged: its snapshot may be
        // older than the usual window.
        if self.join.is_none() {
            let floor = finalized.saturating_sub(u64::from(self.cfg.retain_ticks));
            self.log = self.log.split_off(&(floor + 1));
            self.seat_log.retain(|r| r.from_tick > floor);
        }
    }

    fn resend_timeout_us(&self, rtt_hint_us: u32) -> u64 {
        let tick = 1_000_000 / u64::from(self.cfg.tick_rate);
        (u64::from(rtt_hint_us) * 3 / 2 + tick).max(2 * tick)
    }

    fn send_confirmed<E: Endpoint>(&mut self, out: &mut Out<'_, E>) {
        let now = out.now_us;
        let input_size = self.cfg.input_size;
        let limit = self.cfg.max_unreliable_payload as usize;
        // What is left for bundles once the header and the checksum are in.
        let budget = limit.saturating_sub(confirmed_encoded_len([], input_size));
        let redundancy = self.cfg.bundle_redundancy;
        let repeat_gap_us = u64::from(self.cfg.repeat_gap_ticks) * 875_000 / u64::from(self.cfg.tick_rate);
        let floor = self.log.keys().next().copied().unwrap_or(self.finalized + 1);
        let mut dropped = Vec::new();
        for i in 0..self.slots.len() {
            let timeout = self.resend_timeout_us(self.slots[i].rtt_hint_us);
            let s = &mut self.slots[i];
            let Some(p) = &s.player else { continue };
            if !matches!(p.phase, Phase::Playing | Phase::CatchUp) {
                continue;
            }
            let conn = p.conn;
            if s.acked + 1 < floor {
                // The client is further behind than the server keeps.
                dropped.push(i as u8);
                continue;
            }
            let acked = s.acked;
            s.sent = s.sent.split_off(&(acked + 1));
            // When the due bundles do not all fit: fresh ones first, then the oldest
            // (the client needs a gap filled before it can use the ticks above it).
            let mut due: Vec<(bool, u64, usize)> = Vec::new();
            for (&t, b) in self.log.range(acked + 1..).take_while(|(t, _)| **t <= self.finalized) {
                let is_due = match s.sent.get(&t) {
                    None => true,
                    Some(r) if r.count < redundancy => true,
                    Some(r) if repeat_gap_us > 0 => now.saturating_sub(r.last_us) >= repeat_gap_us,
                    Some(r) => now.saturating_sub(r.last_us) >= timeout,
                };
                if !is_due {
                    continue;
                }
                if confirmed_encoded_len([b], input_size) > limit {
                    // Too big for a datagram: send it reliably, once.
                    if s.sent.get(&t).is_none_or(|r| r.last_us != u64::MAX) {
                        out.send(conn, Channel::Reliable, &ServerMsg::Confirmed { input_size, bundles: vec![b.clone()] });
                        s.sent.insert(t, SendRec { count: u8::MAX, last_us: u64::MAX });
                        s.stats.bundles_sent += 1;
                    }
                    continue;
                }
                let est = t
                    .checked_sub(1)
                    .and_then(|p| self.log.get(&p))
                    .map_or_else(|| b.encoded_len(input_size), |p| b.encoded_len_after(p, input_size));
                due.push((s.sent.get(&t).is_some_and(|r| r.count >= redundancy), t, est));
            }
            due.sort_unstable();
            let mut used = 0usize;
            let mut ticks: Vec<u64> = Vec::new();
            for (_, t, len) in due {
                if used + len <= budget {
                    used += len;
                    ticks.push(t);
                }
            }
            // The estimates assume each bundle follows its predecessor tick and
            // leave out the signal count trailer; check the exact size of the
            // message and drop the last-chosen until it fits. One bundle always
            // fits: a larger one went the reliable way above.
            let chosen: Vec<Bundle> = loop {
                let mut sorted = ticks.clone();
                sorted.sort_unstable();
                let exact = confirmed_encoded_len(sorted.iter().map(|t| &self.log[t]), input_size);
                if exact <= limit || sorted.len() <= 1 {
                    break sorted.iter().map(|t| self.log[t].clone()).collect();
                }
                ticks.pop();
            };
            if chosen.is_empty() {
                continue;
            }
            for b in &chosen {
                let r = s.sent.entry(b.tick).or_insert(SendRec { count: 0, last_us: now });
                r.count = r.count.saturating_add(1);
                r.last_us = now;
                s.stats.bundles_sent += 1;
            }
            out.send(conn, Channel::Unreliable, &ServerMsg::Confirmed { input_size, bundles: chosen });
        }
        for slot in dropped {
            if let Some(conn) = self.slots[slot as usize].player.as_ref().map(|p| p.conn) {
                out.send(conn, Channel::Reliable, &ServerMsg::Bye { code: 1 });
                out.ep.disconnect(conn);
            }
            self.vacate(out, slot, true);
        }
    }

    fn send_time_sync<E: Endpoint>(&mut self, out: &mut Out<'_, E>) {
        if self.finalized < self.last_sync_tick + u64::from(self.cfg.sync_interval_ticks) {
            return;
        }
        let finalized = self.finalized;
        self.last_sync_tick = finalized;
        for s in &mut self.slots {
            let Some(p) = &s.player else { continue };
            if p.phase != Phase::Playing {
                continue;
            }
            let w = &s.win;
            if w.n > 0 {
                let avg = (w.sum / i64::from(w.n)) as i32;
                let msg = ServerMsg::TimeSync(TimeSync {
                    window_from: w.from,
                    finalized,
                    min_slack_us: w.min,
                    avg_slack_us: avg,
                    samples: w.n,
                    late: w.late,
                });
                out.send(p.conn, Channel::Unreliable, &msg);
            }
            s.win.reset(finalized + 1);
        }
    }

    // ---- late join --------------------------------------------------------

    /// Starts the next join if none is running: asks a donor for a snapshot.
    fn pump_join<E: Endpoint>(&mut self, out: &mut Out<'_, E>) {
        if self.auth.is_some() {
            // Authoritative: the server's own frame, no donor needed.
            while let Some(joiner) = self
                .slots
                .iter()
                .position(|s| s.player.as_ref().is_some_and(|p| p.phase == Phase::AwaitSnapshot))
            {
                self.join_from_server(out, joiner as u8);
            }
            return;
        }
        if self.join.is_some() {
            self.ask_donor(out);
            return;
        }
        let Some(joiner) = self
            .slots
            .iter()
            .position(|s| s.player.as_ref().is_some_and(|p| p.phase == Phase::AwaitSnapshot))
        else {
            return;
        };
        self.start_join(out, joiner as u8, BTreeSet::new());
    }

    fn start_join<E: Endpoint>(&mut self, out: &mut Out<'_, E>, joiner: u8, tried: BTreeSet<u8>) {
        self.join = Some(PendingJoin { joiner, started_tick: self.finalized, tried, ask: None });
        self.ask_donor(out);
    }

    /// Sends the `SnapshotRequest` of the join in progress to the first donor
    /// that has a tick to offer. Does nothing while a request is out. When
    /// every untried donor lacks a tick the join waits: the next `Checksum`
    /// message asks again, and `join_timeout_ticks` ends the wait. When no
    /// untried donor is left the join fails.
    fn ask_donor<E: Endpoint>(&mut self, out: &mut Out<'_, E>) {
        let Some(j) = &self.join else { return };
        if j.ask.is_some() {
            return;
        }
        let joiner = j.joiner;
        let donors: Vec<u8> = (0..self.slots.len() as u8)
            .filter(|i| {
                !j.tried.contains(i) && self.slots[usize::from(*i)].player.as_ref().is_some_and(|p| p.phase == Phase::Playing)
            })
            .collect();
        if donors.is_empty() {
            self.fail_join(out, joiner, RejectReason::NoDonor);
            return;
        }
        let Some((donor, tick)) = donors.iter().find_map(|&d| self.snapshot_tick(d, joiner).map(|t| (d, t))) else {
            return;
        };
        let request_id = self.next_request;
        self.next_request += 1;
        let conn = self.slots[usize::from(donor)].player.as_ref().unwrap().conn;
        out.send(conn, Channel::Reliable, &ServerMsg::SnapshotRequest { request_id, tick });
        out.notes.push(ServerNote::SnapshotRequested { room: self.id, donor, joiner, tick });
        if let Some(j) = self.join.as_mut() {
            j.ask = Some(SnapshotAsk { donor, request_id, tick });
        }
    }

    /// The players whose checksums judge a snapshot of `donor` for `joiner`:
    /// the players that are in the game now, without the donor, the joiner
    /// and the server's own slots. A player that left is not in the set, so
    /// its old reports count for nothing.
    fn snapshot_voters(&self, donor: u8, joiner: u8) -> Vec<u8> {
        (0..self.slots.len() as u8)
            .filter(|&i| {
                let s = &self.slots[usize::from(i)];
                i != donor && i != joiner && !s.server_owned && s.player.as_ref().is_some_and(|p| p.phase == Phase::Playing)
            })
            .collect()
    }

    /// The tick the server asks `donor` for: the newest checksum tick that
    /// the donor reported (so it still keeps that frame), that the server
    /// holds the bundles after, and that a majority of the voters
    /// (`snapshot_voters`) reported too (so their checksums can judge the
    /// snapshot). With no voter the newest checksum tick of the donor counts.
    /// The donor's session keeps the frames of its latest checksum ticks
    /// (`RelayConfig::keep_anchors`), and declines a tick it no longer has.
    fn snapshot_tick(&self, donor: u8, joiner: u8) -> Option<u64> {
        let interval = u64::from(self.cfg.checksum_interval.max(1));
        let voters = self.snapshot_voters(donor, joiner);
        self.checksums
            .iter()
            .rev()
            .find(|(tick, reports)| {
                let reported = voters.iter().filter(|s| reports.contains_key(s)).count();
                **tick != 0
                    && **tick % interval == 0
                    && reports.contains_key(&donor)
                    && (voters.is_empty() || reported * 2 > voters.len())
                    && self.covers(**tick)
            })
            .map(|(tick, _)| *tick)
    }

    /// The donor failed (declined, left, too slow, bad snapshot): try the
    /// next one.
    fn donor_failed<E: Endpoint>(&mut self, out: &mut Out<'_, E>) {
        let Some(mut j) = self.join.take() else { return };
        if let Some(a) = &j.ask {
            j.tried.insert(a.donor);
        }
        self.start_join(out, j.joiner, j.tried);
    }

    fn fail_join<E: Endpoint>(&mut self, out: &mut Out<'_, E>, joiner: u8, reason: RejectReason) {
        self.join = None;
        out.notes.push(ServerNote::JoinFailed { room: self.id, joiner, reason });
        if let Some(conn) = self.slots[joiner as usize].player.as_ref().map(|p| p.conn) {
            out.send(conn, Channel::Reliable, &ServerMsg::Reject(reason));
        }
        // The client closes the connection after the reject; the slot is
        // freed by its disconnect. Free it now so the next join can go on.
        self.slots[joiner as usize].player = None;
        self.pump_join(out);
    }

    pub fn snapshot_declined<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, request_id: u32) {
        if self.join.as_ref().and_then(|j| j.ask.as_ref()).is_some_and(|a| a.donor == slot && a.request_id == request_id) {
            self.donor_failed(out);
        }
    }

    /// The donor sent the frame of the tick the server asked for. The server
    /// judges its checksum and forwards the snapshot to the joiner, or
    /// refuses it and asks the next donor.
    pub fn snapshot_uploaded<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, request_id: u32, checksum: u64, data: Vec<u8>) {
        let Some(j) = &self.join else { return };
        let Some(ask) = &j.ask else { return };
        if ask.donor != slot || ask.request_id != request_id {
            return;
        }
        let (joiner, tick) = (j.joiner, ask.tick);
        // The server must hold every confirmed tick after the snapshot.
        if !self.covers(tick) {
            self.donor_failed(out);
            return;
        }
        match self.judge_snapshot(joiner, slot, tick, checksum) {
            SnapCheck::Match => self.forward_snapshot(out, tick, checksum, data, true),
            SnapCheck::Unverified => self.forward_snapshot(out, tick, checksum, data, false),
            SnapCheck::Mismatch { majority } => {
                self.snapshots_rejected += 1;
                out.notes.push(ServerNote::SnapshotRejected { room: self.id, donor: slot, joiner, tick, checksum, majority });
                self.donor_failed(out);
            }
        }
    }

    /// The server holds the confirmed bundles of every tick after `tick`.
    fn covers(&self, tick: u64) -> bool {
        tick <= self.finalized
            && (tick == self.finalized || self.log.contains_key(&(tick + 1)))
            && (tick + 1..=self.finalized).all(|t| self.log.contains_key(&t))
    }

    /// Compares a donor snapshot's checksum with what the voters
    /// (`snapshot_voters`) reported for its tick. The server cannot recompute
    /// the checksum from the data (it does not know the components of the
    /// game). The joiner checks that the data has that checksum and tick. The
    /// donor is one vote too. It is accepted when more than half of the
    /// donor and all voters report its checksum. A voter that did not report
    /// counts as not agreeing. So one wrong client among three does not cost
    /// an honest donor its place, and a donor that stands alone against the
    /// others is refused. Without any voter, or without any report from the
    /// voters, nobody can compare.
    fn judge_snapshot(&self, joiner: u8, donor: u8, tick: u64, checksum: u64) -> SnapCheck {
        let voters = self.snapshot_voters(donor, joiner);
        let reports: Vec<u64> = self
            .checksums
            .get(&tick)
            .map(|r| voters.iter().filter_map(|s| r.get(s).copied()).collect())
            .unwrap_or_default();
        if reports.is_empty() {
            return SnapCheck::Unverified;
        }
        let agree = reports.iter().filter(|c| **c == checksum).count() + 1;
        if agree * 2 > voters.len() + 1 {
            return SnapCheck::Match;
        }
        let mut counts: BTreeMap<u64, usize> = BTreeMap::new();
        for c in &reports {
            *counts.entry(*c).or_default() += 1;
        }
        let majority = counts.iter().find(|(_, n)| **n * 2 > voters.len()).map(|(c, _)| *c);
        SnapCheck::Mismatch { majority }
    }

    /// Sends the snapshot and the confirmed bundles after it.
    fn forward_snapshot<E: Endpoint>(&mut self, out: &mut Out<'_, E>, tick: u64, checksum: u64, data: Vec<u8>, verified: bool) {
        let Some(j) = self.join.take() else { return };
        let Some(slot) = j.ask.as_ref().map(|a| a.donor) else { return };
        let joiner = j.joiner;
        let Some(conn) = self.slots[joiner as usize].player.as_ref().map(|p| p.conn) else {
            return;
        };
        let signals = self.signals_up_to(tick);
        out.send(conn, Channel::Reliable, &ServerMsg::JoinSnapshot { tick, checksum, data, signals });
        // The snapshot holds the signals up to its tick (`signals` of them).
        // The later seat changes it does not know are sent again, in their order.
        for rec in self.seat_log.iter().filter(|r| r.from_tick > tick) {
            out.send(conn, Channel::Reliable, &rec.event.message(rec.slot, rec.from_tick, rec.seq, &rec.data));
        }
        let input_size = self.cfg.input_size;
        let mut backlog = 0u32;
        let mut chunk: Vec<Bundle> = Vec::new();
        let mut chunk_bytes = 0usize;
        for (_, b) in self.log.range(tick + 1..).take_while(|(t, _)| **t <= self.finalized) {
            let len = b.encoded_len(input_size);
            if chunk_bytes + len > 60_000 && !chunk.is_empty() {
                out.send(conn, Channel::Reliable, &ServerMsg::Confirmed { input_size, bundles: std::mem::take(&mut chunk) });
                chunk_bytes = 0;
            }
            chunk.push(b.clone());
            chunk_bytes += len;
            backlog += 1;
        }
        if !chunk.is_empty() {
            out.send(conn, Channel::Reliable, &ServerMsg::Confirmed { input_size, bundles: chunk });
        }
        let finalized = self.finalized;
        let s = &mut self.slots[joiner as usize];
        if let Some(p) = s.player.as_mut() {
            p.phase = Phase::CatchUp;
        }
        s.acked = finalized;
        s.sent.clear();
        self.snapshots_relayed += 1;
        if !verified {
            self.snapshots_unverified += 1;
        }
        out.notes.push(ServerNote::SnapshotRelayed { room: self.id, donor: slot, joiner, tick, backlog_ticks: backlog, verified });
        self.pump_join(out);
    }
}

fn tick_us(tick: u64, tick_rate: u32) -> u64 {
    let n = u128::from(tick) * 1_000_000 + u128::from(tick_rate) - 1;
    (n / u128::from(tick_rate)) as u64
}

// ---- authoritative mode ---------------------------------------------------

impl Room {
    /// A late joiner or rejoiner gets the server's frame at the last
    /// finalized tick. No backlog: every later bundle follows through the
    /// normal confirmed stream.
    fn join_from_server<E: Endpoint>(&mut self, out: &mut Out<'_, E>, joiner: u8) {
        let finalized = self.finalized;
        let Some(a) = self.auth.as_mut() else { return };
        debug_assert_eq!(a.sim.tick(), finalized);
        let (tick, checksum, data) = (a.sim.tick(), a.sim.checksum(), compress(&a.sim.frame_bytes()));
        let bytes = data.len() as u32;
        a.server_snapshots += 1;
        let s = &mut self.slots[usize::from(joiner)];
        let Some(p) = s.player.as_mut() else { return };
        p.phase = Phase::CatchUp;
        let conn = p.conn;
        s.acked = finalized;
        s.sent.clear();
        out.send(conn, Channel::Reliable, &ServerMsg::JoinSnapshot { tick, checksum, data, signals: 0 });
        out.notes.push(ServerNote::ServerSnapshot { room: self.id, joiner, tick, bytes });
        out.notes.push(ServerNote::SnapshotRelayed { room: self.id, donor: SERVER_SLOT, joiner, tick, backlog_ticks: 0, verified: true });
        self.snapshots_relayed += 1;
    }

    /// Judges a client's checksum against the server's own. The server is
    /// the truth, so a mismatch names the client as the diverged one.
    fn auth_checksum<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, tick: u64, checksum: u64) {
        let finalized = self.finalized;
        let window = u64::from(self.cfg.tick_rate) * u64::from(self.auth.as_ref().map_or(0, |a| a.cfg.kick_window_secs));
        let Some(a) = self.auth.as_mut() else { return };
        let Some(&server_cs) = a.checks.get(&tick) else { return };
        let Some(st) = a.slots.get_mut(usize::from(slot)) else { return };
        if tick <= st.corrected_through || checksum == server_cs {
            return;
        }
        // Diverged.
        let kick_n = a.cfg.kick_after_corrections;
        st.correction_ticks.push_back(finalized);
        while st.correction_ticks.front().is_some_and(|&t| t + window < finalized) {
            st.correction_ticks.pop_front();
        }
        let kick = kick_n > 0 && st.correction_ticks.len() as u32 >= kick_n;
        st.corrected_through = finalized;
        let recent = st.correction_ticks.len();
        self.desyncs += 1;
        let reports = vec![(slot, checksum), (SERVER_SLOT, server_cs)];
        out.notes.push(ServerNote::Desync { room: self.id, tick, finalized, reports: reports.clone() });
        self.write_server_dump(out, slot, tick, &reports, server_cs);
        let Some(conn) = self.slots[usize::from(slot)].player.as_ref().map(|p| p.conn) else { return };
        if kick {
            let reason = format!("diverged {recent} times within {} s (last at tick {tick})", self.auth.as_ref().map_or(0, |a| a.cfg.kick_window_secs));
            self.kick(out, slot, BYE_KICKED_DESYNC, reason);
            return;
        }
        out.send(conn, Channel::Reliable, &ServerMsg::Desync { tick, reports });
        let Some(a) = self.auth.as_mut() else { return };
        let (to_tick, to_checksum, data) = (a.sim.tick(), a.sim.checksum(), compress(&a.sim.frame_bytes()));
        a.corrections += 1;
        let bytes = data.len() as u32;
        out.send(conn, Channel::Reliable, &ServerMsg::Correction { from_tick: tick, tick: to_tick, checksum: to_checksum, data });
        out.notes.push(ServerNote::Correction { room: self.id, slot, from_tick: tick, tick: to_tick, bytes });
    }

    /// Writes the server's `.orrd` for a mismatch: its last checkpoint frame
    /// before `tick` and the confirmed bundles since. `local_slot` is
    /// `SERVER_SLOT`, `reports` hold the client's and the server's checksums.
    fn write_server_dump<E: Endpoint>(
        &self,
        out: &mut Out<'_, E>,
        slot: u8,
        tick: u64,
        reports: &[(u8, u64)],
        server_cs: u64,
    ) {
        let Some(a) = self.auth.as_ref() else { return };
        let anchor = a.anchors.iter().rev().find(|r| r.tick < tick);
        let (anchor_tick, anchor_checksum, anchor_frame) = match anchor {
            Some(r) => (r.tick, r.checksum, r.frame.clone()),
            None => (0, 0, Vec::new()),
        };
        let mut ticks = Vec::new();
        for (expect, (&t, b)) in (anchor_tick + 1..).zip(self.log.range(anchor_tick + 1..)) {
            if t != expect {
                break;
            }
            ticks.push(b.clone());
        }
        let dump = DesyncDump {
            build_hash: a.sim.build_hash(),
            seed: self.cfg.seed,
            tick_rate: self.cfg.tick_rate,
            player_count: self.cfg.player_count,
            input_size: self.cfg.input_size,
            checksum_interval: self.cfg.checksum_interval,
            local_slot: SERVER_SLOT,
            desync_tick: tick,
            local_checksum: server_cs,
            reports: reports.to_vec(),
            anchor_tick,
            anchor_checksum,
            anchor_frame,
            ticks,
        };
        out.dumps.write_dump(&format!("server_desync_tick{tick}_slot{slot}.orrd"), dump.to_bytes());
    }

    fn process_violations<E: Endpoint>(&mut self, out: &mut Out<'_, E>) {
        for (tick, v) in std::mem::take(&mut self.pending_violations) {
            self.record_violation(out, v.slot, tick, v.reason, false);
        }
    }

    /// Logs a rule violation of `slot`; kicks when forced or when the slot
    /// reached the violation limit.
    fn record_violation<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, tick: u64, reason: String, force: bool) {
        let Some(a) = self.auth.as_mut() else { return };
        let Some(st) = a.slots.get_mut(usize::from(slot)) else { return };
        let s = &self.slots[usize::from(slot)];
        if s.server_owned || s.player.is_none() {
            return;
        }
        st.violations += 1;
        a.violations += 1;
        let n = st.violations;
        out.notes.push(ServerNote::Violation { room: self.id, slot, tick, reason: reason.clone() });
        let limit = a.cfg.violation_limit;
        if force || (limit > 0 && n >= limit) {
            self.kick(out, slot, BYE_KICKED_CHEAT, format!("{n} violations, last at tick {tick}: {reason}"));
        }
    }

    /// Removes the player of `slot` with a `Bye` carrying `code`. The slot is
    /// not reserved for it.
    fn kick<E: Endpoint>(&mut self, out: &mut Out<'_, E>, slot: u8, code: u8, reason: String) {
        let Some(conn) = self.slots[usize::from(slot)].player.as_ref().map(|p| p.conn) else { return };
        out.send(conn, Channel::Reliable, &ServerMsg::Bye { code });
        out.closing.insert(conn, out.now_us + KICK_GRACE_US);
        out.notes.push(ServerNote::Kicked { room: self.id, slot, code, reason });
        if let Some(a) = self.auth.as_mut() {
            a.kicks += 1;
        }
        self.vacate(out, slot, true);
        self.slots[usize::from(slot)].reserved = None;
        if self.slots[usize::from(slot)].seat == Seat::Away {
            self.announce_seat(out, slot, SeatEvent::Removed, self.finalized + 1 + u64::from(self.cfg.signal_lead_ticks));
        }
    }
}
