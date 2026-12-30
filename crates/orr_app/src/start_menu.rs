//! The screen before a game that can be played on one computer or over the network (see [`crate::App::start_menu`]):
//! it does in the window what `--host` and `--connect` do on the command line.
//!
//! There is no game yet, so the menu is not one of [`crate::Screens`]. `app.rs` carries out what the player chose.

use std::net::Ipv6Addr;

use winit::keyboard::KeyCode;

use crate::clicks::{draw_hint, roll, Clicks, Hit};
use crate::input::InputContext;
use crate::overlay::Overlay;
use crate::player_file::PlayerFile;
use crate::screens::{one_line, row_color, Action, ActionMap, Screen, Sizes, SOFT, WHITE};
use crate::typeset::{Align, ScreenRect};

/// The port of a game that the menu opens, and of an address that names none.
pub(crate) const PORT: u16 = 7777;
/// A host name has at most 253 characters; then `:` and the port.
const LONGEST: usize = 259;
const RED: [f32; 4] = [0.95, 0.4, 0.35, 1.0];
const FIRST_LINE: &str = "orrery join 1";
/// The clicks of this menu are not mixed with the ones of [`crate::Screens`], so any screen does.
const SPOTS: Screen = Screen::Title;

/// The words of the menu of [`crate::App::start_menu`]. The defaults are ASCII capitals, like [`crate::Labels`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartWords {
    /// The heading; empty: the title of the window.
    pub heading: String,
    /// Without a network: every local player in this window.
    pub here: String,
    pub host: String,
    pub join: String,
    /// Takes back the seat of the last game that this computer joined; `{address}` is its host.
    pub rejoin: String,
    /// The keys of the list.
    pub hint: String,
    /// The heading of the screen where the player types the address of the host.
    pub address: String,
    pub address_hint: String,
    pub bad_address: String,
    /// Before the reason (in English) why this computer could not host the game, such as a port that is taken.
    pub host_failed: String,
    /// Replaces [`crate::JoinWords::hint`] in a game that was hosted or joined from the menu.
    pub back_hint: String,
}

impl Default for StartWords {
    fn default() -> Self {
        Self {
            heading: String::new(),
            here: "PLAY ON THIS COMPUTER".to_string(),
            host: "HOST A NETWORK GAME".to_string(),
            join: "JOIN A NETWORK GAME".to_string(),
            rejoin: "GO BACK TO {address}".to_string(),
            hint: "UP DOWN: CHOOSE   ENTER: START   ESC: QUIT".to_string(),
            address: "HOST ADDRESS".to_string(),
            address_hint: "SUCH AS 192.168.0.5:7777   ENTER: JOIN   ESC: BACK".to_string(),
            bad_address: "THIS IS NOT AN ADDRESS".to_string(),
            host_failed: "COULD NOT HOST".to_string(),
            back_hint: "ESC: BACK".to_string(),
        }
    }
}

/// What the player chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Here,
    Host,
    /// `token` takes an earlier seat back (0: any free seat).
    Join { address: String, token: u64 },
}

/// The last game this computer joined.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seat {
    address: String,
    token: u64,
}

pub(crate) struct StartMenu {
    words: StartWords,
    map: ActionMap,
    cursor: usize,
    /// The address so far, while the player types it.
    typed: Option<String>,
    /// Why the last choice did not work.
    problem: Option<String>,
    seat: Option<Seat>,
    file: Option<PlayerFile>,
    down: Vec<Action>,
    clicks: Clicks,
}

/// The rows; the one that goes back to a seat follows them.
const HERE: usize = 0;
const HOST: usize = 1;
const JOIN: usize = 2;

const USED: [Action; 4] = [Action::Up, Action::Down, Action::Confirm, Action::Back];

impl StartMenu {
    /// `title` is the heading when the words have none. `file` keeps the last seat between runs.
    pub(crate) fn new(mut words: StartWords, title: &str, file: Option<PlayerFile>) -> Self {
        if words.heading.is_empty() {
            words.heading = title.to_string();
        }
        let seat = file.as_ref().and_then(|file| {
            let read = file.read().and_then(|text| text.map(|text| parse(&text)).transpose());
            read.unwrap_or_else(|e| {
                eprintln!("the last network game is not remembered: {}: {e}", file.path().display());
                None
            })
        });
        Self { words, map: ActionMap::default(), cursor: 0, typed: None, problem: None, seat, file, down: Vec::new(), clicks: Clicks::default() }
    }

    pub(crate) fn back_hint(&self) -> &str {
        &self.words.back_hint
    }

    /// This window got a seat in the game at `address`.
    pub(crate) fn seated(&mut self, address: &str, token: u64) {
        let seat = Seat { address: address.to_string(), token };
        if let Some(file) = &self.file {
            if let Err(e) = file.write(&format!("{FIRST_LINE}\naddress {}\ntoken {}\n", seat.address, seat.token)) {
                eprintln!("the network game is not remembered: {e}");
            }
        }
        self.seat = Some(seat);
    }

    /// What was chosen last did not start.
    pub(crate) fn failed(&mut self, reason: &str) {
        self.problem = Some(if self.cursor == HOST { format!("{}: {reason}", self.words.host_failed) } else { reason.to_string() });
    }

    fn rows(&self) -> Vec<String> {
        let mut rows = vec![self.words.here.clone(), self.words.host.clone(), self.words.join.clone()];
        if let Some(seat) = &self.seat {
            rows.push(self.words.rejoin.replace("{address}", &seat.address));
        }
        rows
    }

    /// The player comes back from a game: the list, and what is still pressed there does nothing here.
    pub(crate) fn reopen(&mut self, input: &InputContext) {
        (self.typed, self.problem) = (None, None);
        self.pressed(input);
    }

    /// Escape: from the address to the list. `false` in the list: there is nothing to go back to.
    pub(crate) fn back(&mut self) -> bool {
        self.problem = None;
        self.typed.take().is_some()
    }

    /// A key that went down or repeats, with the characters it writes.
    pub(crate) fn key(&mut self, code: KeyCode, text: &str) {
        let Some(typed) = &mut self.typed else { return };
        if code == KeyCode::Backspace {
            typed.pop();
            self.problem = None;
            return;
        }
        for c in text.chars().filter(|c| c.is_ascii_alphanumeric() || ".:-_[]".contains(*c)) {
            if typed.len() < LONGEST {
                typed.push(c);
                self.problem = None;
            }
        }
    }

    /// Reads the keys, the pads and the mouse of a frame. Must see every frame, also while a join is under way: a
    /// button that is still down is not a new press.
    fn pressed(&mut self, input: &InputContext) -> (Vec<Action>, Option<Hit>) {
        let down: Vec<Action> = USED.into_iter().filter(|action| self.map.is_down(*action, input)).collect();
        let before = std::mem::replace(&mut self.down, down);
        let typing = self.typed.is_some();
        let fresh = |action: &Action| {
            !before.contains(action)
                // The letters, the space and Backspace belong to the address.
                && (!typing || input.held(KeyCode::Enter) && *action == Action::Confirm || self.map.on_pad(*action, input))
        };
        let mut pressed: Vec<Action> = self.down.iter().copied().filter(fresh).collect();
        let [left, right] = self.clicks.look(input);
        if right {
            pressed.push(Action::Back);
        }
        (pressed, if left { self.clicks.take(SPOTS).map(|(hit, _)| hit) } else { None })
    }

    /// Whether the player wants to leave a join that is under way.
    pub(crate) fn leaves(&mut self, input: &InputContext) -> bool {
        self.pressed(input).0.contains(&Action::Back)
    }

    pub(crate) fn frame(&mut self, input: &InputContext) -> Option<Choice> {
        let rows = self.clicks.wheel(input, self.typed.is_none());
        if let Some(to) = roll(self.cursor, rows, self.rows().len()) {
            self.cursor = to;
        }
        let (mut pressed, hit) = self.pressed(input);
        match hit {
            Some(Hit::Do(action)) => pressed.push(action),
            Some(Hit::Row(at)) => {
                self.cursor = at;
                pressed.push(Action::Confirm);
            }
            _ => {}
        }
        // One press does one thing.
        self.act(*pressed.first()?)
    }

    fn act(&mut self, action: Action) -> Option<Choice> {
        if let Some(typed) = &self.typed {
            match action {
                Action::Back => drop(self.back()),
                Action::Confirm => match with_port(typed) {
                    Some(address) => return self.choose(Choice::Join { address, token: 0 }),
                    None => self.problem = Some(self.words.bad_address.clone()),
                },
                _ => {}
            }
            return None;
        }
        let len = self.rows().len();
        match (action, self.cursor) {
            (Action::Up, at) => self.cursor = (at + len - 1) % len,
            (Action::Down, at) => self.cursor = (at + 1) % len,
            (Action::Confirm, HERE) => return self.choose(Choice::Here),
            (Action::Confirm, HOST) => return self.choose(Choice::Host),
            (Action::Confirm, JOIN) => {
                self.problem = None;
                self.typed = Some(self.seat.as_ref().map(|seat| seat.address.clone()).unwrap_or_default());
            }
            (Action::Confirm, _) => {
                let Seat { address, token } = self.seat.clone()?;
                return self.choose(Choice::Join { address, token });
            }
            _ => {}
        }
        None
    }

    fn choose(&mut self, choice: Choice) -> Option<Choice> {
        self.problem = None;
        Some(choice)
    }

    /// Fills `overlay` with the whole screen.
    pub(crate) fn draw(&mut self, overlay: &mut Overlay) {
        overlay.clear();
        self.clicks.begin(SPOTS);
        let (screen, sizes) = (overlay.screen_rect(), Sizes::of(overlay));
        overlay.panel(screen, [0.05, 0.06, 0.09, 1.0]);
        let area = sizes.area(screen, if screen.h < 600.0 * sizes.scale { 0.1 } else { 0.2 });
        let heading = if self.typed.is_some() { &self.words.address } else { &self.words.heading };
        let [_, used] = overlay.text_box(area, sizes.head, WHITE, heading, Align::Center);
        let mut y = area.y + used + sizes.pitch * 0.5;
        let (hint, does): (&str, &[Action]) = match &self.typed {
            Some(typed) => {
                // Of a long address the end is shown, where the player types.
                let mut shown = format!("{typed}_");
                while overlay.measure(&shown, sizes.row)[0] > area.w && shown.len() > 1 {
                    shown.remove(0);
                }
                overlay.text_box(ScreenRect { y, ..area }, sizes.row, WHITE, &shown, Align::Center);
                y += sizes.pitch;
                (&self.words.address_hint, &[Action::Confirm, Action::Back])
            }
            None => {
                for (at, text) in self.rows().into_iter().enumerate() {
                    let on = at == self.cursor;
                    let hover = self.clicks.add(ScreenRect { y, h: sizes.pitch, ..area }, Hit::Row(at));
                    let line = one_line(overlay, if on { format!("- {text} -") } else { text }, sizes.row, area.w);
                    overlay.text_box(ScreenRect { y, ..area }, sizes.row, row_color(on, hover), &line, Align::Center);
                    y += sizes.pitch;
                }
                (&self.words.hint, &[])
            }
        };
        y += sizes.pitch * 0.3;
        if let Some(problem) = &self.problem {
            y += overlay.text_box(ScreenRect { y, ..area }, sizes.row * 0.8, RED, problem, Align::Center)[1] + sizes.pitch * 0.3;
        }
        // In a small window there is no room for both below the list, and a player who chose a row knows its keys.
        if self.problem.is_none() || self.typed.is_some() {
            draw_hint(overlay, &mut self.clicks, ScreenRect { y, ..area }, sizes.row * 0.8, SOFT, hint, does);
        }
    }
}

/// `text` as `host:port`; `None` when it cannot be an address.
fn with_port(text: &str) -> Option<String> {
    if text.parse::<Ipv6Addr>().is_ok() {
        return Some(format!("[{text}]:{PORT}"));
    }
    let (host, port) = match text.strip_prefix('[') {
        Some(rest) => {
            let (ip, after) = rest.split_once(']')?;
            ip.parse::<Ipv6Addr>().ok()?;
            (format!("[{ip}]"), if after.is_empty() { None } else { Some(after.strip_prefix(':')?) })
        }
        None => {
            let (host, port) = text.split_once(':').map_or((text, None), |(host, port)| (host, Some(port)));
            if host.is_empty() || host.contains(['[', ']']) {
                return None;
            }
            (host.to_string(), port)
        }
    };
    let port = port.map_or(Some(PORT), |port| port.parse().ok().filter(|port| *port != 0))?;
    Some(format!("{host}:{port}"))
}

fn parse(text: &str) -> Result<Seat, String> {
    let mut lines = text.lines();
    if lines.next() != Some(FIRST_LINE) {
        return Err(format!("the file does not start with {FIRST_LINE:?}"));
    }
    let mut value = |name: &str| lines.next().and_then(|line| line.strip_prefix(name)).ok_or_else(|| format!("the line {name:?} is missing"));
    let address = value("address ")?;
    let token = value("token ")?.parse().map_err(|_| "the token is not a number".to_string())?;
    let address = with_port(address).filter(|address| address.len() <= LONGEST).ok_or("the address is not one")?;
    Ok(Seat { address, token })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamepad::{PadButton, PadEvent};
    use crate::player_file::Place;
    use winit::event::MouseButton;

    fn menu(file: Option<PlayerFile>) -> StartMenu {
        StartMenu::new(StartWords::default(), "Together", file)
    }

    /// Presses `key` and lets go of it, as the window does it.
    fn press(menu: &mut StartMenu, input: &mut InputContext, key: KeyCode, text: &str) -> Option<Choice> {
        menu.key(key, text);
        input.set(key, true);
        let choice = menu.frame(input);
        input.ticked();
        input.set(key, false);
        assert_eq!(menu.frame(input), None, "letting go does nothing");
        choice
    }

    fn shown(menu: &mut StartMenu, size: [f32; 2]) -> Overlay {
        let mut overlay = Overlay::default();
        overlay.set_screen_size(size);
        menu.draw(&mut overlay);
        overlay
    }

    fn words(overlay: &Overlay) -> String {
        overlay.texts().iter().map(|item| item.text.as_str()).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn the_keys_choose_a_row_and_a_held_key_acts_once() {
        let (mut menu, mut input) = (menu(None), InputContext::default());
        input.set(KeyCode::Enter, true);
        assert_eq!(menu.frame(&input), Some(Choice::Here));
        assert_eq!(menu.frame(&input), None, "still down");
        input.ticked();
        input.set(KeyCode::Enter, false);
        assert_eq!(menu.frame(&input), None);
        assert_eq!(press(&mut menu, &mut input, KeyCode::ArrowDown, ""), None);
        assert_eq!(press(&mut menu, &mut input, KeyCode::Enter, "\r"), Some(Choice::Host));
        press(&mut menu, &mut input, KeyCode::ArrowUp, "");
        press(&mut menu, &mut input, KeyCode::ArrowUp, "");
        assert_eq!(menu.cursor, 2, "the list goes round, and without an earlier game it has three rows");
    }

    #[test]
    fn an_address_is_typed_and_its_letters_are_not_the_keys_of_the_list() {
        let (mut menu, mut input) = (menu(None), InputContext::default());
        menu.cursor = 2;
        assert_eq!(press(&mut menu, &mut input, KeyCode::Enter, "\r"), None, "opens the address");
        assert_eq!(press(&mut menu, &mut input, KeyCode::Enter, "\r"), None);
        assert!(words(&shown(&mut menu, [900.0, 900.0])).contains("THIS IS NOT AN ADDRESS"), "an empty one");
        for (key, text) in [(KeyCode::KeyW, "w"), (KeyCode::KeyS, "s"), (KeyCode::Space, " "), (KeyCode::KeyX, "ㅌ"), (KeyCode::Period, "."), (KeyCode::KeyA, "ab")] {
            assert_eq!(press(&mut menu, &mut input, key, text), None);
        }
        assert_eq!(press(&mut menu, &mut input, KeyCode::Backspace, "\u{8}"), None);
        let picture = words(&shown(&mut menu, [900.0, 900.0]));
        assert!(picture.contains("ws.a_") && !picture.contains("NOT AN ADDRESS"), "{picture}");
        assert_eq!(press(&mut menu, &mut input, KeyCode::Enter, "\r"), Some(Choice::Join { address: "ws.a:7777".to_string(), token: 0 }));
        assert!(menu.back(), "from the address to the list");
        assert!(!menu.back(), "and from there out of the game");
        assert_eq!(menu.cursor, 2);
    }

    #[test]
    fn an_address_gets_the_port_that_it_does_not_name() {
        let good = [
            ("192.168.0.5", "192.168.0.5:7777"),
            ("192.168.0.5:9000", "192.168.0.5:9000"),
            ("my-pc.local", "my-pc.local:7777"),
            ("::1", "[::1]:7777"),
            ("[fe80::1]", "[fe80::1]:7777"),
            ("[::1]:80", "[::1]:80"),
        ];
        for (text, want) in good {
            assert_eq!(with_port(text).as_deref(), Some(want), "{text}");
        }
        for text in ["", ":7777", "a:", "a:0", "a:70000", "a:b", "a:1:2", "[a]:1", "[::1]x", "a]", "[::1"] {
            assert_eq!(with_port(text), None, "{text}");
        }
    }

    #[test]
    fn a_key_that_ended_the_game_does_not_choose_a_row() {
        let (mut menu, mut input) = (menu(None), InputContext::default());
        menu.typed = Some("a".to_string());
        input.set(KeyCode::Enter, true);
        input.set_mouse(MouseButton::Left, true);
        menu.reopen(&input);
        assert!(!words(&shown(&mut menu, [900.0, 900.0])).contains("a_"), "the list, not the address of the last join");
        input.move_pointer(Some([450.0, 200.0]));
        assert_eq!(menu.frame(&input), None, "still down");
        input.ticked();
        input.set(KeyCode::Enter, false);
        input.set_mouse(MouseButton::Left, false);
        assert_eq!(menu.frame(&input), None);
        input.set(KeyCode::Enter, true);
        assert_eq!(menu.frame(&input), Some(Choice::Here), "a new press");
    }

    #[test]
    fn a_pad_and_the_mouse_work_the_menu_too() {
        let (mut menu, mut input) = (menu(None), InputContext::default());
        let button = |input: &mut InputContext, button, down| input.apply_pad(PadEvent::Button { pad: 0, button, down });
        input.apply_pad(PadEvent::Connected { pad: 0 });
        button(&mut input, PadButton::DPadDown, true);
        assert_eq!(menu.frame(&input), None);
        button(&mut input, PadButton::South, true);
        assert_eq!(menu.frame(&input), Some(Choice::Host));
        assert!(!menu.leaves(&input), "nothing new is down");
        button(&mut input, PadButton::East, true);
        assert!(menu.leaves(&input));

        let mut input = InputContext::default();
        let picture = shown(&mut menu, [900.0, 900.0]);
        let row = picture.texts().iter().find(|item| item.text.contains("JOIN A NETWORK")).unwrap();
        input.move_pointer(Some([450.0, row.pos[1] + 5.0]));
        input.set_mouse(MouseButton::Left, true);
        assert_eq!(menu.frame(&input), None);
        assert!(menu.typed.is_some(), "a click opens the row at once");
        input.set_mouse(MouseButton::Right, true);
        assert_eq!(menu.frame(&input), None);
        assert!(menu.typed.is_none(), "the right button goes back");
    }

    #[test]
    fn the_last_seat_is_kept_for_the_next_run_and_a_damaged_file_is_not_used() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("join.txt");
        let file = || PlayerFile::locate(Place::File(path.clone()), "join.txt", "last network game").unwrap();
        menu(file()).seated("10.0.0.2:7777", u64::MAX);
        let (mut next, mut input) = (menu(file()), InputContext::default());
        assert!(words(&shown(&mut next, [900.0, 900.0])).contains("GO BACK TO 10.0.0.2:7777"));
        next.cursor = 3;
        assert_eq!(press(&mut next, &mut input, KeyCode::Enter, "\r"), Some(Choice::Join { address: "10.0.0.2:7777".to_string(), token: u64::MAX }));
        next.cursor = 2;
        press(&mut next, &mut input, KeyCode::Enter, "\r");
        assert_eq!(press(&mut next, &mut input, KeyCode::Enter, "\r"), Some(Choice::Join { address: "10.0.0.2:7777".to_string(), token: 0 }), "a new seat at the same host");
        for damaged in ["", "orrery join 1\naddress a b:0\ntoken 1\n", "orrery join 1\naddress a:1\n", "orrery join 1\naddress a:1\ntoken x\n"] {
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(menu(file()).seat, None, "{damaged:?}");
        }
    }

    #[test]
    fn every_screen_stays_inside_a_small_window() {
        let mut menu = menu(None);
        menu.seat = Some(Seat { address: format!("{}:7777", "a".repeat(200)), token: 1 });
        menu.cursor = HOST;
        menu.failed("listen on 0.0.0.0:7777: Address already in use (os error 98)");
        for typed in [None, Some("b".repeat(LONGEST))] {
            menu.typed = typed;
            let overlay = shown(&mut menu, [640.0, 360.0]);
            for item in overlay.texts() {
                let [w, h] = overlay.measure(&item.text, item.size);
                assert!(item.pos[0] >= 0.0 && item.pos[0] + w <= 640.0 && item.pos[1] + h <= 360.0, "{item:?}");
            }
        }
    }
}
