//! A Windows game built without a console (`orr pack`): its text goes to the terminal that started
//! it, and without one a failure is shown in a message box. With a console nothing changes.

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE};
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND};

/// True when nothing would receive what is written to stderr. A redirected stderr counts as received.
fn unheard() -> bool {
    // SAFETY: takes a constant and returns a handle that is only compared.
    let handle = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    handle.is_null() || handle == INVALID_HANDLE_VALUE
}

/// Call before anything is printed.
pub(crate) fn attach() {
    if unheard() {
        // SAFETY: fails without effect when the parent has no console (a double click).
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    if unheard() {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            print(info);
            message_box(&format!("{info}{}", crate::crash::note()));
        }));
    }
}

/// Shows the reason a run failed when it would be lost.
pub(crate) fn report(reason: &str) {
    if unheard() {
        message_box(reason);
    }
}

fn message_box(text: &str) {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let program = std::env::current_exe().ok().and_then(|exe| exe.file_stem().map(|name| name.to_string_lossy().into_owned()));
    let (text, title) = (wide(text), wide(&program.unwrap_or_else(|| "game".to_string())));
    // SAFETY: both strings end in NUL and outlive the call; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}
