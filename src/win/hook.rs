//! Global Win+V interception with a low-level keyboard hook (WH_KEYBOARD_LL).
//!
//! `RegisterHotKey` cannot take Win+V because the shell owns it, but a
//! low-level hook sees keys before hotkey processing, so we can swallow the V
//! and open our own window instead. Works per user, no admin rights needed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::thread;

use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
    MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

const VK_V: u32 = 0x56;

/// We swallowed a V key-down, so its key-up must be swallowed too.
static V_SWALLOWED: AtomicBool = AtomicBool::new(false);
static ON_WIN_V: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Installs the hook on its own thread; `on_win_v` runs on that thread and
/// must return quickly (Windows drops slow hooks).
pub fn spawn(on_win_v: impl Fn() + Send + Sync + 'static) {
    let _ = ON_WIN_V.set(Box::new(on_win_v));
    thread::Builder::new()
        .name("win-v-hook".into())
        .spawn(|| unsafe {
            let hmod: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hmod, 0) {
                Ok(_hook) => {
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        DispatchMessageW(&msg);
                    }
                }
                Err(e) => crate::log(&format!("SetWindowsHookExW failed: {e}")),
            }
        })
        .expect("spawn hook thread");
}

fn pressed(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        let injected = (kb.flags.0 & LLKHF_INJECTED.0) != 0;

        if !injected && kb.vkCode == VK_V {
            if down {
                // Ask Windows whether Win is physically held right now. Tracking
                // Win up/down ourselves goes wrong when a key-up never reaches
                // us (e.g. Win+L: the release happens on the lock screen), and
                // then every plain "v" typed afterwards opened the popup.
                let win = pressed(VK_LWIN) || pressed(VK_RWIN);
                if win && !pressed(VK_CONTROL) && !pressed(VK_MENU) && !pressed(VK_SHIFT) {
                    // Ignore auto-repeat while the keys are held.
                    if !V_SWALLOWED.swap(true, Ordering::SeqCst) {
                        // Stops the Start menu from opening when Win is released.
                        crate::win::input::send_mask_key();
                        if let Some(cb) = ON_WIN_V.get() {
                            cb();
                        }
                    }
                    return LRESULT(1);
                }
                // A plain V: forget any swallowed key-up we never saw.
                V_SWALLOWED.store(false, Ordering::SeqCst);
            } else if up && V_SWALLOWED.swap(false, Ordering::SeqCst) {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}
