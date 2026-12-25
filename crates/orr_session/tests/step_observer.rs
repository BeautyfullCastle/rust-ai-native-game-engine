//! The step observer watches a session without changing what it computes.

use std::sync::{Arc, Mutex};

use orr_fp::FP;
use orr_session::{ControlOp, PlayConfig, PlaySession, PlayerSlot};
use orr_sim::StepObserver;
use orr_testgame::{Arena, ArenaConfig, ArenaInput};

/// Records the calls as text.
#[derive(Default)]
struct Log(Mutex<Vec<String>>);

impl StepObserver for Log {
    fn tick_started(&self) {
        self.0.lock().unwrap().push("tick".into());
    }
    fn system_started(&self, index: usize, name: &'static str) {
        self.0.lock().unwrap().push(format!("{index} {name}"));
    }
    fn system_finished(&self, index: usize) {
        self.0.lock().unwrap().push(format!("{index} done"));
    }
    fn tick_finished(&self) {
        self.0.lock().unwrap().push("tick done".into());
    }
}

/// Checksums of 90 live ticks, then of a seek back that runs ticks again.
fn run(observer: Option<Arc<Log>>) -> Vec<u64> {
    // A short ring and sparse keyframes, so that the seek has ticks to run again.
    let mut config = PlayConfig::new(2, 7, 60);
    config.keyframe_interval = 20;
    config.ring_capacity = 16;
    let mut session = PlaySession::<Arena>::new(config, ArenaConfig { player_count: 2 });
    if let Some(observer) = observer {
        session.set_step_observer(Some(observer));
    }
    let mut checksums = Vec::new();
    for tick in 0..90u64 {
        for slot in 0..2u8 {
            let axis = |n: u64| FP::from_int((n % 3) as i32 - 1);
            let input =
                ArenaInput::new(axis(tick + u64::from(slot)), axis(tick / 7), tick % 5 == 0);
            session.set_input(PlayerSlot(slot), input);
        }
        session.control(ControlOp::Step(1));
        checksums.push(session.frame().checksum());
    }
    session.control(ControlOp::Seek(45));
    checksums.push(session.frame().checksum());
    checksums
}

#[test]
fn checksums_are_identical_with_the_observer_on_and_off() {
    let log = Arc::new(Log::default());
    assert_eq!(run(Some(log.clone())), run(None));

    let calls = log.0.lock().unwrap();
    let first = [
        "tick",
        "0 MoveSystem",
        "0 done",
        "1 FireSystem",
        "1 done",
        "2 BulletSystem",
        "2 done",
        "tick done",
    ];
    assert_eq!(&calls[..first.len()], &first);
    let ticks = calls.iter().filter(|call| *call == "tick").count();
    assert!(
        ticks > 90,
        "a seek that runs ticks again reports them too: {ticks}"
    );
}
