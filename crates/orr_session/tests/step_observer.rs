//! A step observer sees every system of every tick and changes nothing.

use std::sync::{Arc, Mutex};

use orr_session::{ControlOp, PlayConfig, PlaySession};
use orr_sim::{PlayerSlot, StepObserver};
use orr_testgame::{Arena, ArenaConfig, ArenaInput};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Seen {
    Start(u64),
    System(u16, &'static str),
    End(u64),
}

struct Log(Arc<Mutex<Vec<Seen>>>);

impl StepObserver for Log {
    fn tick_started(&mut self, tick: u64) {
        self.0.lock().unwrap().push(Seen::Start(tick));
    }
    fn system_finished(&mut self, index: u16, name: &'static str) {
        self.0.lock().unwrap().push(Seen::System(index, name));
    }
    fn tick_finished(&mut self, tick: u64) {
        self.0.lock().unwrap().push(Seen::End(tick));
    }
}

fn session() -> PlaySession<Arena> {
    PlaySession::new(PlayConfig::new(2, 9, 60), ArenaConfig { player_count: 2 })
}

/// Moves and shoots, so every system has work.
fn run(s: &mut PlaySession<Arena>, ticks: u64) -> Vec<u64> {
    (0..ticks)
        .map(|t| {
            for slot in 0..2u8 {
                let bits = (t as u8).wrapping_mul(37).wrapping_add(slot.wrapping_mul(91));
                let mut input = ArenaInput::default();
                bytemuck::bytes_of_mut(&mut input)[0] = bits & 0x1f;
                s.set_input(PlayerSlot(slot), input);
            }
            s.control(ControlOp::Step(1));
            s.frame().checksum()
        })
        .collect()
}

fn ticks_of(log: &[Seen]) -> Vec<u64> {
    log.iter().filter_map(|s| if let Seen::Start(t) = s { Some(*t) } else { None }).collect()
}

#[test]
fn an_observed_run_has_the_same_checksums() {
    let plain = run(&mut session(), 300);
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut observed = session();
    observed.set_step_observer(Some(Box::new(Log(log.clone()))));
    assert_eq!(run(&mut observed, 300), plain);
    assert_eq!(ticks_of(&log.lock().unwrap()), (1..=300).collect::<Vec<_>>());

    // Switched on and off half-way.
    let mut mixed = session();
    let mut sums = run(&mut mixed, 100);
    assert_eq!(sums, plain[..100]);
    mixed.set_step_observer(Some(Box::new(Log(log.clone()))));
    // `run` starts its input pattern anew, so compare with a plain session driven the same way.
    let mut same = session();
    run(&mut same, 100);
    sums = run(&mut mixed, 50);
    assert_eq!(sums, run(&mut same, 50));
    mixed.set_step_observer(None);
    assert_eq!(run(&mut mixed, 50), run(&mut same, 50));
}

#[test]
fn systems_are_reported_in_order_and_seeks_report_the_ticks_they_run() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut s = session();
    run(&mut s, 200);
    s.set_step_observer(Some(Box::new(Log(log.clone()))));
    run(&mut s, 1);
    let one = std::mem::take(&mut *log.lock().unwrap());
    assert_eq!(one.first(), Some(&Seen::Start(201)));
    assert_eq!(one.last(), Some(&Seen::End(201)));
    let systems: Vec<u16> = one.iter().filter_map(|s| if let Seen::System(i, _) = s { Some(*i) } else { None }).collect();
    assert_eq!(systems, [0, 1, 2]);

    // Tick 50 left the ring of recent frames, so the seek runs ticks again from an older frame.
    let sum = s.checksum_at(50);
    s.control(ControlOp::Seek(50));
    assert_eq!(Some(s.frame().checksum()), sum);
    assert_eq!(ticks_of(&log.lock().unwrap()).last(), Some(&50));

    log.lock().unwrap().clear();
    s.set_step_observer(None);
    run(&mut s, 3);
    assert!(log.lock().unwrap().is_empty(), "a removed observer is not called");
}
