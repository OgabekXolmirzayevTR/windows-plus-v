//! Watches the clipboard (AddClipboardFormatListener) and reads/writes its content.

use std::io::Cursor;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;

use anyhow::{anyhow, Context, Result};
use clipboard_win::{formats, options::NoClear, raw, Clipboard, Getter};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, GetClipboardOwner, GetClipboardSequenceNumber};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowThreadProcessId, RegisterClassW,
    HWND_MESSAGE, MSG, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLIPBOARDUPDATE, WNDCLASSW,
};

use crate::store::Payload;

/// Clipboard sequence number produced by our own write (pasting from history);
/// the listener skips it so pasting does not count as a new copy.
static OWN_WRITE_SEQ: AtomicU32 = AtomicU32::new(0);

pub struct Captured {
    pub payload: Payload,
    pub thumb_png: Option<Vec<u8>>,
    pub source_app: Option<String>,
}

type Callback = Box<dyn Fn(Captured) + 'static>;

thread_local! {
    static ON_COPY: std::cell::RefCell<Option<Callback>> = const { std::cell::RefCell::new(None) };
}

/// Starts a background thread that calls `on_copy` for every new clipboard content.
pub fn spawn_listener(on_copy: impl Fn(Captured) + Send + 'static) {
    thread::Builder::new()
        .name("clipboard-listener".into())
        .spawn(move || {
            ON_COPY.with(|c| *c.borrow_mut() = Some(Box::new(on_copy)));
            if let Err(e) = unsafe { listen() } {
                crate::log(&format!("clipboard listener stopped: {e:#}"));
            }
        })
        .expect("spawn clipboard listener");
}

unsafe fn listen() -> Result<()> {
    let hinstance = GetModuleHandleW(None)?;
    let class = w!("WinPlusVClipboardListener");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance.into(),
        lpszClassName: class,
        ..Default::default()
    };
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        w!(""),
        WINDOW_STYLE(0),
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        None,
        hinstance,
        None,
    )?;
    AddClipboardFormatListener(hwnd)?;
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        DispatchMessageW(&msg);
    }
    Ok(())
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_CLIPBOARDUPDATE {
        let seq = GetClipboardSequenceNumber();
        if seq != 0 && seq == OWN_WRITE_SEQ.load(Ordering::SeqCst) {
            return LRESULT(0);
        }
        let source_app = owner_process_name();
        match read() {
            Ok(Some(payload)) => {
                let thumb_png = match &payload {
                    Payload::Image { png, .. } => crate::thumbs::make_thumb(png),
                    _ => None,
                };
                let cap = Captured { payload, thumb_png, source_app };
                ON_COPY.with(|c| {
                    if let Some(cb) = c.borrow().as_ref() {
                        cb(cap)
                    }
                });
            }
            Ok(None) => {}
            Err(e) => crate::log(&format!("clipboard read failed: {e:#}")),
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn open_clipboard() -> Result<Clipboard> {
    Clipboard::new_attempts(20).map_err(|e| anyhow!("open clipboard: {e}"))
}

fn format_present(name: &str) -> Option<u32> {
    raw::register_format(name).map(|f| f.get()).filter(|f| raw::is_format_avail(*f))
}

/// Registered clipboard format name for RTF (Word, WordPad, Outlook, ...).
const RTF_FORMAT: &str = "Rich Text Format";

/// Reads the current clipboard. Kept formats: file lists, text (with its
/// HTML and RTF versions), images. `Ok(None)` means none of those is present.
///
/// Every copy is kept, including ones that apps such as password managers
/// mark "do not add to history" (the user asked for that); they can be
/// removed by hand or from the "Tozalash" page.
fn read() -> Result<Option<Payload>> {
    let _clip = open_clipboard()?;

    if raw::is_format_avail(formats::CF_HDROP) {
        let mut files: Vec<String> = Vec::new();
        if formats::FileList.read_clipboard(&mut files).is_ok() && !files.is_empty() {
            return Ok(Some(Payload::Files(files)));
        }
    }

    if raw::is_format_avail(formats::CF_UNICODETEXT) {
        let mut text = String::new();
        if formats::Unicode.read_clipboard(&mut text).is_ok() && !text.is_empty() {
            let html = formats::Html::new().and_then(|h| {
                if !raw::is_format_avail(h.code()) {
                    return None;
                }
                let mut s = String::new();
                h.read_clipboard(&mut s).ok().map(|_| s)
            });
            let rtf = format_present(RTF_FORMAT).and_then(|f| {
                let mut v = Vec::new();
                raw::get_vec(f, &mut v).ok().filter(|_| !v.is_empty()).map(|_| v)
            });
            return Ok(Some(Payload::Text { text, html, rtf }));
        }
    }

    if let Some(img) = read_image()? {
        return Ok(Some(img));
    }
    Ok(None)
}

fn read_image() -> Result<Option<Payload>> {
    // Browsers and many apps also put a ready PNG (keeps transparency).
    if let Some(f) = format_present("PNG") {
        let mut png = Vec::new();
        if raw::get_vec(f, &mut png).is_ok() {
            if let Ok(img) = image::load_from_memory_with_format(&png, image::ImageFormat::Png) {
                return Ok(Some(Payload::Image { width: img.width(), height: img.height(), png }));
            }
        }
    }
    if raw::which_format_avail(&[formats::CF_DIBV5, formats::CF_DIB, formats::CF_BITMAP]).is_none() {
        return Ok(None);
    }
    let mut bmp = Vec::new();
    formats::Bitmap.read_clipboard(&mut bmp).map_err(|e| anyhow!("read bitmap: {e}"))?;
    let mut img = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp)
        .context("decode bitmap")?
        .into_rgba8();
    // Screenshots often come with an all-zero alpha channel: treat as opaque.
    if img.pixels().all(|p| p.0[3] == 0) {
        img.pixels_mut().for_each(|p| p.0[3] = 255);
    }
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    Ok(Some(Payload::Image { width: img.width(), height: img.height(), png }))
}

/// Puts a history item back on the clipboard.
pub fn write(payload: &Payload) -> Result<()> {
    {
        let _clip = open_clipboard()?;
        raw::empty().map_err(|e| anyhow!("empty clipboard: {e}"))?;
        match payload {
            Payload::Text { text, html, rtf } => {
                raw::set_string_with(text, NoClear).map_err(|e| anyhow!("set text: {e}"))?;
                if let (Some(html), Some(f)) = (html, formats::Html::new()) {
                    let _ = raw::set_html_with(f.code(), html, NoClear);
                }
                if let (Some(rtf), Some(f)) = (rtf, raw::register_format(RTF_FORMAT)) {
                    let _ = raw::set_without_clear(f.get(), rtf);
                }
            }
            Payload::Image { png, .. } => {
                let img = image::load_from_memory(png)?.into_rgb8();
                let mut bmp = Vec::new();
                img.write_to(&mut Cursor::new(&mut bmp), image::ImageFormat::Bmp)?;
                raw::set_bitmap_with(&bmp, NoClear).map_err(|e| anyhow!("set bitmap: {e}"))?;
                if let Some(f) = raw::register_format("PNG") {
                    let _ = raw::set_without_clear(f.get(), png);
                }
            }
            Payload::Files(files) => {
                raw::set_file_list_with(files, NoClear).map_err(|e| anyhow!("set files: {e}"))?;
            }
        }
    }
    OWN_WRITE_SEQ.store(unsafe { GetClipboardSequenceNumber() }, Ordering::SeqCst);
    Ok(())
}

/// Executable name of the app that put the data on the clipboard, e.g. "chrome.exe".
fn owner_process_name() -> Option<String> {
    unsafe {
        let owner = GetClipboardOwner().ok()?;
        let mut pid = 0u32;
        GetWindowThreadProcessId(owner, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        ok.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\').next().map(str::to_owned)
    }
}
