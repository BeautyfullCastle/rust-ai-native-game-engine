//! The text clipboard of the system, for the address of a network game: the menu of [`crate::App::start_menu`] pastes
//! it, and the window that waits for the players copies it.

use std::sync::Arc;

use winit::keyboard::{Key, KeyCode};
use winit::window::Window;

#[derive(Default)]
pub(crate) struct Clipboard {
    #[cfg(target_os = "linux")]
    wayland: Option<Wayland>,
    /// Opened at the first use. It stays: on X11 a copied text is there only as long as its owner.
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    system: Option<arboard::Clipboard>,
}

#[cfg(target_os = "linux")]
struct Wayland {
    // Before `_window`: fields are dropped in this order.
    clipboard: smithay_clipboard::Clipboard,
    /// Keeps the connection to the display open.
    _window: Arc<Window>,
}

impl Clipboard {
    /// Must come before the window gets the focus: Wayland gives the clipboard only to a client that saw it.
    #[cfg(target_os = "linux")]
    pub(crate) fn of(window: &Arc<Window>) -> Self {
        use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        let wayland = match window.display_handle().map(|handle| handle.as_raw()) {
            Ok(RawDisplayHandle::Wayland(display)) => Some(Wayland {
                // SAFETY: the pointer is the `wl_display` of the window. The window holds the connection, and
                // `_window` holds the window until the clipboard is gone.
                clipboard: unsafe { smithay_clipboard::Clipboard::new(display.display.as_ptr()) },
                _window: window.clone(),
            }),
            _ => None,
        };
        Self { wayland, system: None }
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn of(_window: &Arc<Window>) -> Self {
        Self::default()
    }

    pub(crate) fn read(&mut self) -> Result<String, String> {
        #[cfg(target_os = "linux")]
        if let Some(wayland) = &self.wayland {
            return wayland.clipboard.load().map_err(|e| e.to_string());
        }
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        return self.system()?.get_text().map_err(|e| e.to_string());
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        Err("this platform has none".to_string())
    }

    pub(crate) fn write(&mut self, text: &str) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        if let Some(wayland) = &self.wayland {
            wayland.clipboard.store(text);
            return Ok(());
        }
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        return self.system()?.set_text(text).map_err(|e| e.to_string());
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        Err(format!("this platform has none for {text:?}"))
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    fn system(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.system.is_none() {
            self.system = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
        }
        Ok(self.system.as_mut().expect("made above"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    Copy,
    Paste,
}

/// What a key does together with Ctrl or Command. The letter counts where the layout has one, and the place of the
/// key where it writes something else, such as Hangul.
pub(crate) fn edit(key: &Key, code: KeyCode) -> Option<Edit> {
    let letter = match key {
        Key::Character(text) if text.len() == 1 && text.is_ascii() => text.to_ascii_lowercase(),
        _ => match code {
            KeyCode::KeyC => "c".to_string(),
            KeyCode::KeyV => "v".to_string(),
            _ => return None,
        },
    };
    match letter.as_str() {
        "c" => Some(Edit::Copy),
        "v" => Some(Edit::Paste),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_letter_of_the_layout_counts_and_a_layout_without_letters_uses_the_place() {
        let on = |text: &str, code| edit(&Key::Character(text.into()), code);
        assert_eq!((on("c", KeyCode::KeyC), on("V", KeyCode::KeyV)), (Some(Edit::Copy), Some(Edit::Paste)));
        assert_eq!((on("v", KeyCode::Period), on("k", KeyCode::KeyV)), (Some(Edit::Paste), None), "Dvorak");
        assert_eq!((on("ㅍ", KeyCode::KeyV), on("ㅊ", KeyCode::KeyC)), (Some(Edit::Paste), Some(Edit::Copy)), "Hangul");
        assert_eq!(edit(&Key::Named(winit::keyboard::NamedKey::Enter), KeyCode::Enter), None);
    }
}
