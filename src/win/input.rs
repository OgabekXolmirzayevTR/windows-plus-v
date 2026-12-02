//! Focus handling, window placement and synthetic key presses.

use std::mem::size_of;

use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_LBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongPtrW, GetWindowThreadProcessId,
    IsWindow, PostMessageW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, GUITHREADINFO, GWL_EXSTYLE, HTCAPTION,
    SW_HIDE, SW_SHOW, WM_NCLBUTTONDOWN, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

use crate::placement::Area;

/// Unassigned virtual key used as a "mask" (same trick AutoHotkey uses).
const VK_MASK: u16 = 0xE8;

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn send_mask_key() {
    unsafe {
        SendInput(&[key(VK_MASK, false), key(VK_MASK, true)], size_of::<INPUT>() as i32);
    }
}

pub fn send_ctrl_v() {
    let ctrl = VK_CONTROL.0;
    let v = 0x56;
    unsafe {
        SendInput(&[key(ctrl, false), key(v, false), key(v, true), key(ctrl, true)], size_of::<INPUT>() as i32);
    }
}

/// HWNDs are passed between threads as plain integers.
pub fn foreground() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut _)
}

/// Text caret of the focused control in `window` (screen coordinates, bottom-left
/// of the caret), if that app exposes one.
pub fn caret(window: isize) -> Option<(i32, i32)> {
    if window == 0 {
        return None;
    }
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd(window), None);
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(thread, &mut info).is_err() || info.hwndCaret.is_invalid() {
            return None;
        }
        let mut p = POINT { x: info.rcCaret.left, y: info.rcCaret.bottom };
        (ClientToScreen(info.hwndCaret, &mut p).as_bool() && (p.x != 0 || p.y != 0)).then_some((p.x, p.y))
    }
}

/// Mouse cursor position (screen coordinates).
pub fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

pub fn left_button_down() -> bool {
    unsafe { (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 }
}

/// Starts moving `window` with the mouse, as if its title bar was grabbed.
pub fn start_drag(window: isize) {
    if window == 0 {
        return;
    }
    let (x, y) = cursor();
    let lparam = ((y as u16 as u32) << 16 | x as u16 as u32) as isize;
    unsafe {
        let _ = ReleaseCapture();
        let _ = PostMessageW(hwnd(window), WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(lparam));
    }
}

/// Work area (screen minus taskbar) of the monitor containing the point.
pub fn work_area(x: i32, y: i32) -> Area {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let r = if GetMonitorInfoW(mon, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT { left: 0, top: 0, right: 1920, bottom: 1080 }
        };
        Area { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
    }
}

/// Bring a window to the front, even from a background process.
pub fn force_foreground(target: isize) {
    if target == 0 {
        return;
    }
    unsafe {
        let target = hwnd(target);
        if !IsWindow(target).as_bool() {
            return;
        }
        let fg = GetForegroundWindow();
        let fg_thread = GetWindowThreadProcessId(fg, None);
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = BringWindowToTop(target);
        let _ = SetForegroundWindow(target);
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
    }
}

/// Keep the popup off the taskbar and out of Alt+Tab.
pub fn make_tool_window(window: isize) {
    unsafe {
        let h = hwnd(window);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let new = (ex | WS_EX_TOOLWINDOW.0 as isize) & !(WS_EX_APPWINDOW.0 as isize);
        if new != ex {
            let _ = ShowWindow(h, SW_HIDE);
            SetWindowLongPtrW(h, GWL_EXSTYLE, new);
            let _ = ShowWindow(h, SW_SHOW);
        }
        // Windows 11: rounded corners and a native shadow/border for our
        // frameless popup, like the system flyouts. Ignored on Windows 10.
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&round) as u32,
        );
    }
}
