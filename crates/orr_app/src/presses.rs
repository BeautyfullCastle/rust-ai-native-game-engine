//! What is held down on one device, for a game that looks only once per frame.

#[derive(Clone, Copy, Debug)]
struct Press<T> {
    what: T,
    /// No tick could see this press yet.
    fresh: bool,
    /// It was let go while `fresh`: it stays down until a tick could see it.
    released: bool,
}

/// The keys or buttons that are down, in the order they went down. A press that is shorter than a frame or a
/// tick stays down until a tick could see it.
#[derive(Clone, Debug)]
pub(crate) struct Presses<T>(Vec<Press<T>>);

impl<T> Default for Presses<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Copy + PartialEq> Presses<T> {
    pub fn held(&self, what: T) -> bool {
        self.iter().any(|held| held == what)
    }

    pub fn iter(&self) -> impl Iterator<Item = T> + '_ {
        self.0.iter().map(|p| p.what)
    }

    pub fn set(&mut self, what: T, down: bool) {
        let at = self.0.iter().position(|p| p.what == what);
        match (down, at) {
            (true, None) => self.0.push(Press { what, fresh: true, released: false }),
            (true, Some(i)) => self.0[i].released = false,
            (false, Some(i)) if self.0[i].fresh => self.0[i].released = true,
            (false, Some(i)) => drop(self.0.remove(i)),
            (false, None) => {}
        }
    }

    /// A tick ran with the presses so far: the ones that were already let go end now.
    pub fn ticked(&mut self) {
        self.0.retain(|p| !p.released);
        self.0.iter_mut().for_each(|p| p.fresh = false);
    }

    pub fn hide(&mut self, hidden: &[T]) {
        self.0.retain(|p| !hidden.contains(&p.what));
    }

    /// Everything that is down replaced by what `to` makes of it (`None`: up).
    pub fn map<U>(&self, to: impl Fn(T) -> Option<U>) -> Presses<U> {
        Presses(self.0.iter().filter_map(|p| Some(Press { what: to(p.what)?, fresh: p.fresh, released: p.released })).collect())
    }

    /// These presses and then the ones of `other`. Nothing may be in both.
    pub fn and(mut self, other: Self) -> Self {
        self.0.extend(other.0);
        self
    }

    /// Lets go of everything at once, also of what no tick saw.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_shorter_than_a_tick_lasts_until_one_tick_saw_it() {
        let mut presses = Presses::default();
        presses.set('a', true);
        presses.set('a', false);
        assert!(presses.held('a'), "no tick ran yet");
        presses.ticked();
        assert!(!presses.held('a'));

        // A press that a tick saw ends at once.
        presses.set('b', true);
        presses.ticked();
        assert!(presses.held('b'), "still down");
        presses.set('b', false);
        assert!(!presses.held('b'));
    }

    #[test]
    fn a_second_press_before_the_tick_keeps_it_down() {
        let mut presses = Presses::default();
        for down in [true, false, true] {
            presses.set('a', down);
        }
        presses.ticked();
        assert!(presses.held('a'));
        assert_eq!(presses.iter().count(), 1);
    }
}
