pub mod autostart;
pub mod clipboard;
pub mod hook;
pub mod input;
pub mod tray;

use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;

/// Returns a handle if we are the first instance for this user, `None` otherwise.
pub fn single_instance() -> Option<HANDLE> {
    unsafe {
        let h = CreateMutexW(None, true, w!("Local\\WinPlusV.SingleInstance")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            None
        } else {
            Some(h)
        }
    }
}
