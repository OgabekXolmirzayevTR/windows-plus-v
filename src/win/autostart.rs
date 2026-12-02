//! Start with Windows via HKCU\...\Run (per user, no admin needed).
//!
//! Entries there are what Settings > Apps > Startup and Task Manager's
//! "Startup apps" list. When the user switches the app off in those screens,
//! Windows keeps the Run value and marks it disabled under
//! `Explorer\StartupApproved\Run`, so we look at both.

use anyhow::Result;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
use winreg::{RegKey, RegValue};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const VALUE: &str = "WinPlusV";

fn hkcu() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

fn disabled_in_settings() -> bool {
    hkcu()
        .open_subkey_with_flags(APPROVED_KEY, KEY_READ)
        .and_then(|k| k.get_raw_value(VALUE))
        // 0x02 = enabled, 0x03 (odd) = switched off by the user
        .map(|v| v.bytes.first().is_some_and(|b| b & 1 == 1))
        .unwrap_or(false)
}

pub fn is_enabled() -> bool {
    let registered = hkcu()
        .open_subkey_with_flags(RUN_KEY, KEY_READ)
        .and_then(|k| k.get_value::<String, _>(VALUE))
        .is_ok();
    registered && !disabled_in_settings()
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    let (key, _) = hkcu().create_subkey_with_flags(RUN_KEY, KEY_READ | KEY_WRITE)?;
    if enabled {
        let exe = std::env::current_exe()?;
        key.set_value(VALUE, &format!("\"{}\"", exe.display()))?;
        if disabled_in_settings() {
            let (approved, _) = hkcu().create_subkey_with_flags(APPROVED_KEY, KEY_READ | KEY_WRITE)?;
            approved.set_raw_value(
                VALUE,
                &RegValue { bytes: vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], vtype: winreg::enums::RegType::REG_BINARY },
            )?;
        }
    } else if key.get_value::<String, _>(VALUE).is_ok() {
        key.delete_value(VALUE)?;
    }
    Ok(())
}

/// On first launch, register as a startup app (the user wants it on by default).
/// Later launches only refresh the path in case the exe was moved, and never
/// turn it back on if the user switched it off.
///
/// Debug builds (`cargo run`) never touch the startup list on their own, so
/// developing the app does not register `target\debug\winplusv.exe`.
pub fn apply_default(first_run: bool) {
    if cfg!(debug_assertions) {
        return;
    }
    let result = if first_run || is_enabled() { set_enabled(true) } else { Ok(()) };
    if let Err(e) = result {
        crate::log(&format!("autostart registration failed: {e:#}"));
    }
}
