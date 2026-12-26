//! The editor stays a console program, so that a shell waits for it and gets its output and exit code.
//! It keeps no console of its own, and a failure that no one would read goes to a log file and a message box.

use std::io::Write;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleMode, GetConsoleProcessList, GetStdHandle, SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND};

/// Call before anything is printed.
pub fn start() {
    release();
    if unheard(STD_ERROR_HANDLE) {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            print(info);
            report(&info.to_string());
        }));
    }
}

/// Keeps the reason of a failure when stderr goes nowhere.
pub fn report(reason: &str) {
    if !unheard(STD_ERROR_HANDLE) {
        return;
    }
    // The usage text after a command line error is taller than the screen.
    let reason = reason.strip_suffix(orr_editor::cli::USAGE).unwrap_or(reason).trim_end();
    let mut text = reason.to_string();
    if let Some(log) = write_log(reason) {
        text = format!("{text}\n\nAlso written to {log}");
    }
    // A box would block a run that nobody watches.
    let scripted = std::env::args_os().any(|arg| arg == "--screenshot" || arg == "--script");
    if !scripted && unheard(STD_OUTPUT_HANDLE) {
        message_box(&text);
    }
}

/// Closes a console that Windows opened for this process alone (before Windows 11 24H2, which the manifest covers).
fn release() {
    let mut processes = [0; 2];
    // SAFETY: the list has room for the two entries that the length names.
    if unsafe { GetConsoleProcessList(processes.as_mut_ptr(), 2) } != 1 {
        return;
    }
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let mut mode = 0;
        // SAFETY: only a console handle answers, and no one holds it yet. A file or a pipe stays.
        unsafe {
            if GetConsoleMode(GetStdHandle(id), &mut mode) != 0 {
                SetStdHandle(id, std::ptr::null_mut());
            }
        }
    }
    // SAFETY: no handle of this console is used after the loop above.
    unsafe { FreeConsole() };
}

fn unheard(id: u32) -> bool {
    // SAFETY: takes a constant and returns a handle that is only compared.
    let handle = unsafe { GetStdHandle(id) };
    handle.is_null() || handle == INVALID_HANDLE_VALUE
}

/// Appends to `orrery\editor\error.log`, next to the saved layouts, and returns its path.
fn write_log(reason: &str) -> Option<String> {
    let path = orr_editor::layout::LayoutStore::user_default()?.dir().with_file_name("error.log");
    std::fs::create_dir_all(path.parent()?).ok()?;
    let seconds = std::time::UNIX_EPOCH.elapsed().map_or(0, |time| time.as_secs());
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok()?;
    writeln!(file, "[unix {seconds}] {reason}").ok()?;
    Some(path.display().to_string())
}

fn message_box(text: &str) {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide("Orrery Editor"));
    // SAFETY: both strings end in NUL and outlive the call; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}
