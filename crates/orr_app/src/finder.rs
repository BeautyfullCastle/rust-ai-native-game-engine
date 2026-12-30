//! Finds the games that the computers of the local network host, so that a player need not type an address: the menu
//! of [`crate::App::start_menu`] asks, and every relay server of `net.rs` answers.
//!
//! One question and one answer, both UDP. The question goes to [`PORT`] of every computer of the network (a broadcast)
//! and of this one. A server answers on the port number of its game, so the sender of the answer is the address to
//! join, and nothing in the packet has to be believed. An answer is not longer than the question: a forged sender
//! gets no more than was sent. A game with another build or level, or without a free seat, does not answer.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use crate::start_menu::PORT;

const QUESTION: &[u8; 8] = b"orrfind1";
const ANSWER: &[u8; 8] = b"orrhere1";
/// The word, and two numbers.
const LEN: usize = 24;
/// Between two questions.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// A game that did not answer for so long is gone.
const FORGET: Duration = Duration::from_millis(3500);
/// Between two looks of a server at its questions, in microseconds of the server clock.
const ANSWER_EVERY: u64 = 50_000;
/// Packets that are read in one go.
const BATCH: usize = 32;
/// More games than a list shows; a network that answers more is not a home.
const MOST: usize = 32;

fn packet(word: &[u8; 8], first: u64, second: u64) -> [u8; LEN] {
    let mut bytes = [0; LEN];
    bytes[..8].copy_from_slice(word);
    bytes[8..16].copy_from_slice(&first.to_le_bytes());
    bytes[16..].copy_from_slice(&second.to_le_bytes());
    bytes
}

fn read(word: &[u8; 8], bytes: &[u8]) -> Option<(u64, u64)> {
    let bytes: &[u8; LEN] = bytes.try_into().ok()?;
    let number = |at: usize| u64::from_le_bytes(std::array::from_fn(|i| bytes[at + i]));
    (bytes[..8] == word[..]).then(|| (number(8), number(16)))
}

/// Calls `each` for the packets that wait, at most [`BATCH`].
fn receive(socket: &UdpSocket, mut each: impl FnMut(&[u8], SocketAddr)) {
    // One byte more than a packet of ours: a longer one is cut and still has the wrong length.
    let mut buffer = [0; LEN + 1];
    for _ in 0..BATCH {
        match socket.recv_from(&mut buffer) {
            Ok((len, from)) => each(&buffer[..len], from),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return,
            // Windows says here that an earlier packet found nobody, or that this one is too long.
            Err(_) => {}
        }
    }
}

/// The side of the host.
pub(crate) struct Beacon {
    socket: UdpSocket,
    game: u64,
    /// The same on every network of this computer, so that its game is listed once.
    id: u64,
    next: u64,
}

impl Beacon {
    /// `at`: where the game listens (TCP). `game`: the build hash of its room.
    pub(crate) fn start(at: SocketAddr, game: u64) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(at)?;
        socket.set_nonblocking(true)?;
        Ok(Self { socket, game, id: RandomState::new().hash_one(at), next: 0 })
    }

    #[cfg(test)]
    pub(crate) fn at(&self) -> SocketAddr {
        self.socket.local_addr().unwrap()
    }

    /// `free`: whether a new player gets a seat. Called for every step of the server.
    pub(crate) fn answer(&mut self, now_us: u64, free: impl FnOnce() -> bool) {
        if now_us < self.next {
            return;
        }
        self.next = now_us + ANSWER_EVERY;
        let free = free();
        receive(&self.socket, |bytes, from| {
            if let Some((_, nonce)) = read(QUESTION, bytes).filter(|(game, _)| free && *game == self.game) {
                // An answer that is lost is asked for again.
                let _ = self.socket.send_to(&packet(ANSWER, nonce, self.id), from);
            }
        });
    }
}

/// A game in the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub id: u64,
    pub address: SocketAddr,
    seen: Instant,
}

/// The side of the player who looks for a game.
pub(crate) struct Finder {
    socket: UdpSocket,
    to: Vec<SocketAddr>,
    question: [u8; LEN],
    nonce: u64,
    asked: Option<Instant>,
    found: Vec<Found>,
}

impl Finder {
    /// Looks for the games with the build hash `game` in the local network and on this computer.
    pub(crate) fn start(game: u64) -> std::io::Result<Self> {
        Self::asking(game, [Ipv4Addr::BROADCAST, Ipv4Addr::LOCALHOST].map(|ip| (ip, PORT).into()).to_vec())
    }

    pub(crate) fn asking(game: u64, to: Vec<SocketAddr>) -> std::io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.set_broadcast(true)?;
        socket.set_nonblocking(true)?;
        let nonce = RandomState::new().hash_one(game);
        Ok(Self { socket, to, question: packet(QUESTION, game, nonce), nonce, asked: None, found: Vec::new() })
    }

    /// Asks again when it is time, and takes the answers. Does not wait.
    pub(crate) fn poll(&mut self, now: Instant) {
        if self.asked.is_none_or(|asked| now - asked >= ASK_EVERY) {
            self.asked = Some(now);
            for to in &self.to {
                // Without a network the broadcast fails, and this computer still answers.
                let _ = self.socket.send_to(&self.question, to);
            }
        }
        let (nonce, found) = (self.nonce, &mut self.found);
        let mut room = MOST - found.len();
        receive(&self.socket, |bytes, address| {
            let Some((_, id)) = read(ANSWER, bytes).filter(|(echo, _)| *echo == nonce) else { return };
            match found.iter_mut().find(|game| game.id == id) {
                Some(game) => {
                    game.seen = now;
                    // The address that the window of the host shows, not the one that only this computer knows.
                    if game.address.ip().is_loopback() {
                        game.address = address;
                    }
                }
                None if room > 0 => {
                    room -= 1;
                    found.push(Found { id, address, seen: now });
                }
                None => {}
            }
        });
        self.found.retain(|game| now - game.seen < FORGET);
    }

    /// In the order in which they were found.
    pub(crate) fn found(&self) -> &[Found] {
        &self.found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beacon(game: u64) -> (Beacon, SocketAddr) {
        let beacon = Beacon::start("127.0.0.1:0".parse().unwrap(), game).unwrap();
        let at = beacon.at();
        (beacon, at)
    }

    /// Lets both sides talk until `done`, or for a moment when it never is.
    fn talk(finder: &mut Finder, beacons: &mut [(&mut Beacon, bool)], done: impl Fn(&Finder) -> bool) -> bool {
        for _ in 0..100 {
            finder.poll(Instant::now());
            for (beacon, free) in beacons.iter_mut() {
                beacon.next = 0;
                beacon.answer(0, || *free);
            }
            if done(finder) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        false
    }

    #[test]
    fn only_games_of_the_same_build_with_a_free_seat_are_found() {
        let ((mut same, at), (mut other, at_other), (mut full, at_full)) = (beacon(5), beacon(6), beacon(5));
        let mut finder = Finder::asking(5, vec![at_other, at_full, at]).unwrap();
        let mut all = [(&mut same, true), (&mut other, true), (&mut full, false)];
        assert!(talk(&mut finder, &mut all, |finder| !finder.found().is_empty()));
        assert!(!talk(&mut finder, &mut all, |finder| finder.found().len() > 1));
        assert_eq!(finder.found()[0].address, at);
        // The host closed the game.
        let later = Instant::now() + FORGET;
        finder.to.clear();
        finder.poll(later);
        assert!(finder.found().is_empty());
    }

    #[test]
    fn packets_that_are_no_answer_to_this_question_are_ignored() {
        let mut finder = Finder::asking(5, Vec::new()).unwrap();
        let to = SocketAddr::from((Ipv4Addr::LOCALHOST, finder.socket.local_addr().unwrap().port()));
        let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
        let good = packet(ANSWER, finder.nonce, 1);
        let long = [&good[..], &[0; 40]].concat();
        for bytes in [&packet(ANSWER, finder.nonce ^ 1, 1)[..], &packet(QUESTION, finder.nonce, 1), &good[..LEN - 1], &long, &[]] {
            stranger.send_to(bytes, to).unwrap();
        }
        assert!(!talk(&mut finder, &mut [], |finder| !finder.found().is_empty()));
        // The same game on two networks of its computer, and a flood of others.
        for id in [1, 1].into_iter().chain(2..60) {
            stranger.send_to(&packet(ANSWER, finder.nonce, id), to).unwrap();
        }
        assert!(talk(&mut finder, &mut [], |finder| finder.found().len() == MOST));
        assert_eq!(finder.found().iter().filter(|game| game.id == 1).count(), 1);
    }
}
