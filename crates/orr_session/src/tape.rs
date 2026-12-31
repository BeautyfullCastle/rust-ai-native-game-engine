//! Records a [`Session`](crate::Session) as an `.orrp` replay.
//!
//! A session predicts, so its ticks run more than once. The tape keeps a tick when it is verified, with the inputs that
//! every player of the game agrees on. It is shared, so that the recording outlives a session that panics on its thread.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use orr_ecs::Frame;
use orr_sim::{Game, PlayerSlot, TickInputs};

use crate::replay::{ReplayHeader, ReplayWriter};

/// The same as [`crate::PlayConfig`] has.
const KEYFRAME_INTERVAL: u64 = 60;
const KEYFRAME_BUDGET: usize = 64 << 20;

/// A handle to the recording of one session, see [`crate::Session::record_into`]. Clones are the same recording.
pub struct Tape<G: Game>(Arc<Mutex<Option<Reel<G>>>>);

struct Reel<G: Game> {
    writer: ReplayWriter<G>,
    first: u64,
    stride: u64,
    /// What the ticks after the verified one ran with last.
    predicted: BTreeMap<u64, TickInputs<G::Input, G::Command>>,
    /// The tick whose rules panicked.
    died: Option<u64>,
}

impl<G: Game> Clone for Tape<G> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<G: Game> Default for Tape<G> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<G: Game> Reel<G> {
    fn start(header: ReplayHeader, seat: Option<PlayerSlot>, frame: &Frame) -> Self {
        let mut writer = ReplayWriter::new(header);
        if let Some(seat) = seat {
            writer.record_seat(seat);
        }
        writer.record_keyframe(frame);
        writer.record_checksum(frame.tick(), frame.checksum());
        Self { writer, first: frame.tick(), stride: 1, predicted: BTreeMap::new(), died: None }
    }

    fn keep(&mut self, inputs: &TickInputs<G::Input, G::Command>) {
        let tick = inputs.tick();
        let slots = || (0..inputs.player_count()).map(PlayerSlot);
        let held: Vec<G::Input> = slots().map(|slot| *inputs.input(slot)).collect();
        self.writer.record_tick(tick, &held, inputs.commands());
        let vacant = slots().filter(|slot| inputs.flags(*slot).disconnected).fold(0, |mask, slot| mask | 1u32 << slot.0);
        self.writer.record_vacant(tick, vacant);
        for signal in inputs.signals() {
            self.writer.record_signal(tick, signal.clone());
        }
    }
}

impl<G: Game> Tape<G> {
    fn reel(&self) -> MutexGuard<'_, Option<Reel<G>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn start(&self, header: ReplayHeader, seat: PlayerSlot, first: &Frame) {
        *self.reel() = Some(Reel::start(header, Some(seat), first));
    }

    /// The rules run with `inputs` until the result is dropped.
    pub(crate) fn run(&self, inputs: &TickInputs<G::Input, G::Command>) -> Running<'_, G> {
        if let Some(reel) = &mut *self.reel() {
            reel.predicted.insert(inputs.tick(), inputs.clone());
        }
        Running { tape: self, tick: inputs.tick() }
    }

    /// A tick will not run again. `frame` is the state after it.
    pub(crate) fn verified(&self, inputs: &TickInputs<G::Input, G::Command>, frame: Option<&Frame>) {
        let mut reel = self.reel();
        let Some(reel) = &mut *reel else { return };
        reel.keep(inputs);
        reel.predicted.remove(&inputs.tick());
        if let Some(frame) = frame {
            reel.writer.record_checksum(frame.tick(), frame.checksum());
            reel.writer.keep_keyframe(frame, reel.first, KEYFRAME_INTERVAL, &mut reel.stride, KEYFRAME_BUDGET);
        }
    }

    /// The server replaced the state by `frame`. The ticks after it are verified again. When the recording does not
    /// reach that tick, the inputs between are unknown, so it starts again there.
    pub(crate) fn corrected(&self, frame: &Frame, checksum: u64) {
        let mut reel = self.reel();
        let Some(reel) = &mut *reel else { return };
        let tick = frame.tick();
        reel.predicted.clear();
        if tick <= reel.first || tick > reel.writer.last_tick() {
            *reel = Reel::start(reel.writer.header().clone(), reel.writer.seat(), frame);
            return;
        }
        reel.writer.truncate_after(tick);
        // The later record of a tick counts.
        reel.writer.record_checksum(tick, checksum);
        reel.writer.record_keyframe(frame);
    }

    /// The recording so far, as `.orrp` bytes; `None` when no tick was verified. When the rules panicked it goes on to
    /// the tick that killed the game, with the inputs that this session expected there, so a replay dies there too.
    pub fn save_replay(&self) -> Option<Vec<u8>> {
        let mut reel = self.reel();
        let reel = reel.as_mut()?;
        if let Some(died) = reel.died.take() {
            for (tick, inputs) in std::mem::take(&mut reel.predicted) {
                if tick <= died {
                    reel.keep(&inputs);
                }
            }
        }
        (reel.writer.last_tick() > reel.first).then(|| reel.writer.to_bytes())
    }
}

/// See [`Tape::run`].
pub(crate) struct Running<'a, G: Game> {
    tape: &'a Tape<G>,
    tick: u64,
}

impl<G: Game> Drop for Running<'_, G> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            if let Some(reel) = &mut *self.tape.reel() {
                reel.died = Some(self.tick);
            }
        }
    }
}
