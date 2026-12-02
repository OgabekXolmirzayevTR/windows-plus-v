//! Wires the pieces together: hook -> popup, clipboard listener -> SQLite, UI callbacks.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, Model, ModelRc, PhysicalPosition, SharedString, VecModel};

use crate::range::{self, Range, DAY_PRESETS};
use crate::store::{ClipSummary, Store};
use crate::win::{self, tray::TrayAction};

slint::include_modules!();

struct State {
    store: Arc<Mutex<Store>>,
    db_path: PathBuf,
    /// Ids of the rows currently shown, by index.
    ids: Vec<i64>,
    /// Window that was active when Win+V was pressed (paste target).
    target: isize,
    hwnd: isize,
    tool_window_done: bool,
    shown_at: Instant,
    /// The popup got keyboard focus at least once since it was shown. If
    /// Windows refused to give it focus we must not auto-hide it.
    had_focus: bool,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static APP: RefCell<Option<(slint::Weak<AppWindow>, Shared)>> = const { RefCell::new(None) };
}

/// Locks the store. A panic while it was held must not stop every later copy
/// from being saved, so a poisoned lock is simply taken over.
fn lock(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("WinPlusV")
}

pub fn run() -> Result<()> {
    let Some(_instance) = win::single_instance() else {
        return Ok(()); // already running
    };

    let db_path = data_dir().join("history.db");
    let store = Arc::new(Mutex::new(Store::open(&db_path).context("open database")?));
    {
        let s = lock(&store);
        let first_run = s.setting("autostart_default_applied").ok().flatten().is_none();
        win::autostart::apply_default(first_run);
        // Debug builds skip registration, so they must not use up the "first run".
        if first_run && !cfg!(debug_assertions) {
            let _ = s.set_setting("autostart_default_applied", "1");
        }
    }
    let ui = AppWindow::new()?;
    let state: Shared = Rc::new(RefCell::new(State {
        store: store.clone(),
        db_path,
        ids: Vec::new(),
        target: 0,
        hwnd: 0,
        tool_window_done: false,
        shown_at: Instant::now(),
        had_focus: false,
    }));
    APP.with(|a| *a.borrow_mut() = Some((ui.as_weak(), state.clone())));

    install_callbacks(&ui, &state);

    // Every copy goes to SQLite, on the listener thread.
    let weak = ui.as_weak();
    win::clipboard::spawn_listener(move |cap| {
        let res = lock(&store).record(&cap.payload, cap.thumb_png.as_deref(), cap.source_app.as_deref(), now_ms());
        if let Err(e) = res {
            crate::log(&format!("saving clip failed: {e:#}"));
        }
        let _ = weak.upgrade_in_event_loop(|ui| {
            if ui.window().is_visible() {
                with_state(|s| refresh(&ui, s));
            }
        });
    });

    // Win+V -> our popup. Grab the target window and caret on the hook thread,
    // before anything changes focus.
    let weak = ui.as_weak();
    win::hook::spawn(move || {
        let target = win::input::foreground();
        let pos = win::input::caret_or_cursor(target);
        let _ = weak.upgrade_in_event_loop(move |ui| toggle_popup(&ui, target, pos));
    });

    let tray = win::tray::Tray::new().map_err(|e| crate::log(&format!("tray failed: {e:#}"))).ok();

    // Housekeeping: tray events and hide-on-focus-loss.
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(120), move || {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(action) = tray.as_ref().and_then(|t| t.poll()) {
            match action {
                TrayAction::Open => {
                    let pos = win::input::caret_or_cursor(0);
                    show_popup(&ui, 0, pos);
                }
                TrayAction::Settings => {
                    let pos = win::input::caret_or_cursor(0);
                    show_popup(&ui, 0, pos);
                    open_settings(&ui);
                    ui.set_page(1);
                }
                TrayAction::Quit => {
                    let _ = slint::quit_event_loop();
                }
            }
        }
        if ui.window().is_visible() {
            with_state(|s| {
                let fg = win::input::foreground();
                if s.hwnd != 0 && fg == s.hwnd {
                    s.had_focus = true;
                } else if s.had_focus && s.shown_at.elapsed() > Duration::from_millis(300) {
                    let _ = ui.hide();
                }
            });
        }
    });

    slint::run_event_loop_until_quit()?;
    Ok(())
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    APP.with(|a| {
        let a = a.borrow();
        let (_, s) = a.as_ref().expect("app state");
        let mut s = s.borrow_mut();
        f(&mut s)
    })
}

fn install_callbacks(ui: &AppWindow, state: &Shared) {
    let weak = ui.as_weak();
    let st = state.clone();
    ui.on_search_edited(move |_| {
        if let Some(ui) = weak.upgrade() {
            refresh(&ui, &mut st.borrow_mut());
        }
    });

    let weak = ui.as_weak();
    let st = state.clone();
    ui.on_paste(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        let s = st.borrow();
        let Some(&id) = s.ids.get(index as usize) else { return };
        let payload = match lock(&s.store).payload(id) {
            Ok(Some(p)) => p,
            _ => return,
        };
        if let Err(e) = win::clipboard::write(&payload) {
            crate::log(&format!("clipboard write failed: {e:#}"));
            return;
        }
        let target = s.target;
        drop(s);
        let _ = ui.hide();
        if target != 0 {
            std::thread::spawn(move || {
                win::input::force_foreground(target);
                std::thread::sleep(Duration::from_millis(80));
                win::input::send_ctrl_v();
            });
        }
    });

    let weak = ui.as_weak();
    let st = state.clone();
    ui.on_toggle_pin(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        if let Some(&id) = s.ids.get(index as usize) {
            let pinned = ui.get_items().row_data(index as usize).map(|i| i.pinned).unwrap_or(false);
            let _ = lock(&s.store).set_pinned(id, !pinned);
            refresh(&ui, &mut s);
        }
    });

    let weak = ui.as_weak();
    let st = state.clone();
    ui.on_remove(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        if let Some(&id) = s.ids.get(index as usize) {
            let _ = lock(&s.store).delete(id);
            refresh(&ui, &mut s);
        }
    });

    let weak = ui.as_weak();
    ui.on_hide_popup(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
    });

    let weak = ui.as_weak();
    ui.on_open_settings(move || {
        if let Some(ui) = weak.upgrade() {
            open_settings(&ui);
        }
    });

    let weak = ui.as_weak();
    let st = state.clone();
    ui.on_save_settings(move || {
        let Some(ui) = weak.upgrade() else { return };
        let range = match ui.get_range_index() {
            i @ 1..=5 => Range::Days(DAY_PRESETS[i as usize - 1]),
            6 => {
                let from = range::parse_local(&ui.get_custom_from(), false);
                let to = range::parse_local(&ui.get_custom_to(), true);
                match (from, to) {
                    (Some(from_ms), Some(to_ms)) => Range::Custom { from_ms, to_ms },
                    _ => {
                        ui.set_settings_error("Sanani YYYY-MM-DD HH:MM ko'rinishida yozing, masalan 2026-12-01 09:00".into());
                        return;
                    }
                }
            }
            _ => Range::WindowsLike,
        };
        let mut s = st.borrow_mut();
        if let Err(e) = lock(&s.store).set_setting("range", &range.to_string()) {
            ui.set_settings_error(format!("Saqlab bo'lmadi: {e}").into());
            return;
        }
        if ui.get_autostart() != win::autostart::is_enabled() {
            if let Err(e) = win::autostart::set_enabled(ui.get_autostart()) {
                ui.set_settings_error(format!("Avtomatik ishga tushirishni o'zgartirib bo'lmadi: {e}").into());
                return;
            }
        }
        ui.set_settings_error("".into());
        ui.set_page(0);
        refresh(&ui, &mut s);
    });

    let weak = ui.as_weak();
    ui.on_open_cleanup(move || {
        if let Some(ui) = weak.upgrade() {
            open_cleanup(&ui);
        }
    });

    let weak = ui.as_weak();
    let st = state.clone();
    ui.on_clear_history(move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut s = st.borrow_mut();
        let result = if ui.get_clear_mode() == 0 {
            lock(&s.store).delete_all().map(|_| "Butun tarix o'chirildi.".to_string())
        } else {
            let from = range::parse_local(&ui.get_clear_from(), false);
            let to = range::parse_local(&ui.get_clear_to(), true);
            let (Some(from), Some(to)) = (from, to) else {
                ui.set_clear_confirm(false);
                ui.set_clear_error(true);
                ui.set_clear_message(
                    "Sanani YYYY-MM-DD HH:MM ko'rinishida yozing, masalan 2026-12-01 09:00".into(),
                );
                return;
            };
            lock(&s.store)
                .delete_range(from, to)
                .map(|n| format!("Oraliqdagi nusxalar o'chirildi ({n} ta element butunlay o'chdi)."))
        };
        ui.set_clear_confirm(false);
        match result {
            Ok(msg) => {
                ui.set_clear_error(false);
                ui.set_clear_message(msg.into());
            }
            Err(e) => {
                crate::log(&format!("clearing history failed: {e:#}"));
                ui.set_clear_error(true);
                ui.set_clear_message(format!("O'chirib bo'lmadi: {e}").into());
            }
        }
        refresh(&ui, &mut s);
    });

    ui.on_quit_app(|| {
        let _ = slint::quit_event_loop();
    });
}

fn open_cleanup(ui: &AppWindow) {
    let now = now_ms();
    ui.set_clear_mode(0);
    ui.set_clear_confirm(false);
    ui.set_clear_error(false);
    ui.set_clear_message("".into());
    ui.set_clear_from(range::format_local(now - 3_600_000).into());
    ui.set_clear_to(range::format_local(now).into());
}

fn open_settings(ui: &AppWindow) {
    with_state(|s| {
        let store = lock(&s.store);
        let range = store.range();
        ui.set_range_index(range.combo_index());
        let now = now_ms();
        let (from, to) = match range {
            Range::Custom { from_ms, to_ms } => (from_ms, to_ms),
            _ => (now - 86_400_000, now),
        };
        ui.set_custom_from(range::format_local(from).into());
        ui.set_custom_to(range::format_local(to).into());
        ui.set_autostart(win::autostart::is_enabled());
        ui.set_settings_error("".into());
        let (clips, copies) = store.counts().unwrap_or_default();
        ui.set_db_info(
            format!("Baza: {}\n{clips} ta element, jami {copies} marta nusxalangan.", s.db_path.display()).into(),
        );
    });
}

fn toggle_popup(ui: &AppWindow, target: isize, pos: (i32, i32)) {
    if ui.window().is_visible() {
        let _ = ui.hide();
    } else {
        show_popup(ui, target, pos);
    }
}

fn show_popup(ui: &AppWindow, target: isize, (x, y): (i32, i32)) {
    with_state(|s| {
        s.target = target;
        ui.set_search(SharedString::new());
        ui.set_page(0);
        ui.set_selected(0);
        refresh(ui, s);
    });

    // Place next to the caret/cursor, kept inside the monitor's work area.
    let scale = ui.window().scale_factor();
    let w = (380.0 * scale) as i32;
    let h = (500.0 * scale) as i32;
    let area = win::input::work_area(x, y);
    let px = x.min(area.right - w).max(area.left);
    let py = if y + h <= area.bottom { y + 4 } else { (y - h - 24).max(area.top) };
    ui.window().set_position(PhysicalPosition::new(px, py));

    if ui.show().is_err() {
        return;
    }
    ui.window().set_position(PhysicalPosition::new(px, py));

    with_state(|s| {
        if s.hwnd == 0 {
            if let Ok(handle) = ui.window().window_handle().window_handle() {
                if let RawWindowHandle::Win32(h) = handle.as_raw() {
                    s.hwnd = h.hwnd.get();
                }
            }
        }
        if s.hwnd != 0 && !s.tool_window_done {
            win::input::make_tool_window(s.hwnd);
            s.tool_window_done = true;
        }
        win::input::force_foreground(s.hwnd);
        s.shown_at = Instant::now();
        s.had_focus = false;
    });
    ui.invoke_focus_search();
}

fn refresh(ui: &AppWindow, s: &mut State) {
    let search = ui.get_search();
    let now = now_ms();
    let (range, rows) = {
        let store = lock(&s.store);
        let range = store.range();
        let rows = store.list(&range, &search, now).unwrap_or_else(|e| {
            crate::log(&format!("list failed: {e:#}"));
            Vec::new()
        });
        (range, rows)
    };
    s.ids = rows.iter().map(|r| r.id).collect();
    let items: Vec<ClipItem> = rows.iter().map(|r| to_item(r, now)).collect();
    let len = items.len() as i32;
    ui.set_items(ModelRc::new(VecModel::from(items)));
    if ui.get_selected() >= len {
        ui.set_selected((len - 1).max(0));
    }
    ui.set_range_label(range_label(&range, !search.trim().is_empty()).into());
}

fn range_label(range: &Range, searching: bool) -> String {
    if searching {
        return "butun tarix bo'yicha qidiruv".into();
    }
    match range {
        Range::WindowsLike => "oxirgi 50 ta".into(),
        Range::Days(d) => format!("oxirgi {d} kun"),
        Range::Custom { from_ms, to_ms } => {
            format!("{} – {}", range::format_local(*from_ms), range::format_local(*to_ms))
        }
    }
}

fn to_item(r: &ClipSummary, now: i64) -> ClipItem {
    let (preview, meta) = match r.kind.as_str() {
        "image" => (String::new(), format!("rasm {}×{}", r.width, r.height)),
        "files" => {
            let files: Vec<&str> = r.text.lines().collect();
            let names: Vec<&str> = files.iter().map(|f| f.rsplit('\\').next().unwrap_or(f)).collect();
            (names.join("\n"), format!("{} ta fayl", files.len()))
        }
        _ => (preview_text(&r.text), String::new()),
    };
    let meta = if r.copy_count > 1 {
        if meta.is_empty() {
            format!("{} marta", r.copy_count)
        } else {
            format!("{meta} · {} marta", r.copy_count)
        }
    } else {
        meta
    };
    let thumb = r.thumb_png.as_deref().and_then(decode_thumb);
    ClipItem {
        id: r.id as i32,
        kind: r.kind.clone().into(),
        preview: preview.into(),
        has_thumb: thumb.is_some(),
        thumb: thumb.unwrap_or_default(),
        time: range::relative_label(r.last_copied_at, now).into(),
        meta: meta.into(),
        pinned: r.pinned,
    }
}

/// First few lines, trimmed, so huge texts stay cheap to render.
fn preview_text(text: &str) -> String {
    let mut out: String = text.trim().lines().take(4).collect::<Vec<_>>().join("\n");
    if out.chars().count() > 300 {
        out = out.chars().take(300).collect::<String>() + "…";
    }
    out
}

fn decode_thumb(png: &[u8]) -> Option<slint::Image> {
    let img = image::load_from_memory(png).ok()?.into_rgba8();
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height());
    Some(slint::Image::from_rgba8(buf))
}
