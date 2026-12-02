//! Notification-area icon with a small menu.

use anyhow::Result;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum TrayAction {
    Open,
    Settings,
    Quit,
}

pub struct Tray {
    _icon: TrayIcon,
    open: MenuId,
    settings: MenuId,
    quit: MenuId,
}

impl Tray {
    /// Must be created on the UI thread (it needs a message loop).
    pub fn new() -> Result<Self> {
        let open = MenuItem::new("Ochish (Win+V)", true, None);
        let settings = MenuItem::new("Sozlamalar", true, None);
        let quit = MenuItem::new("Chiqish", true, None);
        let menu = Menu::new();
        menu.append_items(&[&open, &settings, &PredefinedMenuItem::separator(), &quit])?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Win+V clipboard")
            .with_icon(make_icon()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        Ok(Self { _icon: icon, open: open.id().clone(), settings: settings.id().clone(), quit: quit.id().clone() })
    }

    /// Non-blocking: the next pending action, if any.
    pub fn poll(&self) -> Option<TrayAction> {
        if let Ok(ev) = MenuEvent::receiver().try_recv() {
            return if ev.id == self.open {
                Some(TrayAction::Open)
            } else if ev.id == self.settings {
                Some(TrayAction::Settings)
            } else if ev.id == self.quit {
                Some(TrayAction::Quit)
            } else {
                None
            };
        }
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                return Some(TrayAction::Open);
            }
        }
        None
    }
}

/// A simple clipboard glyph drawn in code, so no image file is needed.
fn make_icon() -> Result<Icon> {
    const N: u32 = 32;
    let mut rgba = vec![0u8; (N * N * 4) as usize];
    let mut put = |x: u32, y: u32, c: [u8; 4]| {
        let i = ((y * N + x) * 4) as usize;
        rgba[i..i + 4].copy_from_slice(&c);
    };
    let board = [0x00, 0x78, 0xD4, 0xFF];
    let paper = [0xFF, 0xFF, 0xFF, 0xFF];
    let line = [0x60, 0x60, 0x60, 0xFF];
    for y in 4..31 {
        for x in 5..27 {
            put(x, y, board);
        }
    }
    for y in 8..28 {
        for x in 8..24 {
            put(x, y, paper);
        }
    }
    for y in 1..7 {
        for x in 11..21 {
            put(x, y, line);
        }
    }
    for row in [12, 16, 20, 24] {
        for x in 10..22 {
            put(x, row, line);
        }
    }
    Ok(Icon::from_rgba(rgba, N, N)?)
}
