//! A relay client with its own first frame: the game starts from it, and so does a dump made
//! before the first anchor.
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use orr_proto::{Channel, Link, LinkEvent, ServerMsg, Welcome};
use orr_session::{ClientState, DesyncDump, DumpCollector, RelayClient, RelayClientConfig};
use orr_sim::Simulation;
use orr_testgame::{Arena, ArenaConfig, ArenaInput};

#[derive(Clone, Default)]
struct ScriptedLink(Rc<RefCell<VecDeque<LinkEvent>>>);

impl Link for ScriptedLink {
    fn send(&mut self, _channel: Channel, _data: &[u8]) {}
    fn poll(&mut self) -> Option<LinkEvent> {
        self.0.borrow_mut().pop_front()
    }
    fn close(&mut self) {}
}

#[test]
fn the_first_frame_starts_the_game_and_the_dump() {
    let link = ScriptedLink::default();
    let receive = |msg: ServerMsg| link.0.borrow_mut().push_back(LinkEvent::Message { channel: Channel::Reliable, data: msg.encode() });
    let dumps = DumpCollector::default();
    let mut client = RelayClient::<Arena, _>::new(RelayClientConfig::new(1, 1), link.clone(), |_| ArenaConfig { player_count: 2 }, dumps.clone())
        // An empty world, unlike `Arena::setup`, which spawns the players.
        .with_first_frame(|_| {});
    link.0.borrow_mut().push_back(LinkEvent::Connected);
    client.update(0, &mut |_| (ArenaInput::default(), Vec::new()));
    receive(ServerMsg::Welcome(Welcome {
        room: 1,
        build_hash: orr_sim::build_hash_of(1, 0),
        slot: 0,
        player_count: 2,
        tick_rate: 60,
        seed: 9,
        input_size: std::mem::size_of::<ArenaInput>() as u32,
        checksum_interval: 30,
        token: 1,
        running: false,
        t0_us: 0,
        server_time_us: 0,
        finalized_tick: 0,
        config: Vec::new(),
        flags: 0,
    }));
    receive(ServerMsg::Start { t0_us: 0, server_time_us: 0 });
    client.update(1, &mut |_| (ArenaInput::default(), Vec::new()));
    assert_eq!(*client.state(), ClientState::Playing);

    receive(ServerMsg::Desync { tick: 1, reports: Vec::new() });
    client.update(2, &mut |_| (ArenaInput::default(), Vec::new()));
    let written = dumps.take();
    let dump = DesyncDump::from_bytes(&written[0].1).unwrap();
    let empty = Simulation::<Arena>::with_setup(60, 9, 1, |_| {});
    let filled = Simulation::<Arena>::with_build_id(ArenaConfig { player_count: 2 }, 60, 9, 1);
    assert_eq!((dump.anchor_tick, dump.anchor_checksum), (0, empty.checksum()));
    assert_ne!(empty.checksum(), filled.checksum());
    assert_eq!(dump.anchor_frame, empty.frame().to_bytes());
    assert!(dump.replay::<Arena>(ArenaConfig { player_count: 2 }, 1).is_ok());
}
