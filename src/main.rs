// Release builds run without a console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod placement;
mod range;
mod store;
mod thumbs;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod win;

/// Minimal error log in %LOCALAPPDATA%\WinPlusV\app.log (never clipboard contents).
#[cfg(windows)]
pub fn log(msg: &str) {
    use std::io::Write;
    let path = app::data_dir().join("app.log");
    let _ = std::fs::create_dir_all(app::data_dir());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
    eprintln!("{msg}");
}

#[cfg(windows)]
fn main() {
    if let Err(e) = app::run() {
        log(&format!("fatal: {e:#}"));
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("winplusv only runs on Windows. On this OS you can run `cargo test`.");
}
