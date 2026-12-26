//! The Windows "Open" dialog for one text file. It blocks its thread, so call
//! it on a thread of its own.

use std::ffi::OsStr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
    OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

const TITLE: &str = "Choose the license file";
const FILTER: &str =
    "Text files\0*.txt;*.md;LICENSE*;LICENCE*;COPYING*\0All files\0*.*\0";
/// Longest path the dialog can answer, in UTF-16 units.
const PATH_UNITS: usize = 32_768;

/// The window that has the keyboard on the calling thread, or 0.
pub(crate) fn active_window() -> isize {
    // SAFETY: takes no arguments and only reads this thread's input state.
    unsafe { GetActiveWindow() as isize }
}

/// `None` when the user cancels. `owner` stays disabled while the dialog is open.
pub(crate) fn choose_text_file(owner: isize, folder: &Path) -> Result<Option<PathBuf>, String> {
    let title = wide(OsStr::new(TITLE));
    let filter = wide(OsStr::new(FILTER));
    let folder = wide(folder.as_os_str());
    let mut file = vec![0_u16; PATH_UNITS];
    // SAFETY: an all-zero OPENFILENAMEW is valid: null pointers and no flags.
    let mut request: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    request.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    request.hwndOwner = owner as _;
    request.lpstrFilter = filter.as_ptr();
    request.lpstrFile = file.as_mut_ptr();
    request.nMaxFile = PATH_UNITS as u32;
    request.lpstrInitialDir = folder.as_ptr();
    request.lpstrTitle = title.as_ptr();
    // Without NOCHANGEDIR the dialog moves the process's current folder.
    request.Flags = OFN_EXPLORER
        | OFN_FILEMUSTEXIST
        | OFN_PATHMUSTEXIST
        | OFN_NOCHANGEDIR
        | OFN_HIDEREADONLY
        | OFN_DONTADDTORECENT;
    // SAFETY: COM is started and stopped on this thread, around the dialog.
    let com = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
    if com < 0 {
        return Err(format!("COM did not start ({com:#010x})"));
    }
    // SAFETY: every pointer in `request` outlives the call, and `nMaxFile` is the buffer length.
    let accepted = unsafe { GetOpenFileNameW(&mut request) } != 0;
    // SAFETY: reads this thread's last dialog error; CoUninitialize matches the call above.
    let failure = unsafe {
        let failure = if accepted { 0 } else { CommDlgExtendedError() };
        CoUninitialize();
        failure
    };
    if failure != 0 {
        return Err(format!("the file dialog failed ({failure:#06x})"));
    }
    let length = file.iter().position(|unit| *unit == 0).unwrap_or(0);
    Ok(accepted.then(|| std::ffi::OsString::from_wide(&file[..length]).into()))
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}
