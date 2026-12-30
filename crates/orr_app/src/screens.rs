//! Game screens on top of the overlay: title, pause, win, lose and restart.
//!
//! [`Screens`] is a small state machine plus the text of each screen:
//!
//! ```text
//! Title --Confirm--> Playing <--Pause/Confirm--> Paused --Restart--> Playing (new round)
//!                       |
//!                       +--win()--> Win  --Confirm/Restart--> Playing (new round)
//!                       +--lose()-> Lose --Confirm/Restart--> Playing (new round)
//! ```
//!
//! Input actions (`Confirm`, `Pause`, `Restart`) come from keys and pad buttons ([`ActionMap`]),
//! one step per press. The game wires three things:
//!
//! 1. **Input.** Its `.input(..)` closure calls [`Screens::input`] with the function that reads
//!    the keys. While any screen but `Playing` is shown, `input` returns `Input::default()` (the
//!    neutral input) and never calls that function. The key that closed a menu stays hidden from
//!    the game until it is let go, so a menu press never reaches the game as a move. The
//!    simulation only sees `Input` values, so this is deterministic: the same inputs make the
//!    same checksum, whatever menus the window showed. The simulation keeps ticking while a
//!    screen is shown, unless the game stops it: `App::pause_when(move || screens.is_paused())`.
//! 2. **Result.** A view reads the game (an event, the verified frame) and calls
//!    [`Screens::win`] or [`Screens::lose`].
//! 3. **Restart.** The short way is `if screens.take_restart() { ctx.restart_game(); }` in a view: the
//!    app starts the game over from its first frame, with the same random numbers (offline runs only, see
//!    [`ViewContext::restart_game`]). The other way is a command to the simulation, which also works in a
//!    networked game. The game defines a `Command` that resets its frame (despawn, reset scores), and a view sends it
//!    when [`Screens::take_restart`] says `true`. The reset is part of the recorded game, so
//!    a replay and a networked match restart the same way. It keeps the random generator
//!    of the frame running, so a new round deals new random numbers from the same seed.
//!
//! A load of a save is not a new round: from any screen, [`Screens::resume`] goes to `Playing` and
//! drops a pending new round. A game calls it from `SceneView::on_load`.
//!
//! **Save slots.** [`Screens::with_saves`] adds a menu to save, load and erase slots: `S` and `L` on
//! the pause screen, `L` on the title and the end screens. The view calls [`Screens::serve_saves`]
//! before [`Screens::draw`], because only a view reaches the files. A run without save slots (a
//! networked one) never shows the menu or its hints.
//!
//! **Sound.** [`Screens::with_sound`] adds a screen with the volumes, opened with `V` from every screen
//! but the game itself. The view calls [`Screens::serve_sound`] before [`Screens::draw`].
//!
//! **Keys.** [`Screens::with_keys`] adds a screen where the player gives other keys, mouse buttons and pad buttons to the actions of the
//! game, opened with `C` from every screen but the game itself. The input function of the game does not
//! change: [`Screens::input`] shows it the chosen key as the one it was written with.
//!
//! **Graphics.** [`Screens::with_graphics`] adds a screen with full screen and vertical sync on or off, a frame limit and,
//! in a 3D game, the quality of the pictures, opened with `G` from every screen but the game itself. The view calls [`Screens::serve_graphics`]
//! before [`Screens::draw`].
//!
//! **Start menu.** [`Screens::with_start_menu`] adds a way back to the menu of [`crate::App::start_menu`] to every screen but the
//! game itself: the left trigger of a pad, or a click on its hint. The view calls [`Screens::serve_start_menu`] before
//! [`Screens::draw`]. Escape goes there from the game too, without the screens.
//!
//! **Mouse.** A left click does what the words under the pointer say. The hints are the buttons: two or more
//! spaces divide a hint into parts, and its **last** parts are, in this order,
//!
//! | hint | parts |
//! |---|---|
//! | [`Labels::title_hint`], [`Labels::end_hint`] | start or play again |
//! | [`Labels::paused_hint`] | resume, restart |
//! | [`SaveWords::save_hint`] | open the list that saves, open the one that loads |
//! | [`SaveWords::load_hint`], [`SoundWords::open_hint`], [`KeyWords::open_hint`], [`GraphicsWords::open_hint`] | open that screen |
//! | the hint of [`Screens::with_start_menu`] | go to the start menu |
//! | [`SaveWords::menu_hint`], [`KeyWords::menu_hint`] | Enter, X, back |
//! | [`SoundWords::menu_hint`] | Enter, back |
//! | [`GraphicsWords::menu_hint`] | back |
//!
//! A hint with fewer parts or with a line break is only text. In a list, a click on a row moves the cursor to
//! it and a click on the row with the cursor is Enter. A click on the bar of a volume sets it, and the bar follows the
//! mouse until the button is let go. The right button goes back in a list, and the wheel moves the cursor of one. The game never sees these clicks. While a row of
//! a key screen with a [`KeyRow::mouse`] waits, every click is its answer, except a left one on the hint.
//!
//! The words are centered on the window and wrap to its width. They are drawn with the overlay
//! font: any text the font has glyphs for (Korean with the default system font). Without a font
//! the 5x7 bitmap font draws ASCII capitals, digits and a few signs. In a large window they grow with
//! it (see [`Overlay::ui_scale`]).

use std::cell::RefCell;
use std::rc::Rc;

use orr_sim::Game;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::clicks::{draw_hint, Clicks, Hit, HOVER};
use crate::gamepad::{PadAxis, PadButton, MAX_PADS, PRESS};
use crate::graphics_menu::{GraphicsMenu, GraphicsWords};
use crate::input::InputContext;
use crate::key_menu::{Bind, KeyMenu, KeyRow, KeyWords, ScreenKeys};
use crate::mouse_menu::{MouseMenu, MouseWords};
use crate::overlay::Overlay;
use crate::player_file::Place;
use crate::save::SaveError;
use crate::save_menu::{Mode, Request, SaveMenu, SaveWords};
use crate::sound_menu::{SoundMenu, SoundRow, SoundWords};
use crate::typeset::{Align, ScreenRect};
use crate::views::ViewContext;

/// Which screen is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Title,
    /// No screen: the game takes input.
    Playing,
    Paused,
    Win,
    Lose,
    /// The list of slots to save into (see [`Screens::with_saves`]).
    Save,
    /// The list of saves to load.
    Load,
    /// The volumes (see [`Screens::with_sound`]).
    Sound,
    /// The keys of the game (see [`Screens::with_keys`]).
    Keys,
    /// The speed of the mouse (see [`Screens::with_mouse`]).
    Mouse,
    /// Full screen, vertical sync, the frame limit and the quality of the pictures (see [`Screens::with_graphics`]).
    Graphics,
}

/// What a player asks of the screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Start, resume, or play again.
    Confirm,
    /// Pause or resume.
    Pause,
    /// A new round, from the pause screen or after the end.
    Restart,
    /// Open the list of slots to save into, from the pause screen.
    Save,
    /// Open the list of saves to load, from any screen but the game itself.
    Load,
    /// Move up in a list.
    Up,
    /// Move down in a list.
    Down,
    /// Erase the save under the cursor of a list.
    Erase,
    /// Leave a list.
    Back,
    /// Open the volumes, from any screen but the game itself.
    Sound,
    /// Turn a volume, the speed of the mouse or the quality of the pictures down.
    Left,
    /// Turn a volume, the speed of the mouse or the quality of the pictures up.
    Right,
    /// Open the keys of the game, from any screen but the game itself.
    Keys,
    /// Open the speed of the mouse, from any screen but the game itself.
    Mouse,
    /// Open the graphics screen, from any screen but the game itself.
    Graphics,
    /// Leave the game for the menu of [`crate::App::start_menu`], from any screen but the game itself.
    StartMenu,
}

const ACTIONS: [Action; 16] = [
    Action::Confirm,
    Action::Pause,
    Action::Restart,
    Action::Save,
    Action::Load,
    Action::Up,
    Action::Down,
    Action::Erase,
    Action::Back,
    Action::Sound,
    Action::Left,
    Action::Right,
    Action::Keys,
    Action::Mouse,
    Action::Graphics,
    Action::StartMenu,
];

impl Action {
    fn index(self) -> usize {
        self as usize
    }
}

/// The keys and pad buttons of each [`Action`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionMap {
    pub confirm_keys: Vec<KeyCode>,
    pub pause_keys: Vec<KeyCode>,
    pub restart_keys: Vec<KeyCode>,
    pub confirm_buttons: Vec<PadButton>,
    pub pause_buttons: Vec<PadButton>,
    pub restart_buttons: Vec<PadButton>,
    pub save_keys: Vec<KeyCode>,
    pub load_keys: Vec<KeyCode>,
    pub up_keys: Vec<KeyCode>,
    pub down_keys: Vec<KeyCode>,
    pub erase_keys: Vec<KeyCode>,
    pub back_keys: Vec<KeyCode>,
    pub save_buttons: Vec<PadButton>,
    pub load_buttons: Vec<PadButton>,
    /// The left stick of a pad moves in a list too.
    pub up_buttons: Vec<PadButton>,
    pub down_buttons: Vec<PadButton>,
    pub erase_buttons: Vec<PadButton>,
    pub back_buttons: Vec<PadButton>,
    pub sound_keys: Vec<KeyCode>,
    pub left_keys: Vec<KeyCode>,
    pub right_keys: Vec<KeyCode>,
    pub sound_buttons: Vec<PadButton>,
    /// The left stick of a pad turns a volume too.
    pub left_buttons: Vec<PadButton>,
    pub right_buttons: Vec<PadButton>,
    pub keys_keys: Vec<KeyCode>,
    pub keys_buttons: Vec<PadButton>,
    /// Open the mouse screen.
    pub mouse_screen_keys: Vec<KeyCode>,
    pub mouse_screen_buttons: Vec<PadButton>,
    pub graphics_keys: Vec<KeyCode>,
    pub graphics_buttons: Vec<PadButton>,
    /// Escape goes to the start menu without a key here.
    pub start_menu_keys: Vec<KeyCode>,
    pub start_menu_buttons: Vec<PadButton>,
}

impl Default for ActionMap {
    /// Enter and Space or the south button confirm; P or Start pauses; R or Select restarts.
    /// S or the west button opens the list that saves, L or the north button the one that loads. In
    /// a list: the arrow keys, W and S, the D-pad or the left stick move; X, Delete or the west
    /// button erase; Backspace or the east button go back. V or the right bumper opens the volumes, where
    /// the left and right arrow keys, A and D, the D-pad or the left stick turn one down and up.
    /// C or the left bumper opens the keys of the game. M or the right stick, pressed in, opens the speed of the mouse.
    /// G or the left stick, pressed in, opens the graphics screen. The left trigger goes to the start menu. A key may serve two actions that belong to different
    /// screens: one press does one of them.
    fn default() -> Self {
        Self {
            confirm_keys: vec![KeyCode::Enter, KeyCode::Space],
            pause_keys: vec![KeyCode::KeyP],
            restart_keys: vec![KeyCode::KeyR],
            confirm_buttons: vec![PadButton::South],
            pause_buttons: vec![PadButton::Start],
            restart_buttons: vec![PadButton::Select],
            save_keys: vec![KeyCode::KeyS],
            load_keys: vec![KeyCode::KeyL],
            up_keys: vec![KeyCode::ArrowUp, KeyCode::KeyW],
            down_keys: vec![KeyCode::ArrowDown, KeyCode::KeyS],
            erase_keys: vec![KeyCode::KeyX, KeyCode::Delete],
            back_keys: vec![KeyCode::Backspace],
            save_buttons: vec![PadButton::West],
            load_buttons: vec![PadButton::North],
            up_buttons: vec![PadButton::DPadUp],
            down_buttons: vec![PadButton::DPadDown],
            erase_buttons: vec![PadButton::West],
            back_buttons: vec![PadButton::East],
            sound_keys: vec![KeyCode::KeyV],
            left_keys: vec![KeyCode::ArrowLeft, KeyCode::KeyA],
            right_keys: vec![KeyCode::ArrowRight, KeyCode::KeyD],
            sound_buttons: vec![PadButton::RightBumper],
            left_buttons: vec![PadButton::DPadLeft],
            right_buttons: vec![PadButton::DPadRight],
            keys_keys: vec![KeyCode::KeyC],
            keys_buttons: vec![PadButton::LeftBumper],
            mouse_screen_keys: vec![KeyCode::KeyM],
            mouse_screen_buttons: vec![PadButton::RightStick],
            graphics_keys: vec![KeyCode::KeyG],
            graphics_buttons: vec![PadButton::LeftStick],
            start_menu_keys: Vec::new(),
            start_menu_buttons: vec![PadButton::LeftTrigger],
        }
    }
}

impl ActionMap {
    fn keys(&self, action: Action) -> &[KeyCode] {
        match action {
            Action::Confirm => &self.confirm_keys,
            Action::Pause => &self.pause_keys,
            Action::Restart => &self.restart_keys,
            Action::Save => &self.save_keys,
            Action::Load => &self.load_keys,
            Action::Up => &self.up_keys,
            Action::Down => &self.down_keys,
            Action::Erase => &self.erase_keys,
            Action::Back => &self.back_keys,
            Action::Sound => &self.sound_keys,
            Action::Left => &self.left_keys,
            Action::Right => &self.right_keys,
            Action::Keys => &self.keys_keys,
            Action::Mouse => &self.mouse_screen_keys,
            Action::Graphics => &self.graphics_keys,
            Action::StartMenu => &self.start_menu_keys,
        }
    }

    fn buttons(&self, action: Action) -> &[PadButton] {
        match action {
            Action::Confirm => &self.confirm_buttons,
            Action::Pause => &self.pause_buttons,
            Action::Restart => &self.restart_buttons,
            Action::Save => &self.save_buttons,
            Action::Load => &self.load_buttons,
            Action::Up => &self.up_buttons,
            Action::Down => &self.down_buttons,
            Action::Erase => &self.erase_buttons,
            Action::Back => &self.back_buttons,
            Action::Sound => &self.sound_buttons,
            Action::Left => &self.left_buttons,
            Action::Right => &self.right_buttons,
            Action::Keys => &self.keys_buttons,
            Action::Mouse => &self.mouse_screen_buttons,
            Action::Graphics => &self.graphics_buttons,
            Action::StartMenu => &self.start_menu_buttons,
        }
    }

    /// What the key screen has to know of these keys. Without a graphics screen its key is free, so that a
    /// player who pauses with it since an older build keeps it.
    fn screen_keys(&self, written_pause: &[KeyCode], graphics: bool) -> ScreenKeys {
        let others = ACTIONS.into_iter().filter(|action| !matches!(action, Action::Pause | Action::Back) && (graphics || *action != Action::Graphics));
        let others = others.flat_map(|action| self.keys(action)).copied().collect();
        ScreenKeys { back: self.back_keys.clone(), pause: written_pause.to_vec(), others }
    }

    pub(crate) fn is_down(&self, action: Action, input: &InputContext) -> bool {
        input.any_held(self.keys(action)) || self.on_pad(action, input)
    }

    pub(crate) fn on_pad(&self, action: Action, input: &InputContext) -> bool {
        self.buttons(action).iter().any(|b| input.any_pad_button(*b)) || Self::stick_is(action, input)
    }

    /// The left stick of any pad as the four directions of a list.
    fn stick_is(action: Action, input: &InputContext) -> bool {
        let (axis, want) = match action {
            Action::Up => (PadAxis::LeftY, 1.0),
            Action::Down => (PadAxis::LeftY, -1.0),
            Action::Left => (PadAxis::LeftX, -1.0),
            Action::Right => (PadAxis::LeftX, 1.0),
            _ => return false,
        };
        (0..MAX_PADS as u8).any(|pad| input.pad_axis(pad, axis) * want >= PRESS)
    }
}

/// The words of the screens. The defaults are ASCII capitals, so they also work with the 5x7
/// bitmap font; with a font any text works (see the overlay font).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels {
    pub title: String,
    pub title_hint: String,
    pub paused: String,
    /// `{pause}` stands for the name of the key that pauses (see [`KeyRow::pause`]).
    pub paused_hint: String,
    pub win: String,
    pub lose: String,
    pub end_hint: String,
}

impl Default for Labels {
    fn default() -> Self {
        Self {
            title: "ORRERY".to_string(),
            title_hint: "ENTER OR A: START".to_string(),
            paused: "PAUSED".to_string(),
            paused_hint: "{pause}: RESUME   R: RESTART".to_string(),
            win: "YOU WIN".to_string(),
            lose: "GAME OVER".to_string(),
            end_hint: "ENTER OR R: PLAY AGAIN".to_string(),
        }
    }
}

/// The way back to the start menu.
#[derive(Debug)]
struct WayBack {
    hint: String,
    /// The game was chosen in a start menu, and a view serves this.
    enabled: bool,
    asked: bool,
}

/// The state machine without keys, text or sharing.
#[derive(Debug)]
struct Machine {
    screen: Screen,
    restart: bool,
    /// The screen that a list of saves, the volumes, the keys, the mouse or the graphics go back to.
    from: Screen,
    saves: Option<SaveMenu>,
    sound: Option<SoundMenu>,
    keys: Option<KeyMenu>,
    mouse: Option<MouseMenu>,
    graphics: Option<GraphicsMenu>,
    start_menu: Option<WayBack>,
}

impl Machine {
    /// `hint` with the name of the key that pauses in place of `{pause}`.
    fn with_pause_name(&self, hint: &str, written: &[KeyCode]) -> String {
        let name = written.first().map_or_else(String::new, |key| match &self.keys {
            Some(menu) => menu.name_for(Bind::Key(*key)),
            None => crate::key_menu::key_label(*key),
        });
        hint.replace("{pause}", &name)
    }

    /// The list that is shown.
    fn list(&mut self) -> Option<(Mode, &mut SaveMenu)> {
        let mode = match self.screen {
            Screen::Save => Mode::Save,
            Screen::Load => Mode::Load,
            _ => return None,
        };
        self.saves.as_mut().map(|menu| (mode, menu))
    }

    /// Opens a list of saves, when this run has saves.
    fn open(&mut self, list: Screen) -> bool {
        let Some(menu) = self.saves.as_mut().filter(|menu| menu.enabled) else { return false };
        menu.open();
        self.from = self.screen;
        self.screen = list;
        true
    }

    /// Opens the volumes, when a view serves them.
    fn open_sound(&mut self) -> bool {
        let Some(menu) = self.sound.as_mut().filter(|menu| menu.enabled()) else { return false };
        menu.open();
        self.from = self.screen;
        self.screen = Screen::Sound;
        true
    }

    /// Opens the keys, when the game has rows for them.
    fn open_keys(&mut self) -> bool {
        let Some(menu) = self.keys.as_mut().filter(|menu| menu.enabled()) else { return false };
        menu.open();
        self.from = self.screen;
        self.screen = Screen::Keys;
        true
    }

    /// Opens the speed of the mouse, when the game asked for the screen.
    fn open_mouse(&mut self) -> bool {
        let Some(menu) = &mut self.mouse else { return false };
        menu.open();
        self.from = self.screen;
        self.screen = Screen::Mouse;
        true
    }

    /// Opens the graphics screen, when a view serves it.
    fn open_graphics(&mut self) -> bool {
        let Some(menu) = self.graphics.as_mut().filter(|menu| menu.enabled()) else { return false };
        menu.open();
        self.from = self.screen;
        self.screen = Screen::Graphics;
        true
    }

    /// Asks for the start menu, when this game was chosen there. The screen stays until the game is over.
    fn ask_start_menu(&mut self) -> bool {
        let Some(back) = self.start_menu.as_mut().filter(|back| back.enabled) else { return false };
        back.asked = true;
        true
    }

    /// The pause screen, or a screen that goes back to it.
    fn paused(&self) -> bool {
        match self.screen {
            Screen::Paused => true,
            Screen::Save | Screen::Load | Screen::Sound | Screen::Keys | Screen::Mouse | Screen::Graphics => self.from == Screen::Paused,
            Screen::Title | Screen::Playing | Screen::Win | Screen::Lose => false,
        }
    }

    /// The key screen, while a row of it waits for a new key.
    fn asking(&mut self) -> Option<&mut KeyMenu> {
        self.keys.as_mut().filter(|menu| self.screen == Screen::Keys && menu.asking())
    }

    /// `true` when the action did something.
    fn act(&mut self, action: Action) -> bool {
        if self.screen == Screen::Keys {
            let Some(menu) = &mut self.keys else { return false };
            if !matches!(action, Action::Back | Action::Pause) {
                return menu.act(action);
            }
            // The question for a key is taken back before the screen closes.
            if !menu.cancel() {
                self.screen = self.from;
            }
            return true;
        }
        if matches!(self.screen, Screen::Sound | Screen::Mouse | Screen::Graphics) {
            if matches!(action, Action::Back | Action::Pause) {
                self.screen = self.from;
                return true;
            }
            return match self.screen {
                Screen::Sound => self.sound.as_mut().is_some_and(|menu| menu.act(action)),
                Screen::Graphics => self.graphics.as_mut().is_some_and(|menu| menu.act(action)),
                _ => self.mouse.as_mut().is_some_and(|menu| menu.act(action)),
            };
        }
        if let Some((mode, menu)) = self.list() {
            if !matches!(action, Action::Back | Action::Pause) {
                return menu.act(mode, action);
            }
            // The first press of an overwrite or an erase is taken back before the list closes.
            if !menu.disarm() {
                self.screen = self.from;
            }
            return true;
        }
        match (self.screen, action) {
            (Screen::Paused, Action::Save) => return self.open(Screen::Save),
            (Screen::Title | Screen::Paused | Screen::Win | Screen::Lose, Action::Load) => return self.open(Screen::Load),
            (Screen::Title | Screen::Paused | Screen::Win | Screen::Lose, Action::Sound) => return self.open_sound(),
            (Screen::Title | Screen::Paused | Screen::Win | Screen::Lose, Action::Keys) => return self.open_keys(),
            (Screen::Title | Screen::Paused | Screen::Win | Screen::Lose, Action::Mouse) => return self.open_mouse(),
            (Screen::Title | Screen::Paused | Screen::Win | Screen::Lose, Action::Graphics) => return self.open_graphics(),
            (Screen::Title | Screen::Paused | Screen::Win | Screen::Lose, Action::StartMenu) => return self.ask_start_menu(),
            _ => {}
        }
        let (next, restart) = match (self.screen, action) {
            (Screen::Title, Action::Confirm) => (Screen::Playing, true),
            (Screen::Playing, Action::Pause) => (Screen::Paused, false),
            (Screen::Paused, Action::Pause | Action::Confirm) => (Screen::Playing, false),
            (Screen::Paused, Action::Restart) => (Screen::Playing, true),
            (Screen::Win | Screen::Lose, Action::Confirm | Action::Restart) => (Screen::Playing, true),
            _ => return false,
        };
        self.screen = next;
        self.restart |= restart;
        true
    }

    /// A click on row `at` of the list that is shown.
    fn point(&mut self, at: usize) -> bool {
        match self.screen {
            Screen::Sound => self.sound.as_mut().is_some_and(|menu| menu.point(at)),
            Screen::Keys => self.keys.as_mut().is_some_and(|menu| menu.point(at)),
            Screen::Mouse => self.mouse.as_mut().is_some_and(|menu| menu.point(at)),
            Screen::Graphics => self.graphics.as_mut().is_some_and(|menu| menu.point(at)),
            _ => self.list().is_some_and(|(mode, menu)| menu.point(mode, at)),
        }
    }

    /// A click on the bar of row `at`, `along` (0 to 1) of its length.
    fn point_bar(&mut self, at: usize, along: f32) -> bool {
        match self.screen {
            Screen::Mouse => self.mouse.as_mut().is_some_and(|menu| menu.point_bar(at, along)),
            _ => self.sound.as_mut().is_some_and(|menu| menu.point_bar(at, along)),
        }
    }

    /// The mouse pulls the bar of row `at`.
    fn pull_bar(&mut self, at: usize, along: f32) -> bool {
        match self.screen {
            Screen::Mouse => self.mouse.as_mut().is_some_and(|menu| menu.point_bar(at, along)),
            _ => self.sound.as_mut().is_some_and(|menu| menu.pull_bar(at, along)),
        }
    }

    /// The wheel turned the list that is shown `rows` down.
    fn roll(&mut self, rows: i32) -> bool {
        match self.screen {
            Screen::Sound => self.sound.as_mut().is_some_and(|menu| menu.roll(rows)),
            Screen::Keys => self.keys.as_mut().is_some_and(|menu| menu.roll(rows)),
            Screen::Mouse => self.mouse.as_mut().is_some_and(|menu| menu.roll(rows)),
            Screen::Graphics => self.graphics.as_mut().is_some_and(|menu| menu.roll(rows)),
            _ => self.list().is_some_and(|(_, menu)| menu.roll(rows)),
        }
    }

    /// What the game sees with the keys and the mouse of the player. `None`: the same as `input`.
    fn translate(&self, input: &InputContext) -> Option<InputContext> {
        let keys = self.keys.as_ref().and_then(|menu| menu.translate(input));
        let mouse = self.mouse.as_ref().and_then(|menu| menu.translate(keys.as_ref().unwrap_or(input)));
        mouse.or(keys)
    }

    /// Plays on from the state the game is in: no screen, and no new round.
    fn resume(&mut self) {
        self.screen = Screen::Playing;
        self.restart = false;
    }

    fn end(&mut self, screen: Screen) -> bool {
        let playing = self.screen == Screen::Playing;
        if playing {
            self.screen = screen;
        }
        playing
    }
}

#[derive(Debug)]
struct State {
    machine: Machine,
    map: ActionMap,
    /// The keys that pause as the game was written. The ones in `map` follow the choice of the player.
    written_pause: Vec<KeyCode>,
    labels: Labels,
    /// Was each action down at the last poll? A press is a change from up to down.
    down: [bool; ACTIONS.len()],
    /// Keys and buttons that closed a screen and are still held: hidden from the game.
    masked_keys: Vec<KeyCode>,
    masked_buttons: Vec<PadButton>,
    /// Mouse buttons that were down on a screen and are still held: hidden from the game.
    masked_mouse: Vec<MouseButton>,
    /// The wheel when a screen was last shown: what it turned up to there is hidden from the game.
    masked_wheel: Option<f64>,
    clicks: Clicks,
}

/// The title, pause, win, lose and restart screens of a game. Cloning gives another handle to
/// the same screens: the input closure and a view each keep one. See the module docs.
#[derive(Clone, Debug)]
pub struct Screens(Rc<RefCell<State>>);

impl Screens {
    /// Screens that start on the title screen, with the default keys and the words `labels`.
    pub fn new(labels: Labels) -> Self {
        Self::from_screen(Screen::Title, labels)
    }

    /// Screens that start in the game, with no title.
    pub fn playing(labels: Labels) -> Self {
        Self::from_screen(Screen::Playing, labels)
    }

    fn from_screen(screen: Screen, labels: Labels) -> Self {
        Self(Rc::new(RefCell::new(State {
            machine: Machine { screen, restart: false, from: screen, saves: None, sound: None, keys: None, mouse: None, graphics: None, start_menu: None },
            map: ActionMap::default(),
            written_pause: ActionMap::default().pause_keys,
            labels,
            down: [false; ACTIONS.len()],
            masked_keys: Vec::new(),
            masked_buttons: Vec::new(),
            masked_mouse: Vec::new(),
            masked_wheel: None,
            clicks: Clicks::default(),
        })))
    }

    /// Other keys and buttons for the actions.
    pub fn with_map(self, map: ActionMap) -> Self {
        let mut state = self.0.borrow_mut();
        state.written_pause = map.pause_keys.clone();
        state.map = map;
        drop(state);
        self
    }

    /// Adds the menu of save slots: `slots` are the ones a player can save into, each a slot name
    /// (see [`ViewContext::save_game`]) and the name shown for it. The list that loads also shows
    /// the other saves of the game, such as a quick save or a checkpoint. Needs [`crate::App::saves`],
    /// a [`Screens::serve_saves`] call per frame, and [`Screens::resume`] in `SceneView::on_load`.
    pub fn with_saves(self, slots: &[(&str, &str)], words: SaveWords) -> Self {
        self.0.borrow_mut().machine.saves = Some(SaveMenu::new(slots, words));
        self
    }

    /// Does what the player asked of the save menu: saves with `label`, loads or erases, and reads the
    /// list again when it changed. Call it once per frame from a view, before [`Screens::draw`].
    /// The result of a save, a load or a failure is [`ViewContext::save_notice`]. A load that was
    /// accepted closes the menu through `SceneView::on_load`.
    pub fn serve_saves<G: Game>(&self, ctx: &mut ViewContext<'_, G>, label: &str) {
        let mut state = self.0.borrow_mut();
        let machine = &mut state.machine;
        let Some(menu) = &mut machine.saves else { return };
        menu.enabled = ctx.saves_enabled();
        // An autosave that moved the older ones after the rows were read may have put another save behind the
        // name that the player chose: show the new list instead.
        let asked = menu.request.take().filter(|request| matches!(request, Request::Save(_)) || ctx.settle_saves() == menu.moved);
        match asked {
            // A failure is in the notice too, so the results are not needed here.
            Some(Request::Save(slot)) => drop(ctx.save_game(&slot, label)),
            Some(Request::Load(slot)) => drop(ctx.load_game(&slot)),
            Some(Request::Erase(slot)) => {
                let _ = ctx.delete_save(&slot);
                menu.stale = true; // an erase that worked has no notice
            }
            None => {}
        }
        menu.watch(ctx.save_notice());
        if let Some((mode, menu)) = machine.list() {
            if menu.stale || ctx.saves_moved() != menu.moved {
                menu.moved = ctx.saves_moved();
                menu.fill(mode, ctx.list_saves().map_err(|error| error.to_string()));
            }
        }
    }

    /// Adds a screen where the player sets the volumes of `rows`, from top to bottom, in steps of a tenth
    /// (left and right) or on and off (Enter). Needs a [`Screens::serve_sound`] call per frame. The
    /// volumes last for the run; [`crate::App::remember_audio`] keeps them for the next one.
    pub fn with_sound(self, rows: &[SoundRow], words: SoundWords) -> Self {
        self.0.borrow_mut().machine.sound = Some(SoundMenu::new(rows, words));
        self
    }

    /// Gives what the player changed on the sound screen to [`ViewContext::audio`]. Call it once per
    /// frame from a view, before [`Screens::draw`]. The screen does not open without it.
    pub fn serve_sound<G: Game>(&self, ctx: &mut ViewContext<'_, G>) {
        if let Some(menu) = &mut self.0.borrow_mut().machine.sound {
            menu.serve(ctx.audio());
        }
    }

    /// Adds a screen where the player chooses the keys of `rows`, from top to bottom: Enter, then the new
    /// key. A key that another row has changes places with it, and X gives every row its own key back. The
    /// input function that [`Screens::input`] calls keeps reading the keys of the rows. Give a row to each key
    /// that the game reads: a key without one keeps its meaning only until the player gives it to a row. The
    /// keys of the screens themselves do not change, but for the one that pauses: [`KeyRow::pause`]. The choice lasts for the run;
    /// [`crate::App::remember_keys`] keeps it for the next one.
    ///
    /// [`KeyRow::pad`] makes the row of a pad button in the same way. It waits for a button of any pad, and the
    /// button that pauses the game (Start) keeps the old one. The left stick cannot be changed.
    ///
    /// [`KeyRow::mouse`] makes the row of a mouse button. On a screen with one, the rows of keys and of mouse
    /// buttons take both: a key can fire and a click can jump. The wheel cannot be chosen.
    ///
    /// # Panics
    ///
    /// When two rows have the same key or button, or a row has one that a player cannot choose (Escape, Backspace, the
    /// function keys and a few others).
    pub fn with_keys(self, rows: &[KeyRow], words: KeyWords) -> Self {
        self.0.borrow_mut().machine.keys = Some(KeyMenu::new(rows, words));
        self
    }

    /// The key that the player presses for the key `key` of the game. With a [`KeyRow::mouse`] on the screen the
    /// player can choose a mouse button for it, and this is `key` itself then: for a text such as "press E"
    /// use [`Screens::key_name`], which names that button.
    pub fn key(&self, key: KeyCode) -> KeyCode {
        self.0.borrow().machine.keys.as_ref().map_or(key, |menu| menu.chosen(key))
    }

    /// The name of what the player presses for the key `key` of the game, in the words of [`Screens::with_keys`].
    pub fn key_name(&self, key: KeyCode) -> String {
        match &self.0.borrow().machine.keys {
            Some(menu) => menu.name_for(Bind::Key(key)),
            None => crate::key_menu::key_label(key),
        }
    }

    /// The name of what the player presses for the mouse button `button` of the game, in the words of
    /// [`Screens::with_keys`].
    pub fn mouse_name(&self, button: MouseButton) -> String {
        match &self.0.borrow().machine.keys {
            Some(menu) => menu.name_for(Bind::Mouse(button)),
            None => crate::key_menu::mouse_label(button),
        }
    }

    /// The pad button that the player presses for the button `button` of the game.
    pub fn button(&self, button: PadButton) -> PadButton {
        self.0.borrow().machine.keys.as_ref().map_or(button, |menu| menu.chosen_button(button))
    }

    /// The name of [`Screens::button`], in the words of [`Screens::with_keys`].
    pub fn button_name(&self, button: PadButton) -> String {
        match &self.0.borrow().machine.keys {
            Some(menu) => menu.name_for(Bind::Button(button)),
            None => crate::key_menu::button_label(button),
        }
    }

    /// See [`crate::App::remember_keys`]. `taken` are the keys that do something else in the app.
    pub(crate) fn remember_keys_in(&self, place: Place, taken: Vec<KeyCode>) -> Result<(), SaveError> {
        let State { machine, map, written_pause, .. } = &mut *self.0.borrow_mut();
        match &mut machine.keys {
            Some(menu) => menu.remember(place, taken, &map.screen_keys(written_pause, machine.graphics.is_some()), &map.pause_buttons),
            None => Err(SaveError::Unavailable("the screens have no key screen, call Screens::with_keys first".to_string())),
        }
    }

    /// Adds a screen where the player sets the speed of the mouse, from 10% to 300% of what the game has, and
    /// flips up and down. It changes what [`InputContext::mouse_motion`] (and so [`crate::MouseLook`]) gives the
    /// input function that [`Screens::input`] calls: the game does not change. Only for a game that reads the
    /// motion ([`crate::App::capture_pointer`]): a pointer that moves over the window has the speed of the
    /// system. With [`MouseWords::with_stick`] the screen has the same two rows for the right stick of a pad
    /// ([`crate::MouseLook::turn_by_pad`]). The choice lasts for the run; [`crate::App::remember_mouse`] keeps it for the next one.
    pub fn with_mouse(self, words: MouseWords) -> Self {
        self.0.borrow_mut().machine.mouse = Some(MouseMenu::new(words));
        self
    }

    /// See [`crate::App::remember_mouse`].
    pub(crate) fn remember_mouse_in(&self, place: Place) -> Result<(), SaveError> {
        match &mut self.0.borrow_mut().machine.mouse {
            Some(menu) => menu.remember(place),
            None => Err(SaveError::Unavailable("the screens have no mouse screen, call Screens::with_mouse first".to_string())),
        }
    }

    /// Adds a screen where the player goes to the whole screen and back, turns vertical sync on and off, limits the pictures in a second, and
    /// chooses the quality of the pictures of a 3D game (see [`crate::App::quality`]; a 2D game has no such row). Needs a [`Screens::serve_graphics`] call
    /// per frame. The choice lasts for the run; [`crate::App::remember_window`] keeps it for the next one. The keys
    /// of [`crate::App::fullscreen_key`] and [`crate::App::quality_key`] work beside it, but the game needs neither.
    pub fn with_graphics(self, words: GraphicsWords) -> Self {
        self.0.borrow_mut().machine.graphics = Some(GraphicsMenu::new(words));
        self
    }

    /// Does what the player changed on the graphics screen. Call it once per frame from a view, before
    /// [`Screens::draw`]. The screen does not open without it.
    pub fn serve_graphics<G: Game>(&self, ctx: &mut ViewContext<'_, G>) {
        if let Some(menu) = &mut self.0.borrow_mut().machine.graphics {
            let asked = menu.serve(ctx.picture());
            ctx.ask_picture(asked);
        }
    }

    /// Adds a way back to the menu of [`crate::App::start_menu`] to the title, the pause and the end screens: the left
    /// trigger of a pad, or a click on `hint`, which stands below the other hints. Needs a [`Screens::serve_start_menu`]
    /// call per frame, and [`Screens::resume`] in `SceneView::on_load`, because the next game begins on the same screens.
    /// A game that the command line started has no such menu, and shows no hint.
    pub fn with_start_menu(self, hint: &str) -> Self {
        self.0.borrow_mut().machine.start_menu = Some(WayBack { hint: hint.to_string(), enabled: false, asked: false });
        self
    }

    /// Leaves the game for the start menu when the player asked for it (see [`ViewContext::open_start_menu`]). Call it
    /// once per frame from a view, before [`Screens::draw`]. The hint does not show without it.
    pub fn serve_start_menu<G: Game>(&self, ctx: &mut ViewContext<'_, G>) {
        if let Some(back) = &mut self.0.borrow_mut().machine.start_menu {
            back.enabled = ctx.has_start_menu();
            if std::mem::take(&mut back.asked) {
                ctx.open_start_menu();
            }
        }
    }

    pub fn screen(&self) -> Screen {
        self.0.borrow().machine.screen
    }

    /// `true` while the game takes input (no screen is shown).
    pub fn is_playing(&self) -> bool {
        self.screen() == Screen::Playing
    }

    /// `true` on the pause screen and on the screens opened from it (saves, volumes, keys, mouse, graphics). Give it to
    /// [`crate::App::pause_when`] to stop the game there.
    pub fn is_paused(&self) -> bool {
        self.0.borrow().machine.paused()
    }

    /// Shows the pause screen. Only from `Playing`; `true` when it did. Unlike [`Action::Pause`] it never goes
    /// back to the game, so it fits [`crate::App::on_leave`].
    pub fn pause(&self) -> bool {
        self.is_playing() && self.act(Action::Pause)
    }

    /// Applies one action. `true` when it did something. [`Screens::input`] calls this for
    /// the presses it sees; a program with its own controls can call it directly.
    pub fn act(&self, action: Action) -> bool {
        self.0.borrow_mut().machine.act(action)
    }

    /// The game was won: shows the win screen. Only from `Playing`; `true` when it did.
    pub fn win(&self) -> bool {
        self.0.borrow_mut().machine.end(Screen::Win)
    }

    /// The game was lost: shows the lose screen. Only from `Playing`; `true` when it did.
    pub fn lose(&self) -> bool {
        self.0.borrow_mut().machine.end(Screen::Lose)
    }

    /// The game goes on from a loaded state (see `SceneView::on_load`): from any screen to `Playing`,
    /// and a new round that was asked for but not taken yet is dropped, so no reset command follows.
    pub fn resume(&self) {
        self.0.borrow_mut().machine.resume();
    }

    /// `true` once for each new round (the start from the title, a restart): the view then
    /// calls [`ViewContext::restart_game`] or sends the game's reset command.
    pub fn take_restart(&self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().machine.restart)
    }

    /// The input of one local player for this frame. Polls the action keys, the buttons and the mouse first
    /// (one action per press). Then, while the game is playing, it returns what `read` makes
    /// of the keys, without the keys that just closed a screen, without the mouse buttons that are
    /// held since a screen was shown or what the wheel turned there, with the keys and buttons of
    /// [`Screens::with_keys`] in place of the ones the player chose, and with the mouse as fast as in
    /// [`Screens::with_mouse`]. On any screen it returns
    /// `I::default()` and does not call `read`.
    pub fn input<I: Default>(&self, keys: &InputContext, read: impl FnOnce(&InputContext) -> I) -> I {
        let mut state = self.0.borrow_mut();
        state.mask_mouse(keys);
        state.click(keys);
        state.wheel(keys);
        state.poll(keys);
        if state.machine.screen != Screen::Playing {
            return I::default();
        }
        // The turn of this frame began on a screen.
        let still = (state.masked_wheel == Some(keys.wheel_total())).then(|| keys.without_wheel());
        let keys = still.as_ref().unwrap_or(keys);
        if state.masked_keys.is_empty() && state.masked_buttons.is_empty() && state.masked_mouse.is_empty() {
            return read(state.machine.translate(keys).as_ref().unwrap_or(keys));
        }
        let keys = keys.without(&state.masked_keys, &state.masked_buttons, &state.masked_mouse);
        read(state.machine.translate(&keys).as_ref().unwrap_or(&keys))
    }

    /// Draws the words of the screen that is shown (nothing while playing): the heading centered
    /// in the upper middle of the window, the hint below it. Both wrap to the window width. A
    /// window-free overlay (see [`Overlay::screen_size`]) has no size, so the text starts at
    /// the left edge there. A click acts on the words that were drawn last (see the module docs).
    pub fn draw(&self, overlay: &mut Overlay) {
        let State { machine, written_pause, labels, clicks, .. } = &mut *self.0.borrow_mut();
        clicks.begin(machine.screen);
        let mut does: &[Action] = &[Action::Confirm];
        let paused_hint = machine.with_pause_name(&labels.paused_hint, written_pause);
        let (head, hint, color) = match machine.screen {
            Screen::Playing => return,
            Screen::Title => (&labels.title, &labels.title_hint, WHITE),
            Screen::Paused => {
                does = &[Action::Confirm, Action::Restart];
                (&labels.paused, &paused_hint, WHITE)
            }
            Screen::Win => (&labels.win, &labels.end_hint, GOLD),
            Screen::Lose => (&labels.lose, &labels.end_hint, [0.95, 0.4, 0.35, 1.0]),
            Screen::Save | Screen::Load => {
                if let Some(menu) = &machine.saves {
                    draw_list(overlay, clicks, menu, machine.screen == Screen::Save);
                }
                return;
            }
            Screen::Sound => {
                if let Some(menu) = &machine.sound {
                    draw_sound(overlay, clicks, menu);
                }
                return;
            }
            Screen::Keys => {
                if let Some(menu) = &machine.keys {
                    draw_keys(overlay, clicks, menu);
                }
                return;
            }
            Screen::Mouse => {
                if let Some(menu) = &machine.mouse {
                    draw_mouse(overlay, clicks, menu);
                }
                return;
            }
            Screen::Graphics => {
                if let Some(menu) = &machine.graphics {
                    draw_graphics(overlay, clicks, menu);
                }
                return;
            }
        };
        let screen = overlay.screen_rect();
        let [head_size, hint_size, margin] = [56.0, HINT, MARGIN].map(|size| size * overlay.ui_scale());
        let top = if screen.h > 0.0 { screen.h * 0.38 - head_size } else { 150.0 };
        let area = ScreenRect::new(margin, top, (screen.w - 2.0 * margin).max(0.0), 0.0);
        let [_, used] = overlay.text_box(area, head_size, color, head, Align::Center);
        let below = top + used + head_size * 0.4;
        let mut hints: Vec<(&str, &[Action])> = vec![(hint, does)];
        if let Some(menu) = machine.saves.as_ref().filter(|menu| menu.enabled) {
            hints.push(match machine.screen {
                Screen::Paused => (&menu.words.save_hint, &[Action::Save, Action::Load]),
                _ => (&menu.words.load_hint, &[Action::Load]),
            });
        }
        if let Some(menu) = machine.sound.as_ref().filter(|menu| menu.enabled()) {
            hints.push((&menu.words.open_hint, &[Action::Sound]));
        }
        if let Some(menu) = machine.keys.as_ref().filter(|menu| menu.enabled()) {
            hints.push((&menu.words.open_hint, &[Action::Keys]));
        }
        if let Some(menu) = &machine.mouse {
            hints.push((&menu.words.open_hint, &[Action::Mouse]));
        }
        if let Some(menu) = machine.graphics.as_ref().filter(|menu| menu.enabled()) {
            hints.push((&menu.words.open_hint, &[Action::Graphics]));
        }
        if let Some(back) = machine.start_menu.as_ref().filter(|back| back.enabled) {
            hints.push((&back.hint, &[Action::StartMenu]));
        }
        let mut y = below;
        for (hint, does) in hints {
            y += draw_hint(overlay, clicks, ScreenRect { y, ..area }, hint_size, SOFT, hint, does) + hint_size * 0.5;
        }
    }
}

pub(crate) const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub(crate) const SOFT: [f32; 4] = [0.8, 0.85, 1.0, 0.95];
const GOLD: [f32; 4] = [1.0, 0.85, 0.25, 1.0];
const MARGIN: f32 = 48.0;
/// Capital height of the hints and of the rows of a list.
const HINT: f32 = 21.0;
/// The widest that the columns of the sound, the mouse, the graphics and the key screen get.
const WIDEST: f32 = 620.0;

/// The sizes of a list in the pixels of this window: the constants times [`Overlay::ui_scale`].
pub(crate) struct Sizes {
    pub(crate) scale: f32,
    margin: f32,
    pub(crate) head: f32,
    /// Capital height of a row.
    pub(crate) row: f32,
    /// From one row to the next.
    pub(crate) pitch: f32,
}

impl Sizes {
    pub(crate) fn of(overlay: &Overlay) -> Self {
        let scale = overlay.ui_scale();
        Self { scale, margin: MARGIN * scale, head: 40.0 * scale, row: HINT * scale, pitch: 36.0 * scale }
    }

    /// Where the heading of a list goes, `down` of the window height from the top.
    pub(crate) fn area(&self, screen: ScreenRect, down: f32) -> ScreenRect {
        ScreenRect::new(self.margin, (screen.h * down).max(48.0 * self.scale), (screen.w - 2.0 * self.margin).max(0.0), 0.0)
    }
}

/// The heading, one line per row, and the keys below the last row. As many rows as fit the window.
fn draw_list(overlay: &mut Overlay, clicks: &mut Clicks, menu: &SaveMenu, save: bool) {
    /// Room below the rows: the hint, and the notice a game draws at the bottom edge.
    const FOOT: f32 = 150.0;
    let screen = overlay.screen_rect();
    let sizes = Sizes::of(overlay);
    let area = sizes.area(screen, 0.14);
    let head = if save { &menu.words.save } else { &menu.words.load };
    let [_, used] = overlay.text_box(area, sizes.head, WHITE, head, Align::Center);
    let mut y = area.y + used + sizes.pitch * 0.5;
    if let Some(text) = menu.nothing() {
        y += overlay.text_box(ScreenRect { y, ..area }, sizes.row, SOFT, text, Align::Center)[1];
    }
    let fit = if screen.h > 0.0 { ((screen.h - FOOT * sizes.scale - y) / sizes.pitch).max(1.0) as usize } else { 8 };
    let rows = menu.visible(fit);
    for (at, (text, on)) in (menu.first()..).zip(rows) {
        let hover = clicks.add(ScreenRect { y, h: sizes.pitch, ..area }, Hit::Row(at));
        let line = one_line(overlay, if on { format!("- {text} -") } else { text.to_string() }, sizes.row, area.w);
        overlay.text_box(ScreenRect { y, ..area }, sizes.row, row_color(on, hover), &line, Align::Center);
        y += sizes.pitch;
    }
    let (hint, does, asks) = menu.hint();
    draw_hint(overlay, clicks, ScreenRect { y: y + sizes.pitch * 0.5, ..area }, sizes.row * 0.8, if asks { GOLD } else { SOFT }, hint, does);
}

pub(crate) fn row_color(on: bool, hover: bool) -> [f32; 4] {
    match (on, hover) {
        (true, _) => GOLD,
        (false, true) => HOVER,
        (false, false) => SOFT,
    }
}

fn draw_sound(overlay: &mut Overlay, clicks: &mut Clicks, menu: &SoundMenu) {
    let words = &menu.words;
    let rows = menu.rows().map(|(name, level, on)| BarRow {
        name,
        bar: Some(level.volume),
        faint: level.muted,
        value: if level.muted { words.muted.clone() } else { format!("{:.0}%", level.volume * 100.0) },
        on,
    });
    draw_bars(overlay, clicks, &words.heading, &["100%", &words.muted], rows, (&words.menu_hint, &[Action::Confirm, Action::Back]));
}

fn draw_mouse(overlay: &mut Overlay, clicks: &mut Clicks, menu: &MouseMenu) {
    let words = &menu.words;
    let rows = menu.rows().into_iter().map(|(name, bar, value, on)| BarRow { name, bar, faint: false, value, on });
    draw_bars(overlay, clicks, &words.heading, &["100%", &words.on, &words.off], rows, (&words.menu_hint, &[Action::Erase, Action::Back]));
}

fn draw_graphics(overlay: &mut Overlay, clicks: &mut Clicks, menu: &GraphicsMenu) {
    let words = &menu.words;
    let rows = menu.rows().map(|(name, value, on)| BarRow { name, bar: None, faint: false, value: value.into_owned(), on });
    let values = [&words.on, &words.off, &words.low, &words.medium, &words.high, "000"].map(|text: &str| text);
    draw_bars(overlay, clicks, &words.heading, &values, rows, (&words.menu_hint, &[Action::Back]));
}

struct BarRow<'a> {
    name: &'a str,
    /// The part of the bar that is full. `None`: only a name and a value.
    bar: Option<f32>,
    /// The full part is only hinted at.
    faint: bool,
    value: String,
    on: bool,
}

/// The heading, then a name, a bar and a value per row, and the keys below the last row. `values` are the widest
/// ones there can be, so that the bars do not move when a value changes.
fn draw_bars<'a>(overlay: &mut Overlay, clicks: &mut Clicks, heading: &str, values: &[&str], rows: impl Iterator<Item = BarRow<'a>>, hint: (&str, &[Action])) {
    let screen = overlay.screen_rect();
    let sizes = Sizes::of(overlay);
    let area = sizes.area(screen, 0.2);
    let [_, used] = overlay.text_box(area, sizes.head, WHITE, heading, Align::Center);
    let mut y = area.y + used + sizes.pitch * 0.75;
    // The game goes on behind the screen: dimmed, so that nothing in it is taken for a row or a bar.
    overlay.panel(screen, [0.0, 0.0, 0.0, 0.6]);

    // Three columns in the middle of the window: the mark and the name, the bar, the value.
    let widest = WIDEST * sizes.scale;
    let wide = if area.w > 0.0 { area.w.min(widest) } else { widest };
    let left = area.x + (area.w - wide).max(0.0) / 2.0;
    let gap = 14.0 * sizes.scale;
    let mark = overlay.measure("- ", sizes.row)[0];
    let value = values.iter().map(|text| overlay.measure(text, sizes.row)[0]).fold(0.0, f32::max);
    let bar = ((wide - mark - value - 2.0 * gap) * 0.5).max(0.0);
    let name = (wide - mark - value - 2.0 * gap - bar).max(1.0);
    let bar_at = left + mark + name + gap;
    for (at, BarRow { name: text, bar: full, faint, value, on }) in rows.enumerate() {
        let row = ScreenRect::new(left, y - (sizes.pitch - sizes.row) * 0.5, wide, sizes.pitch);
        let hover = clicks.add(row, Hit::Row(at));
        let color = row_color(on, hover);
        if on {
            overlay.text([left, y], sizes.row, color, "-");
        }
        // A name without a bar has the room of the bar too.
        let room = if full.is_some() { name } else { name + gap + bar };
        let text = one_line(overlay, text.to_string(), sizes.row, room);
        overlay.text([left + mark, y], sizes.row, color, &text);
        if let Some(full) = full {
            clicks.add(ScreenRect { x: bar_at, w: bar, ..row }, Hit::Bar(at));
            overlay.panel(ScreenRect::new(bar_at, y, bar, sizes.row), [1.0, 1.0, 1.0, 0.15]);
            if full > 0.0 {
                let fill = if faint { [color[0], color[1], color[2], 0.3] } else { color };
                overlay.panel(ScreenRect::new(bar_at, y, bar * full, sizes.row), fill);
            }
        }
        let value_at = left + wide - overlay.measure(&value, sizes.row)[0];
        overlay.text([value_at, y], sizes.row, color, &value);
        y += sizes.pitch;
    }
    draw_hint(overlay, clicks, ScreenRect { y: y + sizes.pitch * 0.5, ..area }, sizes.row * 0.8, SOFT, hint.0, hint.1);
}

/// The heading, then a name and its key per row, and the keys below the last row. As many rows as fit the window.
fn draw_keys(overlay: &mut Overlay, clicks: &mut Clicks, menu: &KeyMenu) {
    const FOOT: f32 = 110.0;
    let screen = overlay.screen_rect();
    let sizes = Sizes::of(overlay);
    let area = sizes.area(screen, 0.14);
    let [_, used] = overlay.text_box(area, sizes.head, WHITE, &menu.words.heading, Align::Center);
    let mut y = area.y + used + sizes.pitch * 0.75;
    // Dimmed like the volumes: the game goes on behind the screen.
    overlay.panel(screen, [0.0, 0.0, 0.0, 0.6]);

    let widest = WIDEST * sizes.scale;
    let wide = if area.w > 0.0 { area.w.min(widest) } else { widest };
    let left = area.x + (area.w - wide).max(0.0) / 2.0;
    let mark = overlay.measure("- ", sizes.row)[0];
    let fit = if screen.h > 0.0 { ((screen.h - FOOT * sizes.scale - y) / sizes.pitch).max(1.0) as usize } else { 8 };
    let rows = menu.visible(fit);
    for (at, (name, key, on)) in (menu.first()..).zip(rows) {
        let hover = clicks.add(ScreenRect::new(left, y - (sizes.pitch - sizes.row) * 0.5, wide, sizes.pitch), Hit::Row(at));
        let color = row_color(on, hover);
        if on {
            overlay.text([left, y], sizes.row, color, "-");
        }
        // The key is on the right. The name gets what the key leaves, and at least a quarter of the row.
        let key = one_line(overlay, key, sizes.row, (wide - mark) * 0.75);
        let key_at = left + wide - overlay.measure(&key, sizes.row)[0];
        let name = one_line(overlay, name.to_string(), sizes.row, (key_at - left - mark - sizes.row * 0.5).max(1.0));
        overlay.text([left + mark, y], sizes.row, color, &name);
        overlay.text([key_at, y], sizes.row, color, &key);
        y += sizes.pitch;
    }
    let (hint, does, asks) = menu.hint();
    draw_hint(overlay, clicks, ScreenRect { y: y + sizes.pitch * 0.5, ..area }, sizes.row * 0.8, if asks { GOLD } else { SOFT }, hint, does);
}

/// `text` with capitals `size` pixels high, cut to one line of `width` pixels. A window without a size cuts nothing.
pub(crate) fn one_line(overlay: &Overlay, mut text: String, size: f32, width: f32) -> String {
    if width <= 0.0 || overlay.measure(&text, size)[0] <= width {
        return text;
    }
    while text.pop().is_some() && overlay.measure(&format!("{text}.."), size)[0] > width {}
    format!("{}..", text.trim_end())
}

impl Default for Screens {
    fn default() -> Self {
        Self::new(Labels::default())
    }
}

impl State {
    /// Puts the key that the player chose for the pause into the map.
    fn settle_pause(&mut self) {
        if let Some(menu) = &self.machine.keys {
            self.map.pause_keys = menu.pause_keys(&self.written_pause);
        }
    }

    /// Reads the presses of this frame and lets go of the masks of keys that are up again.
    fn poll(&mut self, input: &InputContext) {
        if self.ask_for_key(input) {
            return;
        }
        self.settle_pause();
        for action in ACTIONS {
            let down = self.map.is_down(action, input);
            // A press that already did one action does not do a second one on the screen it opened.
            let fresh = self.map.keys(action).iter().any(|k| input.held(*k) && !self.masked_keys.contains(k))
                || self.map.buttons(action).iter().any(|b| input.any_pad_button(*b) && !self.masked_buttons.contains(b))
                || ActionMap::stick_is(action, input);
            let pressed = down && !self.down[action.index()] && fresh;
            self.down[action.index()] = down;
            if pressed && self.machine.act(action) {
                // The press belonged to a screen. The game must not see it, even when
                // the same key is a move or a jump in the game.
                for key in self.map.keys(action).iter().filter(|k| input.held(**k)) {
                    if !self.masked_keys.contains(key) {
                        self.masked_keys.push(*key);
                    }
                }
                for button in self.map.buttons(action).iter().filter(|b| input.any_pad_button(**b)) {
                    if !self.masked_buttons.contains(button) {
                        self.masked_buttons.push(*button);
                    }
                }
            }
        }
        self.unmask(input);
    }

    /// Does what the last picture shows under a new click.
    fn click(&mut self, input: &InputContext) {
        let [left, right] = self.clicks.look(input);
        let machine = &mut self.machine;
        if self.clicks.let_go(machine.screen) {
            if let Some(menu) = &mut machine.mouse {
                menu.settle();
            }
        } else if let Some((at, along)) = self.clicks.pull() {
            machine.pull_bar(at, along);
        }
        if left {
            match self.clicks.take(machine.screen) {
                Some((Hit::Do(action), _)) => machine.act(action),
                Some((Hit::Row(at), _)) => machine.point(at),
                Some((Hit::Bar(at), along)) => machine.point_bar(at, along),
                None => false,
            };
        } else if right && !machine.asking().is_some_and(|menu| menu.asks_for_click()) {
            machine.act(Action::Back);
        }
    }

    /// Moves the cursor of the list that is shown.
    fn wheel(&mut self, input: &InputContext) {
        let shown = matches!(self.machine.screen, Screen::Save | Screen::Load | Screen::Sound | Screen::Keys | Screen::Mouse | Screen::Graphics);
        let rows = self.clicks.wheel(input, shown);
        if rows != 0 {
            self.machine.roll(rows);
        }
    }

    /// The game must not see a click or a turn of the wheel that began on a screen.
    /// Runs before [`State::click`] and [`State::poll`], so that the frame that closes a screen still counts as shown.
    fn mask_mouse(&mut self, input: &InputContext) {
        if self.machine.screen == Screen::Playing {
            self.masked_mouse.retain(|b| input.mouse_held(*b));
        } else {
            self.masked_mouse = input.mouse_buttons().collect();
            self.masked_wheel = Some(input.wheel_total());
        }
    }

    fn unmask(&mut self, input: &InputContext) {
        self.masked_keys.retain(|k| input.held(*k));
        self.masked_buttons.retain(|b| input.any_pad_button(*b));
    }

    /// While a row of the key screen waits for a new key, a press is the answer and no action. `true` when
    /// this frame belonged to the question.
    fn ask_for_key(&mut self, input: &InputContext) -> bool {
        let graphics = self.machine.graphics.is_some();
        let Some(menu) = self.machine.asking() else { return false };
        let back = self.map.buttons(Action::Back).iter().any(|b| input.any_pad_button(*b));
        if menu.asks_for_button() {
            match menu.answer_button(input, &self.map.back_keys, &self.map.pause_buttons) {
                Some(Bind::Key(key)) => self.masked_keys.push(key),
                Some(Bind::Button(button)) => self.masked_buttons.push(button),
                Some(Bind::Mouse(_)) | None => {}
            }
        } else if back && !self.down[Action::Back.index()] {
            // A pad cannot answer with a key, but it can take the question back.
            menu.cancel();
        } else if let Some(Bind::Key(key)) = menu.answer(input, &self.map.screen_keys(&self.written_pause, graphics)) {
            self.masked_keys.push(key);
        }
        // With the answer in force: a key that pauses from now on is still held.
        self.settle_pause();
        for action in ACTIONS {
            self.down[action.index()] = self.map.is_down(action, input);
        }
        self.unmask(input);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamepad::PadEvent;
    use crate::sound_menu::Volume;
    use orr_audio::Bus;

    fn keys(down: &[KeyCode]) -> InputContext {
        let mut input = InputContext::default();
        for key in down {
            input.set(*key, true);
        }
        input
    }

    /// The read function of a game where Space is also the action key.
    fn read(input: &InputContext) -> (i32, bool) {
        let stick = input.stick(&crate::KeyLayout::WASD);
        (stick.x, stick.action)
    }

    #[test]
    fn the_screens_follow_the_actions() {
        let screens = Screens::default();
        assert_eq!(screens.screen(), Screen::Title);
        assert!(!screens.act(Action::Pause) && !screens.act(Action::Restart), "nothing to pause on the title");
        assert!(!screens.win(), "a title cannot be won");
        assert!(screens.act(Action::Confirm));
        assert!(screens.is_playing() && screens.take_restart(), "the first round starts clean");
        assert!(!screens.take_restart(), "a restart is taken once");

        assert!(!screens.act(Action::Confirm) && !screens.act(Action::Restart), "no menu action while playing");
        assert!(screens.act(Action::Pause));
        assert_eq!(screens.screen(), Screen::Paused);
        assert!(screens.act(Action::Confirm), "confirm resumes");
        assert!(screens.is_playing() && !screens.take_restart(), "a resume is not a restart");
        screens.act(Action::Pause);
        assert!(screens.act(Action::Pause), "pause toggles");
        screens.act(Action::Pause);
        assert!(screens.act(Action::Restart));
        assert!(screens.is_playing() && screens.take_restart());

        assert!(screens.win());
        assert_eq!(screens.screen(), Screen::Win);
        assert!(!screens.lose() && !screens.act(Action::Pause), "the end screen only offers a new round");
        assert!(screens.act(Action::Restart));
        assert!(screens.take_restart());
        assert!(screens.lose());
        assert_eq!(screens.screen(), Screen::Lose);
        assert!(screens.act(Action::Confirm) && screens.is_playing() && screens.take_restart());
    }

    #[test]
    fn a_game_is_paused_on_the_pause_screen_and_on_what_opens_from_it() {
        let screens = Screens::new(Labels::default()).with_mouse(MouseWords::default());
        let mut states = vec![(screens.screen(), screens.is_paused())];
        for action in [Action::Mouse, Action::Back, Action::Confirm, Action::Pause, Action::Mouse, Action::Back, Action::Pause] {
            assert!(screens.act(action), "{action:?}");
            states.push((screens.screen(), screens.is_paused()));
        }
        assert!(screens.win());
        states.push((screens.screen(), screens.is_paused()));
        use Screen::{Mouse, Paused, Playing, Title, Win};
        let expected =
            [(Title, false), (Mouse, false), (Title, false), (Playing, false), (Paused, true), (Mouse, true), (Paused, true), (Playing, false), (Win, false)];
        assert_eq!(states, expected);
    }

    #[test]
    fn a_player_who_leaves_pauses_the_game_and_changes_no_other_screen() {
        let screens = Screens::new(Labels::default()).with_mouse(MouseWords::default());
        assert!(!screens.pause() && screens.screen() == Screen::Title);
        screens.act(Action::Confirm);
        screens.take_restart();
        assert!(screens.pause() && screens.is_paused());
        assert!(!screens.pause() && screens.screen() == Screen::Paused, "leaving twice does not resume");
        screens.act(Action::Mouse);
        assert!(!screens.pause() && screens.screen() == Screen::Mouse);
        screens.act(Action::Back);
        assert!(screens.act(Action::Confirm) && screens.is_playing() && !screens.take_restart(), "the same round goes on");
        screens.win();
        assert!(!screens.pause() && screens.screen() == Screen::Win);
    }

    #[test]
    fn a_resume_plays_on_from_any_screen_without_a_new_round() {
        for start in [Screen::Title, Screen::Paused, Screen::Win, Screen::Lose] {
            let screens = Screens::from_screen(start, Labels::default());
            screens.resume();
            assert!(screens.is_playing() && !screens.take_restart(), "{start:?}: a loaded game is not a new round");
            assert!(!screens.act(Action::Confirm) && !screens.take_restart(), "{start:?}: Enter does nothing in play");
        }
        // A round that was asked for and not taken yet is dropped too.
        let screens = Screens::default();
        screens.act(Action::Confirm);
        screens.resume();
        assert!(!screens.take_restart());
    }

    #[test]
    fn a_press_acts_once_and_a_held_key_does_not_repeat() {
        let screens = Screens::default();
        let enter = keys(&[KeyCode::Enter]);
        screens.input(&enter, |_| 0);
        screens.input(&enter, |_| 0);
        assert!(screens.is_playing(), "one press started the game");
        screens.input(&keys(&[KeyCode::KeyP]), |_| 0);
        assert_eq!(screens.screen(), Screen::Paused);
        screens.input(&keys(&[KeyCode::KeyP]), |_| 0);
        assert_eq!(screens.screen(), Screen::Paused, "P held: still the same press");
        screens.input(&keys(&[]), |_| 0);
        screens.input(&keys(&[KeyCode::KeyP]), |_| 0);
        assert!(screens.is_playing(), "a new press resumes");
    }

    #[test]
    fn a_screen_gives_the_neutral_input_and_never_reads_the_keys() {
        let screens = Screens::default();
        let walking = keys(&[KeyCode::KeyD]);
        let mut reads = 0;
        let mut poll = |input: &InputContext| {
            screens.input(input, |k| {
                reads += 1;
                read(k)
            })
        };
        assert_eq!(poll(&walking), (0, false), "title");
        screens.act(Action::Confirm);
        assert_eq!(poll(&walking), (1, false), "playing: the keys count");
        screens.act(Action::Pause);
        assert_eq!(poll(&walking), (0, false), "paused");
        screens.act(Action::Pause);
        screens.win();
        assert_eq!(poll(&walking), (0, false), "won");
        assert_eq!(reads, 1, "only the playing frame read the keys");
    }

    #[test]
    fn the_key_that_closed_a_screen_does_not_reach_the_game_until_it_is_let_go() {
        // Space confirms and is the action key of the game too.
        let screens = Screens::default();
        let space = keys(&[KeyCode::Space]);
        assert_eq!(screens.input(&space, read), (0, false), "the press that starts the game is not an action");
        assert_eq!(screens.input(&space, read), (0, false), "held: still hidden");
        assert_eq!(screens.input(&keys(&[]), read), (0, false));
        assert_eq!(screens.input(&space, read), (0, true), "pressed again in the game: it counts");

        // A key that is not a menu action in the game is not hidden.
        let both = keys(&[KeyCode::Space, KeyCode::KeyD]);
        assert_eq!(screens.input(&both, read), (1, true));
    }

    #[test]
    fn pad_buttons_drive_the_screens_and_the_press_that_closed_one_is_hidden() {
        let screens = Screens::default();
        let mut input = InputContext::default();
        input.apply_pad(PadEvent::Button { pad: 0, button: PadButton::South, down: true });
        let mut seen = Vec::new();
        screens.input(&input, |k| seen.push(k.pad_button(0, PadButton::South)));
        assert!(screens.is_playing());
        screens.input(&input, |k| seen.push(k.pad_button(0, PadButton::South)));
        assert_eq!(seen, vec![false, false], "the confirm button is hidden from the game while it is held");
        input.ticked();
        input.apply_pad(PadEvent::Button { pad: 0, button: PadButton::South, down: false });
        input.apply_pad(PadEvent::Button { pad: 0, button: PadButton::Start, down: true });
        screens.input(&input, |_| ());
        assert_eq!(screens.screen(), Screen::Paused, "Start pauses");
    }

    #[test]
    fn a_tap_between_two_frames_does_one_action_and_stays_hidden_from_the_game() {
        type Tap = fn(&mut InputContext, bool);
        let key: Tap = |input, down| input.set(KeyCode::Space, down);
        let button: Tap = |input, down| input.apply_pad(PadEvent::Button { pad: 0, button: PadButton::South, down });
        let jumps = |input: &InputContext| u8::from(input.held(KeyCode::Space) || input.pad_button(0, PadButton::South));
        for tap in [key, button] {
            let screens = Screens::default();
            let mut input = InputContext::default();
            tap(&mut input, true);
            tap(&mut input, false);
            // Two frames before the tick: the press starts the game, and is no jump in it.
            assert_eq!([(); 2].map(|_| screens.input(&input, jumps)), [0, 0]);
            assert!(screens.is_playing());
            input.ticked();
            assert_eq!(screens.input(&input, jumps), 0);
            tap(&mut input, true);
            tap(&mut input, false);
            assert_eq!(screens.input(&input, jumps), 1, "the next tap is the game's");
            input.ticked();
            assert_eq!(screens.input(&input, jumps), 0);
        }
    }

    #[test]
    fn a_tap_between_two_frames_answers_the_question_for_a_key() {
        let screens = with_keys(Screen::Keys);
        let mut input = InputContext::default();
        for key in [KeyCode::Enter, KeyCode::KeyI] {
            // The question looks at what is held first, so that the Enter that asked is no answer.
            screens.input(&input, |_| ());
            input.set(key, true);
            input.set(key, false);
            screens.input(&input, |_| ());
            input.ticked();
        }
        assert_eq!((screens.screen(), screens.key(KeyCode::KeyW)), (Screen::Keys, KeyCode::KeyI));
    }

    #[test]
    fn a_click_that_began_on_a_screen_does_not_reach_the_game_and_the_pointer_does() {
        let screens = Screens::default();
        let left = |k: &InputContext| (k.mouse_held(MouseButton::Left), k.pointer());
        let mut input = InputContext::default();
        input.move_pointer(Some([5.0, 6.0]));
        input.set_mouse(MouseButton::Left, true);
        screens.input(&input, left);
        assert_eq!(screens.screen(), Screen::Title, "a click is no action of the screens");
        input.set(KeyCode::Enter, true);
        for _ in 0..3 {
            assert_eq!(screens.input(&input, left), (false, Some([5.0, 6.0])), "held since the title");
            input.ticked();
        }
        assert!(screens.is_playing());
        input.set_mouse(MouseButton::Left, false);
        assert!(!screens.input(&input, left).0);
        input.set_mouse(MouseButton::Left, true);
        assert!(screens.input(&input, left).0, "a new click is the game's");
    }

    #[test]
    fn the_words_of_the_shown_screen_are_drawn_and_a_game_in_play_draws_nothing() {
        let screens = Screens::new(Labels { title: "STAR PICK".to_string(), ..Labels::default() });
        let texts = |screens: &Screens| {
            let mut overlay = Overlay::default();
            screens.draw(&mut overlay);
            overlay.texts().iter().map(|t| t.text.clone()).collect::<Vec<_>>()
        };
        assert_eq!(texts(&screens)[0], "STAR PICK");
        screens.act(Action::Confirm);
        assert!(texts(&screens).is_empty());
        screens.act(Action::Pause);
        assert_eq!(texts(&screens)[0], "PAUSED");
        screens.act(Action::Pause);
        screens.win();
        assert_eq!(texts(&screens)[0], "YOU WIN");
        screens.act(Action::Restart);
        screens.lose();
        assert_eq!(texts(&screens)[0], "GAME OVER");
    }

    #[test]
    fn every_default_word_has_a_glyph() {
        let labels = Labels::default();
        let mut overlay = Overlay::default();
        let paused_hint = labels.paused_hint.replace("{pause}", "P"); // as it is drawn
        for word in [&labels.title, &labels.title_hint, &labels.paused, &paused_hint, &labels.win, &labels.lose, &labels.end_hint] {
            overlay.text([0.0, 0.0], 14.0, [1.0; 4], word);
        }
        assert!(overlay.missing_glyphs().is_empty(), "{:?}", overlay.missing_glyphs());
    }

    fn with_saves(start: Screen) -> Screens {
        let screens = Screens::from_screen(start, Labels::default()).with_saves(&[("a", "SLOT 1"), ("b", "SLOT 2")], SaveWords::default());
        screens.0.borrow_mut().machine.saves.as_mut().unwrap().enabled = true;
        screens
    }

    /// Stands in for `serve_saves`: a used slot "b" and an empty slot "a".
    fn fill(screens: &Screens) {
        let info = crate::SaveInfo { slot: "b".into(), label: "LEVEL 2".into(), saved_at: 1, tick: 1, checksum: 1, game_version: 1, players: 1, tick_rate: 60 };
        let entry = crate::SaveEntry { slot: "b".into(), info: Ok(info) };
        let mut state = screens.0.borrow_mut();
        let (mode, menu) = state.machine.list().expect("a list is shown");
        menu.fill(mode, Ok(vec![entry]));
    }

    fn request(screens: &Screens) -> Option<Request> {
        screens.0.borrow_mut().machine.saves.as_mut().unwrap().request.take()
    }

    #[test]
    fn the_lists_open_from_the_screens_that_offer_them_and_go_back_there() {
        for start in [Screen::Title, Screen::Paused, Screen::Win, Screen::Lose] {
            let screens = with_saves(start);
            assert_eq!(screens.act(Action::Save), start == Screen::Paused, "{start:?}: only a game in progress is saved");
            screens.act(Action::Back);
            assert!(screens.act(Action::Load));
            assert_eq!(screens.screen(), Screen::Load);
            assert!(!screens.is_playing() && !screens.win() && !screens.act(Action::Restart), "{start:?}");
            assert!(screens.act(Action::Back));
            assert_eq!(screens.screen(), start);
            assert!(!screens.take_restart());
            screens.act(Action::Load);
            screens.resume();
            assert!(screens.is_playing() && !screens.take_restart(), "{start:?}: a loaded save closes the list");
        }
        let playing = with_saves(Screen::Playing);
        assert!(!playing.act(Action::Load) && !playing.act(Action::Save), "S and L are free keys in the game");
        let without = Screens::from_screen(Screen::Paused, Labels::default());
        assert!(!without.act(Action::Load) && !without.act(Action::Save), "no menu was asked for");
        let networked = with_saves(Screen::Paused);
        networked.0.borrow_mut().machine.saves.as_mut().unwrap().enabled = false;
        assert!(!networked.act(Action::Load) && !networked.act(Action::Save), "the run has no save slots");
    }

    #[test]
    fn one_press_of_a_key_with_two_actions_does_one_of_them() {
        // S opens the list from the pause screen and moves down inside it.
        let screens = with_saves(Screen::Paused);
        let press = |down: &[KeyCode]| screens.input(&keys(down), |_| ());
        press(&[KeyCode::KeyS]);
        assert_eq!(screens.screen(), Screen::Save);
        fill(&screens);
        press(&[KeyCode::KeyS]);
        press(&[]);
        press(&[KeyCode::Enter]);
        assert_eq!(request(&screens), Some(Request::Save("a".into())), "the press that opened the list did not move the cursor");
        press(&[KeyCode::KeyS]);
        press(&[KeyCode::Enter]);
        assert_eq!(request(&screens), None, "slot b is used: asked first");
        press(&[KeyCode::Enter]);
        assert_eq!(request(&screens), None, "a held key is not the second press");
        press(&[]);
        press(&[KeyCode::Enter]);
        assert_eq!(request(&screens), Some(Request::Save("b".into())));
    }

    #[test]
    fn a_pad_alone_saves_erases_and_goes_back() {
        let screens = with_saves(Screen::Paused);
        let mut input = InputContext::default();
        let mut tap = |button| {
            for down in [true, false] {
                input.apply_pad(PadEvent::Button { pad: 0, button, down });
                screens.input(&input, |_| ());
                input.ticked();
            }
        };
        tap(PadButton::West);
        assert_eq!(screens.screen(), Screen::Save);
        fill(&screens);
        tap(PadButton::DPadDown);
        tap(PadButton::West);
        assert_eq!(request(&screens), None);
        tap(PadButton::West);
        assert_eq!(request(&screens), Some(Request::Erase("b".into())), "west again: the button that opened the list erases here");
        tap(PadButton::West);
        tap(PadButton::East);
        assert_eq!(screens.screen(), Screen::Save, "the first back only takes the question back");
        tap(PadButton::East);
        assert_eq!(screens.screen(), Screen::Paused);

        screens.act(Action::Save);
        fill(&screens);
        for value in [-1.0, -1.0, 0.0] {
            input.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::LeftY, value });
            screens.input(&input, |_| ());
        }
        screens.act(Action::Erase);
        screens.act(Action::Erase);
        assert_eq!(request(&screens), Some(Request::Erase("b".into())), "the left stick moved one row, once");
    }

    #[test]
    fn the_key_that_loads_a_save_does_not_reach_the_loaded_game() {
        let screens = with_saves(Screen::Title);
        screens.act(Action::Load);
        fill(&screens);
        let space = keys(&[KeyCode::Space]);
        screens.input(&space, read);
        assert_eq!(request(&screens), Some(Request::Load("b".into())));
        screens.resume(); // what `on_load` of the game does
        assert_eq!(screens.input(&space, read), (0, false), "still the press of the menu");
        screens.input(&keys(&[]), read);
        assert_eq!(screens.input(&space, read), (0, true));
    }

    #[test]
    fn the_list_is_drawn_inside_the_window_and_its_hints_only_where_it_opens() {
        let words = |screens: &Screens, size: [f32; 2]| {
            let mut overlay = Overlay::default();
            overlay.set_screen_size(size);
            screens.draw(&mut overlay);
            assert!(overlay.missing_glyphs().is_empty(), "{:?}", overlay.missing_glyphs());
            for item in overlay.texts() {
                let [w, h] = overlay.measure(&item.text, item.size);
                assert!(item.pos[0] >= 0.0 && item.pos[0] + w <= size[0] && item.pos[1] + h <= size[1], "{item:?} in {size:?}");
            }
            overlay.texts().iter().map(|t| t.text.clone()).collect::<Vec<_>>()
        };
        let screens = with_saves(Screen::Paused);
        assert!(words(&screens, [1280.0, 720.0]).contains(&"S: SAVE   L: LOAD".to_string()));
        screens.act(Action::Save);
        fill(&screens);
        let shown = words(&screens, [1280.0, 720.0]);
        assert_eq!(shown[..2], ["SAVE GAME", "- SLOT 1   EMPTY -"]);
        assert!(shown[2].starts_with("SLOT 2   LEVEL 2   ") && shown[2].ends_with(" D AGO"), "{shown:?}");
        screens.act(Action::Down);
        screens.act(Action::Confirm);
        assert_eq!(words(&screens, [1280.0, 720.0]).last().unwrap(), "ENTER AGAIN: REPLACE THIS SAVE");
        let small = words(&screens, [360.0, 480.0]);
        assert!(small.iter().any(|t| t.starts_with("- SLOT 2") && t.ends_with("..")), "a long row is cut, not wrapped: {small:?}");

        let title = with_saves(Screen::Title);
        assert_eq!(words(&title, [1280.0, 720.0]).last().unwrap(), "L: LOAD");
        title.0.borrow_mut().machine.saves.as_mut().unwrap().enabled = false;
        assert_eq!(words(&title, [1280.0, 720.0]).last().unwrap(), "ENTER OR A: START");
    }

    fn with_sound(start: Screen) -> (Screens, crate::Audio) {
        let rows = [SoundRow::new(Volume::Master, "ALL"), SoundRow::new(Volume::Bus(Bus::Music), "MUSIC")];
        let screens = Screens::from_screen(start, Labels::default()).with_sound(&rows, SoundWords::default());
        let mut audio = crate::Audio::default();
        assert!(!screens.act(Action::Sound), "no view serves the screen yet");
        serve(&screens, &mut audio);
        (screens, audio)
    }

    fn serve(screens: &Screens, audio: &mut crate::Audio) {
        screens.0.borrow_mut().machine.sound.as_mut().unwrap().serve(audio);
    }

    #[test]
    fn the_volumes_open_from_every_screen_but_the_game_and_go_back_there() {
        for start in [Screen::Title, Screen::Paused, Screen::Win, Screen::Lose] {
            for leave in [Action::Back, Action::Pause] {
                let (screens, _) = with_sound(start);
                assert!(screens.act(Action::Sound));
                assert_eq!(screens.screen(), Screen::Sound);
                assert!(!screens.is_playing() && !screens.win() && !screens.act(Action::Restart) && !screens.act(Action::Load), "{start:?}");
                assert!(screens.act(Action::Confirm) && screens.screen() == Screen::Sound, "Enter mutes, it does not start the game");
                assert!(screens.act(leave));
                assert_eq!((screens.screen(), screens.take_restart()), (start, false));
            }
        }
        assert!(!with_sound(Screen::Playing).0.act(Action::Sound), "V is a free key in the game");
        assert!(!Screens::from_screen(Screen::Paused, Labels::default()).act(Action::Sound), "no screen was asked for");
    }

    #[test]
    fn keys_and_a_pad_turn_a_volume_one_step_per_press() {
        let (screens, mut audio) = with_sound(Screen::Paused);
        for key in [KeyCode::KeyV, KeyCode::KeyA, KeyCode::ArrowLeft, KeyCode::ArrowDown, KeyCode::ArrowLeft, KeyCode::Enter] {
            screens.input(&keys(&[key]), |_| ());
            screens.input(&keys(&[key]), |_| ());
            screens.input(&keys(&[]), |_| ());
        }
        serve(&screens, &mut audio);
        assert_eq!((audio.master_volume(), audio.bus_volume(Bus::Music), audio.is_bus_muted(Bus::Music)), (0.8, 0.9, true));
        screens.act(Action::Back);

        let mut input = InputContext::default();
        let mut tap = |button| {
            for down in [true, false] {
                input.apply_pad(PadEvent::Button { pad: 0, button, down });
                screens.input(&input, |_| ());
                input.ticked();
            }
        };
        tap(PadButton::RightBumper);
        assert_eq!(screens.screen(), Screen::Sound);
        tap(PadButton::DPadRight);
        tap(PadButton::DPadRight);
        for value in [-1.0, -1.0, 0.0] {
            input.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::LeftX, value });
            screens.input(&input, |_| ());
        }
        serve(&screens, &mut audio);
        assert_eq!(audio.master_volume(), 0.9, "two up, one down with the stick");
        input.apply_pad(PadEvent::Button { pad: 0, button: PadButton::East, down: true });
        screens.input(&input, |_| ());
        assert_eq!(screens.screen(), Screen::Paused);
    }

    #[test]
    fn the_volumes_are_drawn_inside_the_window_and_the_hint_where_they_open() {
        let (screens, mut audio) = with_sound(Screen::Paused);
        audio.set_master_volume(0.4);
        audio.set_bus_muted(Bus::Music, true);
        serve(&screens, &mut audio);
        let mut overlay = Overlay::default();
        overlay.set_screen_size([1280.0, 720.0]);
        screens.draw(&mut overlay);
        assert_eq!(overlay.texts().last().unwrap().text, "V: SOUND");
        screens.act(Action::Sound);
        for size in [[1280.0, 720.0], [360.0, 480.0]] {
            let mut overlay = Overlay::default();
            overlay.set_screen_size(size);
            screens.draw(&mut overlay);
            assert!(overlay.missing_glyphs().is_empty(), "{:?}", overlay.missing_glyphs());
            let texts: Vec<_> = overlay.texts().iter().map(|t| t.text.as_str()).collect();
            assert_eq!(texts[..4], ["SOUND", "-", "ALL", "40%"]);
            assert!(texts.contains(&"OFF"), "{texts:?}");
            for item in overlay.texts() {
                let [w, h] = overlay.measure(&item.text, item.size);
                assert!(item.pos[0] >= 0.0 && item.pos[0] + w <= size[0] && item.pos[1] + h <= size[1], "{item:?} in {size:?}");
            }
            // The name, the bar and the value of a row do not overlap.
            let (name, value, back, fill) = (&overlay.texts()[2], &overlay.texts()[3], overlay.panels()[1].0, overlay.panels()[2].0);
            assert!(name.pos[0] + overlay.measure(&name.text, name.size)[0] < back.x && back.x + back.w < value.pos[0], "{size:?}");
            assert!(back.x == fill.x && (fill.w / back.w - 0.4).abs() < 0.001, "{fill:?} in {back:?}");
        }
    }

    const WINDOWED: crate::views::Picture = crate::views::Picture { fullscreen: Some(false), quality: Some(crate::Quality::High), vsync: Some(true), limit: Some(crate::frame_limit::FrameLimit::NONE) };

    /// Screens whose graphics screen a view served once, in a window with sharp pictures.
    fn with_graphics(start: Screen) -> Screens {
        let screens = Screens::from_screen(start, Labels::default()).with_graphics(GraphicsWords::default());
        serve_graphics(&screens);
        screens
    }

    /// Stands in for `Screens::serve_graphics` in a run that refuses every change.
    fn serve_graphics(screens: &Screens) -> crate::views::Picture {
        screens.0.borrow_mut().machine.graphics.as_mut().unwrap().serve(WINDOWED)
    }

    #[test]
    fn the_graphics_screen_opens_with_a_key_or_a_pad_and_goes_back_where_it_came_from() {
        for start in [Screen::Title, Screen::Paused, Screen::Win, Screen::Lose] {
            for leave in [Action::Back, Action::Pause] {
                let screens = with_graphics(start);
                screens.input(&keys(&[KeyCode::KeyG]), |_| ());
                assert_eq!((screens.screen(), screens.is_paused()), (Screen::Graphics, start == Screen::Paused));
                assert!(!screens.act(Action::Restart) && screens.act(leave));
                assert_eq!((screens.screen(), screens.take_restart()), (start, false));
            }
        }
        assert!(!with_graphics(Screen::Playing).act(Action::Graphics), "G is a free key in the game");
        let unserved = Screens::from_screen(Screen::Paused, Labels::default()).with_graphics(GraphicsWords::default());
        assert!(!unserved.act(Action::Graphics) && !Screens::default().act(Action::Graphics));

        let screens = with_graphics(Screen::Paused);
        let mut input = InputContext::default();
        for button in [PadButton::LeftStick, PadButton::DPadUp, PadButton::DPadLeft] {
            for down in [true, false] {
                input.apply_pad(PadEvent::Button { pad: 0, button, down });
                screens.input(&input, |_| ());
            }
        }
        assert_eq!(serve_graphics(&screens), crate::views::Picture { quality: Some(crate::Quality::Medium), ..Default::default() });
    }

    #[test]
    fn the_graphics_screen_is_worked_with_clicks_and_fits_a_small_window() {
        let screens = with_graphics(Screen::Paused);
        click(&screens, "G: GRAPHICS");
        assert_eq!(screens.screen(), Screen::Graphics);
        for size in [[1280.0, 720.0], [640.0, 480.0], [360.0, 480.0]] {
            let mut overlay = Overlay::default();
            overlay.set_screen_size(size);
            screens.draw(&mut overlay);
            assert!(overlay.missing_glyphs().is_empty(), "{:?}", overlay.missing_glyphs());
            let texts: Vec<_> = overlay.texts().iter().map(|t| t.text.as_str()).collect();
            if size[0] >= 640.0 {
                assert_eq!(texts[..10], ["GRAPHICS", "-", "FULL SCREEN", "OFF", "VSYNC", "ON", "FPS LIMIT", "OFF", "QUALITY", "HIGH"]);
            }
            for item in overlay.texts() {
                let [w, h] = overlay.measure(&item.text, item.size);
                assert!(item.pos[0] >= 0.0 && item.pos[0] + w <= size[0] && item.pos[1] + h <= size[1], "{item:?} in {size:?}");
            }
        }
        click(&screens, "FULL SCREEN");
        assert_eq!(serve_graphics(&screens).fullscreen, Some(true));
        click(&screens, "QUALITY");
        assert_eq!(serve_graphics(&screens).quality, None, "the first click only moves the cursor");
        click(&screens, "QUALITY");
        assert_eq!(serve_graphics(&screens).quality, Some(crate::Quality::Medium));
        click(&screens, "BACK");
        assert_eq!(screens.screen(), Screen::Paused);
    }

    #[test]
    fn the_start_menu_is_asked_for_with_a_pad_or_a_click_from_every_screen_but_the_game() {
        let on = |start: Screen, enabled: bool| {
            let screens = Screens::from_screen(start, Labels::default()).with_graphics(GraphicsWords::default()).with_start_menu("LEFT TRIGGER: START MENU");
            serve_graphics(&screens);
            screens.0.borrow_mut().machine.start_menu.as_mut().unwrap().enabled = enabled;
            screens
        };
        // Stands in for `Screens::serve_start_menu`.
        let asked = |screens: &Screens| std::mem::take(&mut screens.0.borrow_mut().machine.start_menu.as_mut().unwrap().asked);
        let mut trigger = InputContext::default();
        trigger.apply_pad(PadEvent::Button { pad: 1, button: PadButton::LeftTrigger, down: true });
        for start in [Screen::Title, Screen::Paused, Screen::Win, Screen::Lose] {
            let screens = on(start, true);
            screens.input(&trigger, |_| ());
            assert!(asked(&screens), "{start:?}");
            screens.input(&trigger, |_| ());
            assert!(!asked(&screens), "still down");
            assert_eq!((screens.screen(), screens.take_restart()), (start, false));
            click(&screens, "START MENU");
            assert!(asked(&screens), "a click on {start:?}");
        }
        for (start, enabled) in [(Screen::Playing, true), (Screen::Graphics, true), (Screen::Paused, false)] {
            let screens = on(start, enabled);
            screens.input(&trigger, |_| ());
            assert!(!asked(&screens), "{start:?}");
            let mut overlay = Overlay::default();
            overlay.set_screen_size([1280.0, 720.0]);
            screens.draw(&mut overlay);
            assert!(!overlay.texts().iter().any(|item| item.text.contains("START MENU")), "{start:?}");
        }
        assert!(!Screens::from_screen(Screen::Paused, Labels::default()).act(Action::StartMenu));
    }

    #[test]
    fn a_player_can_pause_with_the_graphics_key_only_while_there_is_no_graphics_screen() {
        for (graphics, pause) in [(false, KeyCode::KeyG), (true, KeyCode::KeyP)] {
            let mut screens = Screens::from_screen(Screen::Paused, Labels::default()).with_keys(&[KeyRow::pause(KeyCode::KeyP, "PAUSE")], KeyWords::default());
            if graphics {
                screens = screens.with_graphics(GraphicsWords::default());
            }
            for key in [KeyCode::KeyC, KeyCode::Enter, KeyCode::KeyG] {
                screens.input(&keys(&[key]), |_| ());
                screens.input(&keys(&[]), |_| ());
            }
            assert_eq!(screens.key(KeyCode::KeyP), pause);
        }
    }

    #[test]
    fn the_mouse_screen_opens_and_changes_what_the_game_reads() {
        let with_mouse = |start| Screens::from_screen(start, Labels::default()).with_mouse(MouseWords::default());
        for start in [Screen::Title, Screen::Paused, Screen::Win, Screen::Lose] {
            for leave in [Action::Back, Action::Pause] {
                let screens = with_mouse(start);
                assert!(screens.act(Action::Mouse) && screens.screen() == Screen::Mouse);
                assert!(!screens.act(Action::Restart) && !screens.act(Action::Confirm), "{start:?}");
                assert!(screens.act(leave));
                assert_eq!((screens.screen(), screens.take_restart()), (start, false));
            }
        }
        assert!(!with_mouse(Screen::Playing).act(Action::Mouse), "M is a free key in the game");
        assert!(!Screens::from_screen(Screen::Paused, Labels::default()).act(Action::Mouse), "no screen was asked for");

        // The keys of the player change at the same time, and a held key that is hidden takes the other way through `input`.
        let screens = with_mouse(Screen::Paused).with_keys(&[KeyRow::new(KeyCode::KeyW, "UP"), KeyRow::new(KeyCode::KeyI, "USE")], KeyWords::default());
        for key in [KeyCode::KeyC, KeyCode::Enter, KeyCode::KeyI, KeyCode::Backspace, KeyCode::KeyM, KeyCode::ArrowRight, KeyCode::KeyD] {
            screens.input(&keys(&[key]), |_| ());
            screens.input(&keys(&[]), |_| ());
        }
        assert_eq!(screens.screen(), Screen::Mouse);
        screens.act(Action::Back);
        let mut input = keys(&[KeyCode::KeyP, KeyCode::KeyI]);
        input.add_motion([10.0, 5.0]);
        let read = || screens.input(&input, |input| (input.mouse_motion(), input.held(KeyCode::KeyW)));
        assert_eq!(read(), ([12.0, 6.0], true), "the frame that closes the pause");
        assert_eq!(read(), ([12.0, 6.0], true));
    }

    #[test]
    fn a_pad_alone_opens_the_rows_of_the_stick_and_changes_them() {
        use crate::gamepad::PadEvent;
        let screens = Screens::from_screen(Screen::Paused, Labels::default()).with_mouse(MouseWords::with_stick());
        let shown = |screens: &Screens| picture(screens).texts().iter().map(|t| t.text.clone()).collect::<Vec<_>>();
        let push = |button| {
            let mut input = InputContext::default();
            for down in [true, false] {
                input.apply_pad(PadEvent::Button { pad: 0, button, down });
                screens.input(&input, |_| ());
                input.ticked();
            }
            screens.input(&input, |_| ());
        };
        push(PadButton::RightStick);
        assert_eq!(screens.screen(), Screen::Mouse);
        let rows = ["MOUSE AND STICK", "-", "MOUSE SPEED", "100%", "MOUSE: FLIP UP DOWN", "OFF", "STICK SPEED", "100%", "STICK: FLIP UP DOWN", "OFF"];
        assert_eq!(shown(&screens)[..10], rows, "no name is cut");
        for button in [PadButton::DPadDown, PadButton::DPadDown, PadButton::DPadLeft, PadButton::DPadDown, PadButton::South] {
            push(button);
        }
        assert_eq!(shown(&screens)[5..10], ["STICK SPEED", "90%", "-", "STICK: FLIP UP DOWN", "ON"]);
        // The bar of the stick is not the bar of the mouse.
        let bar = picture(&screens).panels()[3].0;
        press(&screens, [bar.x + bar.w * 0.5, bar.y + 2.0], MouseButton::Left);
        let text = shown(&screens);
        assert_eq!((text[2].as_str(), text[7].as_str()), ("100%", "150%"), "{text:?}");
        push(PadButton::East);
        assert_eq!(screens.screen(), Screen::Paused);
        for size in [[1280.0, 720.0], [640.0, 480.0]] {
            for action in [Action::Mouse, Action::Back] {
                let mut overlay = Overlay::default();
                overlay.set_screen_size(size);
                screens.draw(&mut overlay);
                for item in overlay.texts() {
                    let [w, h] = overlay.measure(&item.text, item.size);
                    assert!(item.pos[0] >= 0.0 && item.pos[0] + w <= size[0] && item.pos[1] + h <= size[1], "{item:?} in {size:?}");
                }
                screens.act(action);
            }
        }
    }

    #[test]
    fn clicks_and_the_wheel_change_the_mouse_and_it_is_drawn_inside_the_window() {
        let screens = Screens::from_screen(Screen::Paused, Labels::default()).with_mouse(MouseWords::default());
        let shown = |screens: &Screens| picture(screens).texts().iter().map(|t| t.text.clone()).collect::<Vec<_>>();
        click(&screens, "M: MOUSE");
        let text = shown(&screens);
        assert_eq!(text[..6], ["MOUSE", "-", "SPEED", "100%", "FLIP UP DOWN", "OFF"]);
        let bar = picture(&screens).panels()[1].0;
        press(&screens, [bar.x + bar.w * 0.5, bar.y + 2.0], MouseButton::Left);
        assert_eq!(shown(&screens)[3], "150%");
        click(&screens, "FLIP UP DOWN");
        assert_eq!(shown(&screens)[5], "OFF", "the first click chooses the row");
        click(&screens, "FLIP UP DOWN");
        assert_eq!(shown(&screens)[5], "ON");
        click(&screens, "X: DEFAULTS");
        assert_eq!(shown(&screens)[1..6], ["SPEED", "100%", "-", "FLIP UP DOWN", "OFF"]);
        click(&screens, "BACKSPACE: BACK");
        assert_eq!(screens.screen(), Screen::Paused);
        screens.act(Action::Mouse);
        screens.act(Action::Down);
        let mut input = InputContext::default();
        wheel(&screens, &mut input, 1.0);
        assert_eq!(shown(&screens)[1..3], ["-", "SPEED"]);
        assert_eq!(shown(&screens)[3], "100%", "the wheel chooses a row, it changes no value");
        for size in [[1280.0, 720.0], [360.0, 480.0]] {
            let mut overlay = Overlay::default();
            overlay.set_screen_size(size);
            screens.draw(&mut overlay);
            assert!(overlay.missing_glyphs().is_empty(), "{:?}", overlay.missing_glyphs());
            for item in overlay.texts() {
                let [w, h] = overlay.measure(&item.text, item.size);
                assert!(item.pos[0] >= 0.0 && item.pos[0] + w <= size[0] && item.pos[1] + h <= size[1], "{item:?} in {size:?}");
            }
        }
        screens.act(Action::Pause);
        assert_eq!(screens.screen(), Screen::Paused);
    }

    #[test]
    fn the_words_are_centered_on_the_window_and_the_hint_sits_below_the_heading() {
        let screens = Screens::new(Labels { title: "ABCD".to_string(), title_hint: "AB".to_string(), ..Labels::default() });
        let mut overlay = Overlay::default();
        overlay.set_screen_size([800.0, 600.0]);
        screens.draw(&mut overlay);

        let [head, hint] = [&overlay.texts()[0], &overlay.texts()[1]];
        // The bitmap font: 6 pixels per font pixel, so "ABCD" at 56 is 4 * 48 = 192 pixels wide, "AB" at 21 is 2 * 18 = 36.
        assert_eq!(head.pos[0], (800.0 - 192.0) / 2.0);
        assert_eq!(hint.pos[0], (800.0 - 36.0) / 2.0);
        assert!(hint.pos[1] > head.pos[1] + 56.0, "the hint is below the heading");
        assert!(head.pos[1] > 100.0 && head.pos[1] < 300.0, "in the upper middle: {}", head.pos[1]);
    }

    #[test]
    fn a_heading_wider_than_the_window_wraps_and_the_hint_follows_the_last_line() {
        let screens = Screens::new(Labels { title: "가나다라마바사아자차".to_string(), title_hint: "AB".to_string(), ..Labels::default() });
        let mut overlay = Overlay::default();
        overlay.set_screen_size([400.0, 300.0]);
        screens.draw(&mut overlay);

        // 400 - 2 * 48 = 304 pixels of text width, 48 per character at size 56: six per line.
        let lines: Vec<&str> = overlay.texts().iter().map(|t| t.text.as_str()).collect();
        assert_eq!(lines, ["가나다라마바", "사아자차", "AB"]);
        let ys: Vec<f32> = overlay.texts().iter().map(|t| t.pos[1]).collect();
        assert!(ys[0] < ys[1] && ys[1] < ys[2]);
    }

    /// Screens with a key screen for W and Space, shown from `start`.
    fn with_keys(start: Screen) -> Screens {
        Screens::from_screen(start, Labels::default()).with_keys(&[KeyRow::new(KeyCode::KeyW, "UP"), KeyRow::new(KeyCode::Space, "JUMP")], KeyWords::default())
    }

    #[test]
    fn a_player_gives_a_new_key_to_a_row_and_the_game_reads_it_as_its_own() {
        let screens = with_keys(Screen::Paused);
        let up = |input: &InputContext| input.stick(&crate::KeyLayout::WASD).y;
        let tap = |key: KeyCode| {
            let seen = screens.input(&keys(&[key]), up);
            screens.input(&keys(&[]), up);
            seen
        };
        tap(KeyCode::KeyC);
        assert_eq!(screens.screen(), Screen::Keys);
        tap(KeyCode::Enter);
        // S moves in a list, V opens the volumes and Enter confirms: here they are only keys. P is refused.
        tap(KeyCode::KeyP);
        assert_eq!((screens.screen(), screens.key(KeyCode::KeyW)), (Screen::Keys, KeyCode::KeyW));
        tap(KeyCode::ArrowDown);
        assert_eq!((screens.key(KeyCode::KeyW), screens.key_name(KeyCode::KeyW).as_str()), (KeyCode::ArrowDown, "DOWN"));
        // The answer did not move the cursor: the same row is asked again.
        tap(KeyCode::Enter);
        tap(KeyCode::Enter);
        assert_eq!(screens.key(KeyCode::KeyW), KeyCode::Enter);
        assert_eq!(screens.key(KeyCode::Space), KeyCode::Space);
        tap(KeyCode::Backspace);
        assert_eq!(screens.screen(), Screen::Paused);
        // Enter resumes, and that press is not a move although Enter is the key for up now.
        assert_eq!(screens.input(&keys(&[KeyCode::Enter]), up), 0);
        assert!(screens.is_playing());
        assert_eq!(screens.input(&keys(&[KeyCode::Enter]), up), 0, "still the press that closed the menu");
        assert_eq!(screens.input(&keys(&[]), up), 0);
        assert_eq!((tap(KeyCode::Enter), tap(KeyCode::KeyW)), (1, 0));
    }

    #[test]
    fn backspace_and_the_east_button_take_the_question_back_before_the_screen_closes() {
        let screens = with_keys(Screen::Title);
        let mut input = InputContext::default();
        let mut tap = |button: PadButton| {
            for down in [true, false] {
                input.apply_pad(PadEvent::Button { pad: 0, button, down });
                screens.input(&input, |_| ());
                input.ticked();
            }
        };
        tap(PadButton::LeftBumper);
        tap(PadButton::South);
        assert!(screens.0.borrow_mut().machine.asking().is_some());
        tap(PadButton::DPadDown);
        tap(PadButton::East);
        assert!(screens.screen() == Screen::Keys && screens.0.borrow_mut().machine.asking().is_none());
        tap(PadButton::East);
        assert_eq!(screens.screen(), Screen::Title);
        for key in [KeyCode::KeyC, KeyCode::Enter, KeyCode::Backspace] {
            screens.input(&keys(&[key]), |_| ());
            screens.input(&keys(&[]), |_| ());
        }
        assert_eq!((screens.screen(), screens.key(KeyCode::KeyW)), (Screen::Keys, KeyCode::KeyW), "one Backspace, one step back");
    }

    #[test]
    fn a_pad_alone_gives_a_new_button_to_a_row() {
        let rows = [KeyRow::new(KeyCode::Space, "JUMP"), KeyRow::pad(PadButton::South, "PAD JUMP")];
        let screens = Screens::from_screen(Screen::Paused, Labels::default()).with_keys(&rows, KeyWords::default());
        let mut input = InputContext::default();
        // What the game sees while the button is held for two frames.
        let mut tap = |button: PadButton| {
            input.apply_pad(PadEvent::Button { pad: 0, button, down: true });
            let seen = [(); 2].map(|_| screens.input(&input, |i| i.pad_stick(0).action));
            input.ticked();
            input.apply_pad(PadEvent::Button { pad: 0, button, down: false });
            screens.input(&input, |_| ());
            seen
        };
        for button in [PadButton::LeftBumper, PadButton::DPadDown, PadButton::South] {
            tap(button);
        }
        assert!(screens.0.borrow().machine.keys.as_ref().unwrap().asks_for_button());
        tap(PadButton::Start);
        assert_eq!((screens.screen(), screens.button(PadButton::South)), (Screen::Keys, PadButton::South), "Start keeps the old button");
        // East goes back in a menu. Here it is the answer, and the screen stays.
        tap(PadButton::South);
        tap(PadButton::East);
        assert_eq!((screens.screen(), screens.button_name(PadButton::South).as_str()), (Screen::Keys, "PAD B"));
        // The menus keep their buttons: East leaves the screen and South resumes.
        tap(PadButton::East);
        assert_eq!(screens.screen(), Screen::Paused);
        assert_eq!(tap(PadButton::South), [false; 2]);
        assert!(screens.is_playing());
        assert_eq!((tap(PadButton::East), tap(PadButton::South)), ([true; 2], [false; 2]));
        tap(PadButton::Start);
        assert_eq!(screens.screen(), Screen::Paused);
    }

    #[test]
    fn the_keys_are_drawn_inside_the_window_and_the_hint_where_they_open() {
        let screens = with_keys(Screen::Paused);
        let texts = |screens: &Screens, size: [f32; 2]| {
            let mut overlay = Overlay::default();
            overlay.set_screen_size(size);
            screens.draw(&mut overlay);
            assert!(overlay.missing_glyphs().is_empty(), "{:?}", overlay.missing_glyphs());
            for item in overlay.texts() {
                let [w, h] = overlay.measure(&item.text, item.size);
                assert!(item.pos[0] >= 0.0 && item.pos[0] + w <= size[0] && item.pos[1] + h <= size[1], "{item:?} in {size:?}");
            }
            overlay.texts().iter().map(|t| t.text.clone()).collect::<Vec<_>>()
        };
        assert_eq!(texts(&screens, [1280.0, 720.0]).last().unwrap(), "C: KEYS");
        screens.act(Action::Keys);
        assert_eq!(texts(&screens, [1280.0, 720.0])[..6], ["KEYS", "-", "UP", "W", "JUMP", "SPACE"]);
        texts(&screens, [360.0, 480.0]);
        screens.act(Action::Confirm);
        assert_eq!(texts(&screens, [1280.0, 720.0])[3], "PRESS A KEY");
        texts(&screens, [360.0, 480.0]);
        let pad = Screens::from_screen(Screen::Paused, Labels::default()).with_keys(&[KeyRow::pad(PadButton::LeftBumper, "PAD JUMP")], KeyWords::default());
        pad.act(Action::Keys);
        for shown in ["LEFT BUMPER", "PRESS A BUTTON"] {
            assert_eq!(texts(&pad, [1280.0, 720.0])[3], shown);
            texts(&pad, [360.0, 480.0]);
            pad.act(Action::Confirm);
        }
        // Without rows there is nothing to open and no hint.
        let none = Screens::from_screen(Screen::Paused, Labels::default());
        assert!(!none.act(Action::Keys));
    }

    const WINDOW: [f32; 2] = [1280.0, 720.0];

    fn picture(screens: &Screens) -> Overlay {
        let mut overlay = Overlay::default();
        overlay.set_screen_size(WINDOW);
        screens.draw(&mut overlay);
        overlay
    }

    #[test]
    fn a_window_twice_as_large_shows_every_screen_twice_as_large_and_a_small_one_keeps_the_sizes() {
        let drawn = |screens: &Screens, size: [f32; 2]| {
            let mut overlay = Overlay::default();
            overlay.set_screen_size(size);
            screens.draw(&mut overlay);
            overlay
        };
        let list = with_saves(Screen::Paused);
        list.act(Action::Save);
        fill(&list);
        let (sound, mut audio) = with_sound(Screen::Paused);
        serve(&sound, &mut audio);
        sound.act(Action::Sound);
        let mouse = Screens::from_screen(Screen::Paused, Labels::default()).with_mouse(MouseWords::default());
        mouse.act(Action::Mouse);
        let graphics = with_graphics(Screen::Paused);
        graphics.act(Action::Graphics);
        for screens in [with_saves(Screen::Title), with_keys(Screen::Paused), list, sound, with_keys(Screen::Keys), mouse, graphics] {
            let [one, two] = [1.0, 2.0].map(|by| drawn(&screens, WINDOW.map(|side| side * by)));
            assert!(!one.texts().is_empty() && one.texts().len() == two.texts().len());
            let near = |a: f32, b: f32| (a * 2.0 - b).abs() < 0.01;
            for (a, b) in one.texts().iter().zip(two.texts()) {
                assert!(a.text == b.text && near(a.size, b.size) && near(a.pos[0], b.pos[0]) && near(a.pos[1], b.pos[1]), "{a:?} {b:?}");
            }
            for ((a, _), (b, _)) in one.panels().iter().zip(two.panels()) {
                assert!(near(a.x, b.x) && near(a.y, b.y) && near(a.w, b.w) && near(a.h, b.h), "{a:?} {b:?}");
            }
            let small = drawn(&screens, [640.0, 480.0]);
            assert_eq!(small.texts()[0].size, one.texts()[0].size, "a small window has the sizes of a middle one");
        }
    }

    #[test]
    fn a_click_in_a_large_window_finds_the_larger_words_and_bars() {
        let (screens, mut audio) = with_sound(Screen::Paused);
        let large = |screens: &Screens| {
            let mut overlay = Overlay::default();
            overlay.set_screen_size([3840.0, 2160.0]);
            screens.draw(&mut overlay);
            overlay
        };
        serve(&screens, &mut audio);
        let hint = large(&screens).texts().last().unwrap().clone();
        assert_eq!((hint.text.as_str(), hint.size), ("V: SOUND", 63.0));
        press(&screens, [hint.pos[0] + 5.0, hint.pos[1] + 60.0], MouseButton::Left);
        assert_eq!(screens.screen(), Screen::Sound);
        let bar = large(&screens).panels()[1].0;
        assert_eq!(bar.h, 63.0);
        press(&screens, [bar.x + bar.w * 0.3, bar.y + 60.0], MouseButton::Left);
        serve(&screens, &mut audio);
        assert_eq!(audio.master_volume(), 0.3);
    }

    /// The middle of `part` in the picture of `screens`.
    fn place(screens: &Screens, part: &str) -> [f32; 2] {
        let overlay = picture(screens);
        let item = overlay.texts().iter().find(|item| item.text.contains(part)).unwrap_or_else(|| panic!("no {part:?} in {:?}", overlay.texts()));
        let before = &item.text[..item.text.find(part).unwrap()];
        let [skip, wide] = [before, part].map(|text| overlay.measure(text, item.size)[0]);
        [item.pos[0] + skip + wide / 2.0, item.pos[1] + item.size / 2.0]
    }

    /// A press and a release of `button` at `at`, one tick each.
    fn press(screens: &Screens, at: [f32; 2], button: MouseButton) {
        let mut input = InputContext::default();
        input.move_pointer(Some(at));
        input.set_mouse(button, true);
        let seen = screens.input(&input, |input| u8::from(input.mouse_held(button)));
        assert_eq!(seen, 0, "the game must not see the click");
        input.ticked();
        input.set_mouse(button, false);
        screens.input(&input, |_| 0);
    }

    fn click(screens: &Screens, part: &str) {
        press(screens, place(screens, part), MouseButton::Left);
    }

    #[test]
    fn a_click_on_a_hint_does_what_it_says() {
        let screens = Screens::default();
        press(&screens, place(&screens, "ORRERY"), MouseButton::Left);
        assert_eq!(screens.screen(), Screen::Title, "the heading is no button");
        click(&screens, "START");
        assert!(screens.is_playing() && screens.take_restart());
        screens.act(Action::Pause);
        click(&screens, "RESUME");
        assert!(screens.is_playing() && !screens.take_restart());
        screens.act(Action::Pause);
        click(&screens, "RESTART");
        assert!(screens.is_playing() && screens.take_restart());
        screens.win();
        click(&screens, "PLAY AGAIN");
        assert!(screens.is_playing() && screens.take_restart());
    }

    #[test]
    fn a_button_held_since_the_game_or_a_picture_of_another_screen_is_no_click() {
        let screens = Screens::playing(Labels::default());
        screens.lose();
        let at = place(&screens, "PLAY AGAIN");
        screens.resume();
        let mut input = InputContext::default();
        input.move_pointer(Some(at));
        input.set_mouse(MouseButton::Left, true);
        assert!(screens.input(&input, |input| input.mouse_held(MouseButton::Left)), "firing in the game");
        screens.lose();
        picture(&screens);
        screens.input(&input, |_| 0);
        assert_eq!(screens.screen(), Screen::Lose, "still the shot of the game");

        // The end screen is up, but the player has not seen it yet: the last picture was the pause.
        screens.resume();
        screens.act(Action::Pause);
        let at = place(&screens, "RESTART");
        screens.resume();
        screens.lose();
        press(&screens, at, MouseButton::Left);
        assert_eq!(screens.screen(), Screen::Lose);
    }

    #[test]
    fn a_click_chooses_a_slot_and_the_question_needs_a_second_one() {
        let screens = with_saves(Screen::Paused);
        let request = |screens: &Screens| screens.0.borrow_mut().machine.saves.as_mut().unwrap().request.take();
        click(&screens, "S: SAVE");
        assert_eq!(screens.screen(), Screen::Save);
        fill(&screens);
        click(&screens, "SLOT 2");
        assert_eq!(request(&screens), None, "the first click only moves the cursor");
        assert!(picture(&screens).texts().iter().any(|t| t.text.starts_with("- SLOT 2")));
        click(&screens, "SLOT 2");
        assert_eq!(request(&screens), None, "the slot is used");
        click(&screens, "REPLACE");
        assert!(matches!(request(&screens), Some(Request::Save(_))));
        click(&screens, "X: ERASE");
        assert_eq!(request(&screens), None);
        click(&screens, "X AGAIN");
        assert!(matches!(request(&screens), Some(Request::Erase(_))));
        click(&screens, "X: ERASE");
        click(&screens, "SLOT 1");
        assert!(picture(&screens).texts().last().unwrap().text.starts_with("UP DOWN"), "another row takes the question back");
        click(&screens, "BACK");
        assert_eq!(screens.screen(), Screen::Paused);
        click(&screens, "L: LOAD");
        assert_eq!(screens.screen(), Screen::Load);
        press(&screens, [1.0, 1.0], MouseButton::Right);
        assert_eq!(screens.screen(), Screen::Paused, "the right button goes back");
        press(&screens, [1.0, 1.0], MouseButton::Right);
        assert_eq!(screens.screen(), Screen::Paused, "but does not close the pause");
    }

    #[test]
    fn a_click_on_the_bar_sets_the_volume() {
        let (screens, mut audio) = with_sound(Screen::Paused);
        serve(&screens, &mut audio);
        click(&screens, "V: SOUND");
        assert_eq!(screens.screen(), Screen::Sound);
        let bar = picture(&screens).panels()[1].0;
        for (along, volume) in [(0.01, 0.0), (0.52, 0.5), (0.3, 0.3), (0.99, 1.0)] {
            picture(&screens);
            press(&screens, [bar.x + bar.w * along, bar.y + 1.0], MouseButton::Left);
            serve(&screens, &mut audio);
            assert_eq!(audio.master_volume(), volume);
        }
        // The name of the row with the cursor mutes it.
        click(&screens, "ALL");
        serve(&screens, &mut audio);
        assert_eq!(audio.master_volume(), 0.0);
        click(&screens, "BACK");
        assert_eq!(screens.screen(), Screen::Paused);
    }

    /// One frame in which the mouse is at `at`, and the picture that follows.
    fn hold(screens: &Screens, input: &mut InputContext, at: Option<[f32; 2]>) {
        input.move_pointer(at);
        assert_eq!(screens.input(input, |_| 1), 0, "the game must not see the drag");
        picture(screens);
    }

    #[test]
    fn a_held_bar_follows_the_mouse_until_it_is_let_go() {
        let (screens, mut audio) = with_sound(Screen::Paused);
        click(&screens, "V: SOUND");
        let [_, bar, _, other, ..] = picture(&screens).panels().iter().map(|panel| panel.0).collect::<Vec<_>>()[..] else { panic!() };
        let on = |along: f32, y: f32| Some([bar.x + bar.w * along, y]);
        let mut volume = |input: &mut InputContext, at| {
            hold(&screens, input, at);
            serve(&screens, &mut audio);
            [audio.master_volume(), audio.bus_volume(Bus::Music)]
        };
        let mut input = InputContext::default();
        // A button that went down beside the bars pulls none.
        hold(&screens, &mut input, on(0.5, 2.0));
        input.set_mouse(MouseButton::Left, true);
        assert_eq!(volume(&mut input, on(0.5, 2.0)), [1.0, 1.0]);
        assert_eq!(volume(&mut input, on(0.5, bar.y)), [1.0, 1.0]);
        input.ticked();
        input.set_mouse(MouseButton::Left, false);
        volume(&mut input, on(0.5, bar.y));

        input.set_mouse(MouseButton::Left, true);
        assert_eq!(volume(&mut input, on(0.5, bar.y)), [0.5, 1.0]);
        assert_eq!(volume(&mut input, on(0.3, other.y)), [0.3, 1.0], "over the other row it is still the first bar");
        assert_eq!(volume(&mut input, on(-3.0, bar.y)), [0.0, 1.0], "past the end");
        assert_eq!(volume(&mut input, on(0.7, 700.0)), [0.7, 1.0]);
        assert_eq!(volume(&mut input, None), [0.7, 1.0], "outside the window");
        assert_eq!(volume(&mut input, on(9.0, bar.y)), [1.0, 1.0]);
        screens.act(Action::Left);
        assert_eq!(volume(&mut input, on(9.0, bar.y)), [0.9, 1.0], "a mouse at rest does not take a key press back");
        input.ticked();
        input.set_mouse(MouseButton::Left, false);
        assert_eq!(volume(&mut input, on(0.2, bar.y)), [0.9, 1.0], "let go");
        assert_eq!(volume(&mut input, on(0.4, bar.y)), [0.9, 1.0]);

        // The screen closes under the held button: the next one that opens has no held bar.
        input.set_mouse(MouseButton::Left, true);
        assert_eq!(volume(&mut input, on(0.4, bar.y)), [0.4, 1.0]);
        screens.act(Action::Back);
        volume(&mut input, on(0.5, bar.y));
        screens.act(Action::Sound);
        volume(&mut input, on(0.6, bar.y));
        assert_eq!(volume(&mut input, on(0.7, bar.y)), [0.4, 1.0]);
    }

    #[test]
    fn a_pulled_mouse_speed_is_written_once_when_it_is_let_go() {
        let path = std::env::temp_dir().join(format!("orr_app_drag_{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let screens = Screens::from_screen(Screen::Paused, Labels::default()).with_mouse(MouseWords::default());
        screens.remember_mouse_in(Place::File(path.clone())).unwrap();
        let speed = || std::fs::read_to_string(&path).ok().map(|text| text.lines().nth(1).unwrap().to_string());
        for (leave, want) in [(false, "speed 240"), (true, "speed 60")] {
            screens.act(Action::Mouse);
            let bar = picture(&screens).panels()[1].0;
            let before = speed();
            let mut input = InputContext::default();
            input.set_mouse(MouseButton::Left, true);
            for along in [0.5, 0.6, if leave { 0.2 } else { 0.8 }] {
                hold(&screens, &mut input, Some([bar.x + bar.w * along, bar.y]));
                assert_eq!(speed(), before, "not for every step");
            }
            if leave {
                screens.act(Action::Back);
            } else {
                input.ticked();
                input.set_mouse(MouseButton::Left, false);
            }
            hold(&screens, &mut input, None);
            assert_eq!(speed().as_deref(), Some(want));
            screens.act(Action::Back);
        }
        let _ = std::fs::remove_file(path);
    }

    /// One frame of two local players in which the wheel turns by `notches`. Returns what the game saw of it.
    fn wheel(screens: &Screens, input: &mut InputContext, notches: f32) -> [f32; 2] {
        input.add_wheel(notches);
        let seen = [(); 2].map(|_| screens.input(input, InputContext::mouse_wheel));
        input.end_motion();
        seen
    }

    #[test]
    fn the_wheel_moves_the_cursor_of_every_list_once_per_frame() {
        let mut input = InputContext::default();
        let cursor = |screens: &Screens, name: &str| picture(screens).texts().iter().any(|t| t.text.starts_with(&format!("- {name}")));

        let screens = with_saves(Screen::Paused);
        screens.act(Action::Save);
        fill(&screens);
        assert!(cursor(&screens, "SLOT 1"));
        wheel(&screens, &mut input, -1.0);
        assert!(cursor(&screens, "SLOT 2"), "two players, one notch, one row");
        screens.act(Action::Erase);
        wheel(&screens, &mut input, 0.5);
        assert!(screens.0.borrow().machine.saves.as_ref().unwrap().hint().2, "half a notch: the question stays");
        wheel(&screens, &mut input, 0.5);
        assert!(cursor(&screens, "SLOT 1") && !screens.0.borrow().machine.saves.as_ref().unwrap().hint().2);
        wheel(&screens, &mut input, 3.0);
        assert!(cursor(&screens, "SLOT 1"), "the end of the list");

        let row = |screens: &Screens, name: &str| {
            let picture = picture(screens);
            let [mark, name] = ["-", name].map(|word| picture.texts().iter().find(|t| t.text == word).unwrap().pos[1]);
            mark == name
        };
        let screens = with_keys(Screen::Keys);
        assert!(row(&screens, "UP"));
        wheel(&screens, &mut input, -99.0);
        assert!(row(&screens, "JUMP"));
        screens.act(Action::Confirm);
        wheel(&screens, &mut input, 1.0);
        assert!(screens.0.borrow_mut().machine.asking().is_some());
        screens.act(Action::Back);
        assert!(row(&screens, "JUMP"), "the row that asked for a key kept the cursor");

        let (screens, mut audio) = with_sound(Screen::Paused);
        serve(&screens, &mut audio);
        screens.act(Action::Sound);
        assert!(row(&screens, "ALL"));
        wheel(&screens, &mut input, -1.0);
        assert!(!row(&screens, "ALL"));
        assert_eq!(audio.master_volume(), 1.0);
    }

    #[test]
    fn a_turn_of_the_wheel_belongs_to_the_game_or_to_the_screen() {
        let screens = with_saves(Screen::Paused);
        let mut input = InputContext::default();
        input.set(KeyCode::KeyP, true);
        assert_eq!(wheel(&screens, &mut input, 1.0), [0.0; 2], "the frame that closes the pause");
        assert!(screens.is_playing());
        assert_eq!(wheel(&screens, &mut input, 2.0), [2.0; 2]);
        assert_eq!(wheel(&screens, &mut input, 0.0), [0.0; 2]);
        wheel(&screens, &mut input, -1.0);
        screens.act(Action::Pause);
        screens.act(Action::Save);
        fill(&screens);
        wheel(&screens, &mut input, 0.0);
        assert!(picture(&screens).texts().iter().any(|t| t.text.starts_with("- SLOT 1")), "the turn of the game moves no row");
    }

    #[test]
    fn a_click_asks_for_a_key_and_takes_the_question_back() {
        let screens = with_keys(Screen::Paused);
        click(&screens, "C: KEYS");
        let asks = || screens.0.borrow_mut().machine.asking().is_some();
        click(&screens, "JUMP");
        assert!(!asks());
        click(&screens, "JUMP");
        assert!(asks());
        click(&screens, "UP");
        assert!(asks(), "a row is no answer");
        click(&screens, "KEEP THE OLD KEY");
        assert!(!asks() && screens.screen() == Screen::Keys);
        click(&screens, "ENTER: CHANGE");
        assert!(asks());
        press(&screens, [1.0, 1.0], MouseButton::Right);
        assert!(!asks() && screens.screen() == Screen::Keys);
        click(&screens, "JUMP");
        screens.input(&keys(&[KeyCode::KeyJ]), |_| 0);
        assert_eq!(screens.key(KeyCode::Space), KeyCode::KeyJ);
        screens.input(&keys(&[]), |_| 0);
        click(&screens, "ALL DEFAULTS");
        assert_eq!(screens.key(KeyCode::Space), KeyCode::Space);
    }

    #[test]
    fn a_click_is_the_answer_on_a_screen_with_a_mouse_row() {
        let rows = [KeyRow::mouse(MouseButton::Left, "FIRE"), KeyRow::new(KeyCode::Space, "JUMP")];
        let screens = Screens::from_screen(Screen::Paused, Labels::default()).with_keys(&rows, KeyWords::default());
        let asks = || screens.0.borrow_mut().machine.asking().is_some();
        let names = || (screens.mouse_name(MouseButton::Left), screens.key_name(KeyCode::Space));
        let named = |fire: &str, jump: &str| (fire.to_string(), jump.to_string());
        click(&screens, "C: KEYS");
        click(&screens, "FIRE");
        assert!(asks(), "the click that asked is no answer");
        assert_eq!(picture(&screens).texts()[3].text, "PRESS A KEY OR CLICK");
        click(&screens, "KEEP THE OLD KEY");
        assert!(!asks() && screens.screen() == Screen::Keys);
        assert_eq!(names(), named("LEFT CLICK", "SPACE"));

        click(&screens, "FIRE");
        press(&screens, [1.0, 1.0], MouseButton::Right);
        assert!(!asks() && screens.screen() == Screen::Keys, "the right button is an answer and does not go back");
        assert_eq!(names(), named("RIGHT CLICK", "SPACE"));
        click(&screens, "JUMP");
        click(&screens, "JUMP");
        click(&screens, "FIRE");
        assert!(!asks(), "a click on another row is an answer too");
        assert_eq!(names(), named("RIGHT CLICK", "LEFT CLICK"));
        press(&screens, [1.0, 1.0], MouseButton::Right);
        assert_eq!(screens.screen(), Screen::Paused, "without a question the right button goes back");

        // The click that resumes is the jump button now. The game sees only the next one.
        let at = place(&screens, "RESUME");
        let jumps = |input: &InputContext| screens.input(input, |i| (i.held(KeyCode::Space), i.mouse_held(MouseButton::Left)));
        let mut input = InputContext::default();
        input.move_pointer(Some(at));
        input.set_mouse(MouseButton::Left, true);
        assert_eq!([(); 2].map(|_| jumps(&input)), [(false, false); 2]);
        assert!(screens.is_playing());
        input.ticked();
        input.set_mouse(MouseButton::Left, false);
        jumps(&input);
        input.set_mouse(MouseButton::Left, true);
        assert_eq!(jumps(&input), (true, false));
    }

    #[test]
    fn the_words_under_the_pointer_light_up() {
        let screens = Screens::playing(Labels::default());
        screens.act(Action::Pause);
        let bright = |screens: &Screens| picture(screens).texts().iter().skip(1).filter(|t| t.color == HOVER).cloned().collect::<Vec<_>>();
        assert!(bright(&screens).is_empty());
        let at = place(&screens, "R: RESTART");
        let mut input = InputContext::default();
        input.move_pointer(Some(at));
        screens.input(&input, |_| 0);
        let lit = bright(&screens);
        assert_eq!(lit.len(), 1);
        assert_eq!(lit[0].text, "R: RESTART");
        let middle = lit[0].pos[0] + Overlay::default().measure(&lit[0].text, lit[0].size)[0] / 2.0;
        assert!((middle - at[0]).abs() < 0.01 && (lit[0].pos[1] + lit[0].size / 2.0 - at[1]).abs() < 0.01, "exactly over the hint: {lit:?}");
    }

    #[test]
    fn the_player_gives_the_pause_another_key() {
        let rows = [KeyRow::pause(KeyCode::KeyP, "PAUSE"), KeyRow::new(KeyCode::KeyE, "USE")];
        let screens = Screens::playing(Labels::default()).with_keys(&rows, KeyWords::default());
        let press = |key| {
            screens.input(&keys(&[key]), read);
            screens.input(&keys(&[key]), read);
            screens.input(&keys(&[]), read);
        };
        let hint = || {
            let mut overlay = Overlay::default();
            screens.draw(&mut overlay);
            overlay.texts().iter().find(|t| t.text.contains("RESUME")).map(|t| t.text.clone())
        };
        press(KeyCode::KeyP);
        assert_eq!(hint().as_deref(), Some("P: RESUME   R: RESTART"));
        press(KeyCode::KeyC);
        press(KeyCode::Enter);
        // Held for two frames: the answer does not also close the screen.
        press(KeyCode::Tab);
        assert_eq!(screens.screen(), Screen::Keys);
        press(KeyCode::KeyP);
        assert_eq!(screens.screen(), Screen::Keys, "P is a key like any other now");
        press(KeyCode::Tab);
        assert_eq!(screens.screen(), Screen::Paused, "the key that pauses also goes back");
        assert_eq!(hint().as_deref(), Some("TAB: RESUME   R: RESTART"));
        press(KeyCode::Tab);
        assert!(screens.is_playing());
        press(KeyCode::KeyP);
        assert!(screens.is_playing());
        press(KeyCode::Tab);
        assert_eq!(screens.screen(), Screen::Paused);
        // All defaults.
        press(KeyCode::KeyC);
        press(KeyCode::KeyX);
        press(KeyCode::KeyP);
        press(KeyCode::KeyP);
        assert!(screens.is_playing());
        press(KeyCode::Tab);
        assert!(screens.is_playing());
    }
}
