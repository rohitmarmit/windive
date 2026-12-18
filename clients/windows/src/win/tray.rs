//! WinDive for Windows as a tray app: a notification-area icon, an ask
//! window (Ctrl+Shift+Space from anywhere), push to talk (hold Ctrl+Space,
//! once a speech model is picked), and Settings for the model, its key and
//! the voice. It starts its own brain with the chosen model, keeps it running
//! while the app runs, and stops it on Quit.
//!
//! Each request runs on a worker thread through the same session code as
//! `windive-windows` (runner::run_with_output): the same consent before the
//! first frame, the same safety gate, Esc twice to stop. The app's windows
//! are excluded from screen capture (WDA_EXCLUDEFROMCAPTURE), so the model
//! never sees them. Decisions live in the OS-neutral `crate::app`.
//!
//! UI state is per-thread (the UI thread): `HANDLES` holds window handles
//! (copied out, never borrowed across a Win32 call, since most Win32 calls
//! can re-enter a window procedure), `STATE` holds the rest and is only
//! borrowed for short, call-free stretches.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use windive_client_core::consent::{self, Gate};
use windive_client_core::protocol::{DEFAULT_BRAIN_URL, Mode};
use windive_client_core::runner::{self, Args, FAKE_TARGET, RunHooks};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLOR_WINDOW, CreateBitmap, CreateDIBSection, CreateFontIndirectW,
    DIB_RGB_COLORS, DeleteObject, GetSysColorBrush, HBRUSH, HDC, HGDIOBJ, SetBkMode, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetAsyncKeyState, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, SetFocus, VIRTUAL_KEY,
    VK_CONTROL, VK_LCONTROL, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RWIN, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use super::{caption, credentials, cursor, ink, mic, monitor, overlay, pill, probe, speak};
use crate::agent;
use crate::app::{self, BRAINS, CLAUDE_MODELS, MODES, PROVIDERS, REPLIES, Settings, TALK_KEYS, VOICES, WHOLE_SCREEN};
use crate::brain;

const MAIN_CLASS: PCWSTR = w!("WinDiveTrayMain");
const SETTINGS_CLASS: PCWSTR = w!("WinDiveTraySettings");
/// One WinDive tray per user session.
const INSTANCE_MUTEX: PCWSTR = w!("Local\\WinDiveTray");

const WM_TRAY: u32 = WM_APP + 1;
const WM_LINE: u32 = WM_APP + 2;
const WM_DONE: u32 = WM_APP + 3;
const WM_BRAIN: u32 = WM_APP + 4;
/// A second launch asks the running one to show its window.
const WM_SHOW_ASK: u32 = WM_APP + 5;
/// The talk keys went down (wparam 1) or up (0), from the keyboard hook.
const WM_TALK: u32 = WM_APP + 6;
/// The speech model's status or download progress, for the Settings note
/// (wparam 1: the Download button applies).
const WM_SPEECH: u32 = WM_APP + 7;
/// A confirmation question for the pill (lparam: a boxed `pill::Question`).
const WM_CONFIRM: u32 = WM_APP + 8;
const WM_ACT: u32 = WM_APP + 9;
/// Close the confirmation pill: the question was answered out loud.
const WM_PILL_CLOSE: u32 = WM_APP + 10;
/// A caption to write on the screen (lparam: a boxed String).
const WM_CAPTION: u32 = WM_APP + 11;
/// A drawing to paint (lparam: a boxed `draw::Ink`).
const WM_INK: u32 = WM_APP + 12;

const HOTKEY_ID: i32 = 1;

// Edit and static control constants (winuser.h), fixed values; kept here so
// the crate needs no extra `windows` feature for them.
const EM_SETSEL: u32 = 0x00B1;
const EM_REPLACESEL: u32 = 0x00C2;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const SS_ENDELLIPSIS: u32 = 0x4000;
pub const HOTKEY_TEXT: &str = "Ctrl+Shift+Space";

/// How long one request may run.
const TASK_SECONDS: u64 = 180;

// Main window controls.
const ID_PROMPT: i32 = 101;
const ID_REQUEST: i32 = 102;
const ID_GO: i32 = 103;
const ID_STOP: i32 = 104;
const ID_MODE_LABEL: i32 = 105;
const ID_MODE: i32 = 106;
const ID_APP_LABEL: i32 = 107;
const ID_APP: i32 = 108;
const ID_REFRESH: i32 = 109;
const ID_LOG: i32 = 110;
const ID_STATUS: i32 = 111;
const ID_SETTINGS: i32 = 112;
const ID_AGENT: i32 = 113;
const ID_HANDS: i32 = 114;
const ID_BRAIN_LABEL: i32 = 115;
const ID_BRAIN: i32 = 116;
const ID_REPLIES_LABEL: i32 = 117;
const ID_REPLIES: i32 = 118;
const ID_CURSOR: i32 = 119;
const ID_CLEAR: i32 = 120;
const ID_CLAUDE_MODEL: i32 = 121;
/// A ticked checkbox (BM_GETCHECK, BM_SETCHECK).
const BST_CHECKED: usize = 1;

// Settings window controls.
const ID_INTRO: i32 = 201;
const ID_PROVIDER_LABEL: i32 = 202;
const ID_PROVIDER: i32 = 203;
const ID_MODEL_LABEL: i32 = 204;
const ID_MODEL: i32 = 205;
const ID_KEY_LABEL: i32 = 206;
const ID_KEY: i32 = 207;
const ID_NOTE: i32 = 208;
const ID_SAVE: i32 = 209;
const ID_CANCEL: i32 = 210;
const ID_VOICE_LABEL: i32 = 211;
const ID_VOICE: i32 = 212;
const ID_VOICE_KEY_LABEL: i32 = 213;
const ID_VOICE_KEY: i32 = 214;
const ID_VOICE_NOTE: i32 = 215;
const ID_DOWNLOAD: i32 = 216;

// Tray menu.
const MENU_OPEN: usize = 301;
const MENU_SETTINGS: usize = 302;
const MENU_RESTART: usize = 303;
const MENU_QUIT: usize = 304;

/// IsDialogMessage sends these for Enter and Esc.
const IDOK_CMD: i32 = 1;
const IDCANCEL_CMD: i32 = 2;

#[derive(Clone, Copy, Default)]
struct Handles {
    main: isize,
    settings: isize,
    font: isize,
    icon: isize,
    /// The push-to-talk keyboard hook, while voice is on.
    hook: isize,
}

/// The brain the app started, and how to reach it.
#[derive(Default)]
struct BrainSlot {
    brain: Option<brain::Ensured>,
    /// Why there is none (an error to show), when there is none.
    problem: Option<String>,
}

struct State {
    settings: Settings,
    running: bool,
    stop: Arc<AtomicBool>,
    brain: Arc<Mutex<BrainSlot>>,
    /// The brain is (re)starting.
    starting: bool,
    /// The running request is spoken: set when the talk keys are released.
    talk: Option<Arc<AtomicBool>>,
    /// A speech model download is running.
    downloading: bool,
    /// The person allowed Drive mode for the mode and app picked now.
    drive_ok: bool,
}

thread_local! {
    static HANDLES: Cell<Handles> = Cell::new(Handles::default());
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn handles() -> Handles {
    HANDLES.with(|h| h.get())
}

fn set_handles(f: impl FnOnce(&mut Handles)) {
    HANDLES.with(|h| {
        let mut v = h.get();
        f(&mut v);
        h.set(v);
    });
}

/// Borrow the state for a short, Win32-free stretch.
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(s.borrow_mut().as_mut().expect("tray state")))
}

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

fn item(parent: isize, id: i32) -> HWND {
    // SAFETY: a child of one of our windows; a missing one is a null HWND.
    unsafe { GetDlgItem(Some(hwnd(parent)), id) }.unwrap_or_default()
}

fn set_text(parent: isize, id: i32, text: &str) {
    // SAFETY: our own control and a string that outlives the call.
    unsafe {
        let _ = SetWindowTextW(item(parent, id), &wide(text));
    }
}

fn get_text(parent: isize, id: i32) -> String {
    // SAFETY: our own control; the buffer outlives the call.
    unsafe {
        let control = item(parent, id);
        let n = GetWindowTextLengthW(control).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(control, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got])
    }
}

fn enable(parent: isize, id: i32, on: bool) {
    // SAFETY: our own control.
    unsafe {
        let _ = EnableWindow(item(parent, id), on);
    }
}

fn send(control: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: a message to our own control with values it expects.
    unsafe { SendMessageW(control, msg, Some(WPARAM(wparam)), Some(LPARAM(lparam))) }.0
}

fn combo_fill(parent: isize, id: i32, items: &[&str], selected: usize) {
    let combo = item(parent, id);
    send(combo, CB_RESETCONTENT, 0, 0);
    for text in items {
        let s = wide(text);
        send(combo, CB_ADDSTRING, 0, s.as_ptr() as isize);
    }
    send(combo, CB_SETCURSEL, selected.min(items.len().saturating_sub(1)), 0);
}

fn combo_selected(parent: isize, id: i32) -> usize {
    send(item(parent, id), CB_GETCURSEL, 0, 0).max(0) as usize
}

fn combo_text(parent: isize, id: i32) -> String {
    let combo = item(parent, id);
    let i = send(combo, CB_GETCURSEL, 0, 0);
    if i < 0 {
        return String::new();
    }
    let n = send(combo, CB_GETLBTEXTLEN, i as usize, 0).max(0) as usize;
    let mut buf = vec![0u16; n + 1];
    send(combo, CB_GETLBTEXT, i as usize, buf.as_mut_ptr() as isize);
    String::from_utf16_lossy(&buf[..n])
}

/// Post a line, a status or the end of a task to the main window from any thread.
fn post(main: isize, msg: u32, text: String) {
    post_with(main, msg, 0, text);
}

/// [`post`] with a wparam, to either of our windows.
fn post_with(win: isize, msg: u32, wparam: usize, text: String) {
    let boxed = Box::into_raw(Box::new(text));
    // SAFETY: the window takes ownership of the box in its procedure;
    // if the post fails the box is reclaimed here.
    unsafe {
        if PostMessageW(Some(hwnd(win)), msg, WPARAM(wparam), LPARAM(boxed as isize)).is_err() {
            drop(Box::from_raw(boxed));
        }
    }
}

/// Take back a string posted with [`post`].
fn take(lparam: LPARAM) -> String {
    if lparam.0 == 0 {
        return String::new();
    }
    // SAFETY: made by `post` with Box::into_raw, taken exactly once.
    *unsafe { Box::from_raw(lparam.0 as *mut String) }
}

fn scale(parent: isize, v: i32) -> i32 {
    // SAFETY: our own window.
    let dpi = unsafe { GetDpiForWindow(hwnd(parent)) }.max(96) as i32;
    v * dpi / 96
}

/// The system's message font at this window's DPI (Segoe UI on Windows 11).
fn make_font(parent: isize) -> isize {
    // SAFETY: plain out-parameter calls; the font is ours to delete.
    unsafe {
        let dpi = GetDpiForWindow(hwnd(parent)).max(96);
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        if SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some(&mut metrics as *mut _ as *mut _),
            0,
            dpi,
        )
        .is_err()
        {
            return 0;
        }
        CreateFontIndirectW(&metrics.lfMessageFont).0 as isize
    }
}

fn apply_font(parent: isize, font: isize) {
    if font == 0 {
        return;
    }
    // SAFETY: enumerating our own children and setting a live font.
    unsafe {
        extern "system" fn each(child: HWND, lparam: LPARAM) -> windows::core::BOOL {
            // SAFETY: WM_SETFONT on our own child with our own font.
            unsafe {
                SendMessageW(child, WM_SETFONT, Some(WPARAM(lparam.0 as usize)), Some(LPARAM(1)));
            }
            true.into()
        }
        let _ = EnumChildWindows(Some(hwnd(parent)), Some(each), LPARAM(font));
    }
}

/// A child control. `class` is a system class (BUTTON, EDIT, STATIC, COMBOBOX).
fn control(parent: isize, class: PCWSTR, text: &str, style: WINDOW_STYLE, id: i32) {
    // SAFETY: a child of our own window; positions come in `layout`.
    unsafe {
        let ex = if class == w!("EDIT") {
            WS_EX_CLIENTEDGE
        } else {
            WINDOW_EX_STYLE(0)
        };
        let _ = CreateWindowExW(
            ex,
            class,
            &wide(text),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            10,
            10,
            Some(hwnd(parent)),
            Some(HMENU(id as isize as *mut _)),
            None,
            None,
        );
    }
}

fn place(parent: isize, id: i32, x: i32, y: i32, w: i32, h: i32) {
    let s = |v| scale(parent, v);
    // SAFETY: moving our own control.
    unsafe {
        let _ = MoveWindow(item(parent, id), s(x), s(y), s(w), s(h), true);
    }
}

/// The client size in 96-DPI units.
fn client_size(parent: isize) -> (i32, i32) {
    let mut r = RECT::default();
    // SAFETY: our own window, a valid out pointer.
    unsafe {
        let _ = GetClientRect(hwnd(parent), &mut r);
    }
    let dpi = unsafe { GetDpiForWindow(hwnd(parent)) }.max(96) as i32;
    ((r.right - r.left) * 96 / dpi, (r.bottom - r.top) * 96 / dpi)
}

// ------------------------------------------------------------------ the icon

/// The tray icon, drawn here so the binary needs no resource file: a filled
/// indigo disc with a white dot, anti-aliased, at the system's small-icon size.
fn make_icon() -> isize {
    // SAFETY: a DIB section and a mask bitmap made, used for the icon and
    // deleted; the pixel buffer is written within its size.
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON).max(16);
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(color) = CreateDIBSection(None::<HDC>, &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return 0;
        };
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (size * size) as usize);
        let c = (size as f32 - 1.0) / 2.0;
        let outer = size as f32 / 2.0 - 0.5;
        let inner = size as f32 * 0.16;
        for y in 0..size {
            for x in 0..size {
                let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
                let disc = (outer - d + 0.5).clamp(0.0, 1.0);
                let dot = (inner - d + 0.5).clamp(0.0, 1.0);
                // Indigo #4F46E5 blended to white in the dot; premultiplied alpha.
                let (r, g, b) = (
                    0x4F as f32 + (255.0 - 0x4F as f32) * dot,
                    0x46 as f32 + (255.0 - 0x46 as f32) * dot,
                    0xE5 as f32 + (255.0 - 0xE5 as f32) * dot,
                );
                let a = disc;
                let px = ((a * 255.0) as u32) << 24 | ((r * a) as u32) << 16 | ((g * a) as u32) << 8 | (b * a) as u32;
                pixels[(y * size + x) as usize] = px;
            }
        }
        let mask = CreateBitmap(size, size, 1, 1, None);
        let icon = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let made = CreateIconIndirect(&icon);
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        made.map(|i| i.0 as isize).unwrap_or(0)
    }
}

fn tray_data(main: isize) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd(main),
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: HICON(handles().icon as *mut _),
        ..Default::default()
    };
    let tip: Vec<u16> = format!("WinDive ({HOTKEY_TEXT})").encode_utf16().collect();
    let n = tip.len().min(data.szTip.len() - 1);
    data.szTip[..n].copy_from_slice(&tip[..n]);
    data
}

fn tray_add(main: isize) {
    let data = tray_data(main);
    // SAFETY: a filled-in structure for our own window.
    unsafe {
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
}

fn tray_remove(main: isize) {
    let data = tray_data(main);
    // SAFETY: as above.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

fn tray_menu(main: isize) {
    // SAFETY: a popup menu of our own, shown and destroyed here.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let open = wide(&format!("Open WinDive\t{HOTKEY_TEXT}"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, &open);
        let _ = AppendMenuW(menu, MF_STRING, MENU_SETTINGS, w!("Settings…"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_RESTART, w!("Restart brain"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit WinDive"));
        let _ = SetMenuDefaultItem(menu, MENU_OPEN as u32, 0);
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // The menu closes when the user clicks elsewhere only if our window
        // is in front first (documented TrackPopupMenu behavior).
        let _ = SetForegroundWindow(hwnd(main));
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, at.x, at.y, Some(0), hwnd(main), None);
        let _ = PostMessageW(Some(hwnd(main)), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

// ------------------------------------------------------------------ windows

fn register(class: PCWSTR, proc_: WNDPROC, icon: isize) -> Result<(), String> {
    // SAFETY: a class for our own window procedure, registered once.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).map_err(|e| e.to_string())?.into();
        let wc = WNDCLASSW {
            lpfnWndProc: proc_,
            hInstance: instance,
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
            hIcon: HICON(icon as *mut _),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(format!(
                "cannot register the window class: {}",
                windows::core::Error::from_thread()
            ));
        }
    }
    Ok(())
}

/// WinDive's windows are never in a screenshot WinDive takes: the model
/// must not see (or act on) them. Debug builds can opt out to take
/// screenshots of the UI itself; release builds always exclude them.
fn exclude_from_capture() -> bool {
    !(cfg!(debug_assertions) && std::env::var("WINDIVE_TRAY_SHOW_IN_CAPTURE").as_deref() == Ok("1"))
}

/// Ask the person about a held step: the pill opens on the UI thread.
fn ask_person(main: isize, summary: &str, countdown: std::time::Duration) -> std::sync::mpsc::Receiver<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    let q = Box::into_raw(Box::new(pill::Question {
        summary: summary.to_string(),
        countdown,
        answer: tx,
    }));
    // SAFETY: main_proc takes ownership of the box; reclaimed if the post fails
    // (its sender drops, which answers "no").
    unsafe {
        if PostMessageW(Some(hwnd(main)), WM_CONFIRM, WPARAM(0), LPARAM(q as isize)).is_err() {
            drop(Box::from_raw(q));
        }
    }
    post(main, WM_LINE, format!("⏸ Waiting for you: {summary}"));
    rx
}

/// Set when the person clears the drawings during a run (ID_CLEAR); the
/// session tells the brain.
fn ink_cleared() -> Arc<AtomicBool> {
    static FLAG: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();
    FLAG.get_or_init(|| Arc::new(AtomicBool::new(false))).clone()
}

/// Paint a drawing: on the UI thread.
fn show_ink(main: isize, drawing: &windive_client_core::draw::Ink) {
    let d = Box::into_raw(Box::new(drawing.clone()));
    // SAFETY: main_proc takes ownership of the box; reclaimed if the post fails.
    unsafe {
        if PostMessageW(Some(hwnd(main)), WM_INK, WPARAM(0), LPARAM(d as isize)).is_err() {
            drop(Box::from_raw(d));
        }
    }
}

/// Show where a step lands: the overlay is drawn on the UI thread.
fn show_act(main: isize, hint: &windive_client_core::session::ActHint) {
    let h = Box::into_raw(Box::new(hint.clone()));
    // SAFETY: main_proc takes ownership of the box; reclaimed if the post fails.
    unsafe {
        if PostMessageW(Some(hwnd(main)), WM_ACT, WPARAM(0), LPARAM(h as isize)).is_err() {
            drop(Box::from_raw(h));
        }
    }
}

fn top_window(class: PCWSTR, title: &str, w: i32, h: i32) -> Result<isize, String> {
    // SAFETY: a top-level window of our own class.
    unsafe {
        let made = CreateWindowExW(
            WS_EX_APPWINDOW,
            class,
            &wide(title),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_THICKFRAME | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            w,
            h,
            None,
            None,
            None,
            None,
        )
        .map_err(|e| format!("cannot create the window: {e}"))?;
        // Never in a screenshot WinDive takes: the model must not see (or
        // act on) WinDive's own window. Windows 10 2004 and later. Debug
        // builds can opt out to take screenshots of the UI itself; release
        // builds always exclude it.
        if exclude_from_capture() {
            let _ = SetWindowDisplayAffinity(made, WDA_EXCLUDEFROMCAPTURE);
        }
        // Scale the 96-DPI size to the window's monitor.
        let dpi = GetDpiForWindow(made).max(96) as i32;
        let _ = SetWindowPos(
            made,
            None,
            0,
            0,
            w * dpi / 96,
            h * dpi / 96,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        Ok(made.0 as isize)
    }
}

fn show(raw: isize) {
    // SAFETY: our own window.
    unsafe {
        let _ = ShowWindow(hwnd(raw), SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd(raw));
    }
}

fn hide(raw: isize) {
    // SAFETY: our own window.
    unsafe {
        let _ = ShowWindow(hwnd(raw), SW_HIDE);
    }
}

fn visible(raw: isize) -> bool {
    // SAFETY: our own window.
    unsafe { IsWindowVisible(hwnd(raw)).as_bool() }
}

fn build_main(main: isize) {
    let st = |s: u32| WINDOW_STYLE(s);
    control(
        main,
        w!("STATIC"),
        "What should WinDive do?",
        WINDOW_STYLE(0),
        ID_PROMPT,
    );
    control(main, w!("EDIT"), "", WS_TABSTOP | st(ES_AUTOHSCROLL as u32), ID_REQUEST);
    control(
        main,
        w!("BUTTON"),
        "Go",
        WS_TABSTOP | st(BS_DEFPUSHBUTTON as u32),
        ID_GO,
    );
    control(
        main,
        w!("BUTTON"),
        "Stop",
        WS_TABSTOP | st(BS_PUSHBUTTON as u32),
        ID_STOP,
    );
    control(main, w!("STATIC"), "Mode", WINDOW_STYLE(0), ID_MODE_LABEL);
    control(
        main,
        w!("COMBOBOX"),
        "",
        WS_TABSTOP | WS_VSCROLL | st(CBS_DROPDOWNLIST as u32),
        ID_MODE,
    );
    control(
        main,
        w!("BUTTON"),
        "Let an agent drive",
        WS_TABSTOP | st(BS_PUSHBUTTON as u32),
        ID_AGENT,
    );
    control(
        main,
        w!("BUTTON"),
        "Hands-free",
        WS_TABSTOP | st(BS_PUSHBUTTON as u32),
        ID_HANDS,
    );
    control(main, w!("STATIC"), "Brain", WINDOW_STYLE(0), ID_BRAIN_LABEL);
    control(
        main,
        w!("COMBOBOX"),
        "",
        WS_TABSTOP | WS_VSCROLL | st(CBS_DROPDOWNLIST as u32),
        ID_BRAIN,
    );
    control(
        main,
        w!("COMBOBOX"),
        "",
        WS_TABSTOP | WS_VSCROLL | st(CBS_DROPDOWNLIST as u32),
        ID_CLAUDE_MODEL,
    );
    control(main, w!("STATIC"), "Replies", WINDOW_STYLE(0), ID_REPLIES_LABEL);
    control(
        main,
        w!("COMBOBOX"),
        "",
        WS_TABSTOP | WS_VSCROLL | st(CBS_DROPDOWNLIST as u32),
        ID_REPLIES,
    );
    control(
        main,
        w!("BUTTON"),
        "Show WinDive's cursor",
        WS_TABSTOP | st(BS_AUTOCHECKBOX as u32),
        ID_CURSOR,
    );
    control(main, w!("BUTTON"), "Clear drawings", WS_TABSTOP, ID_CLEAR);
    control(main, w!("STATIC"), "App", WINDOW_STYLE(0), ID_APP_LABEL);
    control(
        main,
        w!("COMBOBOX"),
        "",
        WS_TABSTOP | WS_VSCROLL | st(CBS_DROPDOWNLIST as u32),
        ID_APP,
    );
    control(
        main,
        w!("BUTTON"),
        "Refresh",
        WS_TABSTOP | st(BS_PUSHBUTTON as u32),
        ID_REFRESH,
    );
    control(
        main,
        w!("EDIT"),
        "",
        WS_VSCROLL | st(ES_MULTILINE as u32) | st(ES_READONLY as u32) | st(ES_AUTOVSCROLL as u32),
        ID_LOG,
    );
    control(main, w!("STATIC"), "", st(SS_ENDELLIPSIS), ID_STATUS);
    control(
        main,
        w!("BUTTON"),
        "Settings…",
        WS_TABSTOP | st(BS_PUSHBUTTON as u32),
        ID_SETTINGS,
    );
    send(item(main, ID_LOG), EM_SETLIMITTEXT, 0, 0);
    enable(main, ID_STOP, false);
    let labels: Vec<&str> = MODES.iter().map(|(_, label)| *label).collect();
    let mode = with_state(|s| s.settings.mode());
    let at = MODES.iter().position(|(m, _)| *m == mode).unwrap_or(0);
    combo_fill(main, ID_MODE, &labels, at);
    let brains: Vec<&str> = BRAINS.iter().map(|(_, label)| *label).collect();
    let brain = with_state(|s| s.settings.brain.clone());
    let at = BRAINS.iter().position(|(id, _)| *id == brain).unwrap_or(0);
    combo_fill(main, ID_BRAIN, &brains, at);
    let models: Vec<&str> = CLAUDE_MODELS.iter().map(|(_, label)| *label).collect();
    let (model, claude) = with_state(|s| (s.settings.claude_model.clone(), s.settings.brain == app::CLAUDE_CODE));
    let at = CLAUDE_MODELS.iter().position(|(id, _)| *id == model).unwrap_or(0);
    combo_fill(main, ID_CLAUDE_MODEL, &models, at);
    enable(main, ID_CLAUDE_MODEL, claude);
    let replies: Vec<&str> = REPLIES.iter().map(|(_, label)| *label).collect();
    let (chosen, cursor) = with_state(|s| (s.settings.replies.clone(), s.settings.cursor));
    let at = REPLIES.iter().position(|(id, _)| *id == chosen).unwrap_or(0);
    combo_fill(main, ID_REPLIES, &replies, at);
    // SAFETY: a checkbox of our own window.
    unsafe {
        SendMessageW(
            GetDlgItem(Some(hwnd(main)), ID_CURSOR).unwrap_or_default(),
            BM_SETCHECK,
            Some(WPARAM(if cursor { BST_CHECKED } else { 0 })),
            None,
        );
    }
    refresh_apps(main);
}

fn layout_main(main: isize) {
    let (w, h) = client_size(main);
    let m = 16;
    let button = 84;
    place(main, ID_PROMPT, m, 14, w - 2 * m, 20);
    place(main, ID_REQUEST, m, 38, w - 2 * m - 2 * button - 16, 28);
    place(main, ID_GO, w - m - 2 * button - 8, 38, button, 28);
    place(main, ID_STOP, w - m - button, 38, button, 28);
    place(main, ID_MODE_LABEL, m, 84, 44, 20);
    let mode_w = (w - 2 * m - 48 - 150 - 8).min(380);
    place(main, ID_MODE, m + 48, 80, mode_w, 240);
    place(main, ID_AGENT, m + 48 + mode_w + 8, 79, 150, 28);
    place(main, ID_HANDS, m + 48 + mode_w + 8, 115, 150, 28);
    place(main, ID_APP_LABEL, m, 120, 44, 20);
    place(main, ID_APP, m + 48, 116, (w - 2 * m - 48 - button - 8).min(280), 300);
    place(
        main,
        ID_REFRESH,
        m + 48 + (w - 2 * m - 48 - button - 8).min(280) + 8,
        115,
        button,
        28,
    );
    place(main, ID_BRAIN_LABEL, m, 156, 44, 20);
    place(main, ID_BRAIN, m + 48, 152, (w - 2 * m - 48 - button - 8).min(280), 120);
    place(
        main,
        ID_CLAUDE_MODEL,
        m + 48 + (w - 2 * m - 48 - button - 8).min(280) + 8,
        152,
        220,
        160,
    );
    place(main, ID_REPLIES_LABEL, m, 192, 48, 20);
    place(
        main,
        ID_REPLIES,
        m + 48,
        188,
        (w - 2 * m - 48 - button - 8).min(280),
        120,
    );
    place(
        main,
        ID_CURSOR,
        m + 48 + (w - 2 * m - 48 - button - 8).min(280) + 12,
        188,
        190,
        28,
    );
    place(
        main,
        ID_CLEAR,
        m + 48 + (w - 2 * m - 48 - button - 8).min(280) + 12 + 196,
        187,
        130,
        28,
    );
    let log_top = 228;
    let bottom = 28 + 12;
    place(main, ID_LOG, m, log_top, w - 2 * m, (h - log_top - m - bottom).max(40));
    place(main, ID_STATUS, m, h - m - 24, w - 2 * m - 110, 20);
    place(main, ID_SETTINGS, w - m - 100, h - m - 28, 100, 28);
}

fn refresh_apps(main: isize) {
    let own = unsafe { GetCurrentProcessId() };
    let apps = app::pickable_apps(&probe::raw_windows(), &probe::image_path, own);
    let mut items: Vec<&str> = vec![WHOLE_SCREEN];
    items.extend(apps.iter().map(String::as_str));
    let wanted = with_state(|s| s.settings.app.clone());
    let at = items
        .iter()
        .position(|a| !wanted.is_empty() && a.eq_ignore_ascii_case(&wanted))
        .unwrap_or(0);
    combo_fill(main, ID_APP, &items, at);
}

fn append_log(main: isize, line: &str) {
    let log = item(main, ID_LOG);
    // SAFETY: EM_ messages to our own read-only edit with a live string.
    unsafe {
        let n = GetWindowTextLengthW(log).max(0) as usize;
        SendMessageW(log, EM_SETSEL, Some(WPARAM(n)), Some(LPARAM(n as isize)));
        let text = wide(&format!("{line}\r\n"));
        SendMessageW(
            log,
            EM_REPLACESEL,
            Some(WPARAM(0)),
            Some(LPARAM(text.as_ptr() as isize)),
        );
    }
}

fn set_status(main: isize, text: &str) {
    set_text(main, ID_STATUS, text);
}

fn status_ready() -> String {
    let (spec, voice_on) = with_state(|s| (s.settings.spec(), voice_on(&s.settings)));
    let talk = if voice_on {
        format!("hold {TALK_KEYS} to talk")
    } else {
        format!("{HOTKEY_TEXT} opens this window")
    };
    format!("Ready · model {spec} · {talk} · Esc twice stops")
}

fn set_running(main: isize, running: bool) {
    with_state(|s| s.running = running);
    enable(main, ID_GO, !running);
    enable(main, ID_AGENT, !running);
    enable(main, ID_HANDS, !running);
    enable(main, ID_BRAIN, !running);
    enable(
        main,
        ID_CLAUDE_MODEL,
        !running && with_state(|s| s.settings.brain == app::CLAUDE_CODE),
    );
    enable(main, ID_REPLIES, !running);
    enable(main, ID_STOP, running);
    enable(main, ID_MODE, !running);
    enable(main, ID_APP, !running);
    enable(main, ID_REFRESH, !running);
    enable(main, ID_REQUEST, !running);
    if !running {
        // SAFETY: focus to our own control.
        unsafe {
            let _ = SetFocus(Some(item(main, ID_REQUEST)));
        }
    }
}

fn open_ask(main: isize) {
    show(main);
    // SAFETY: select-all and focus in our own edit.
    unsafe {
        let request = item(main, ID_REQUEST);
        SendMessageW(request, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let _ = SetFocus(Some(request));
    }
}

// ------------------------------------------------------------------ brain

/// (Re)start the brain with the saved settings, on a worker thread.
fn restart_brain(main: isize) {
    let (running, slot, settings) = with_state(|s| (s.running, s.brain.clone(), s.settings.clone()));
    if running {
        append_log(main, "Stop the current request before restarting the brain.");
        return;
    }
    with_state(|s| s.starting = true);
    set_status(main, &format!("Starting the brain (model {})…", settings.spec()));
    std::thread::spawn(move || {
        // Stop the old one first: it holds the port.
        {
            let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
            g.brain = None;
            g.problem = None;
        }
        let exe = std::env::current_exe().unwrap_or_default();
        let outcome = match brain::app_python(&exe) {
            None => Err(brain::NO_PYTHON.to_string()),
            Some(python) => {
                let mut env = app::brain_env(&settings, &credentials::load);
                if let Some(stt) = test_stt() {
                    for (name, value) in &mut env {
                        if name == "WINDIVE_STT" {
                            *value = stt.clone();
                        }
                    }
                }
                brain::start_for_app(DEFAULT_BRAIN_URL, &python, &env, brain::START_WAIT)
            }
        };
        let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
        match outcome {
            Ok(ensured) => {
                let notes = ensured.started.as_ref().map(|b| b.notes()).unwrap_or_default();
                g.brain = Some(ensured);
                drop(g);
                for note in notes {
                    post(main, WM_LINE, format!("brain {note}"));
                }
                post(main, WM_BRAIN, String::new());
            }
            Err(e) => {
                g.problem = Some(e.clone());
                drop(g);
                post(main, WM_BRAIN, e);
            }
        }
    });
}

// ------------------------------------------------------------------ push to talk

/// Debug builds only: a speech spec that replaces the chosen voice, to test
/// push to talk without a speech model (`fake:open the settings` hears that
/// sentence in anything audible). Release builds never read it.
fn test_stt() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("WINDIVE_TRAY_TEST_STT")
        .ok()
        .filter(|s| s.starts_with("fake:"))
}

/// Push to talk is on: a voice is picked (or a debug test speech spec is set).
fn voice_on(settings: &Settings) -> bool {
    test_stt().is_some() || settings.voice().stt != "off"
}

/// The main window, for the keyboard hook (which has no context of its own).
static TALK_WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The talk keys are down: Space is the user's until they are released.
static TALKING: AtomicBool = AtomicBool::new(false);

fn held(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: a plain state query.
    (unsafe { GetAsyncKeyState(vk.0 as i32) } as u16) & 0x8000 != 0
}

fn post_talk(down: bool) {
    let main = TALK_WINDOW.load(Ordering::SeqCst);
    // SAFETY: a message to our own window; nothing is passed by pointer.
    unsafe {
        let _ = PostMessageW(Some(hwnd(main)), WM_TALK, WPARAM(down as usize), LPARAM(0));
    }
}

/// Hold Ctrl+Space to talk. Space is kept from the app in front while the
/// keys are held (as the Mac app does), Ctrl is not. Synthetic input
/// (LLKHF_INJECTED: WinDive's own typing, other tools) never talks. Runs on
/// the UI thread between messages, so it only posts and returns.
extern "system" fn talk_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_KEYBOARD_LL with HC_ACTION, lparam is a KBDLLHOOKSTRUCT.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let message = wparam.0 as u32;
        let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        let up = message == WM_KEYUP || message == WM_SYSKEYUP;
        let injected = key.flags.0 & LLKHF_INJECTED.0 != 0;
        let vk = key.vkCode as u16;
        if !injected && vk == VK_SPACE.0 {
            if TALKING.load(Ordering::SeqCst) {
                if up {
                    TALKING.store(false, Ordering::SeqCst);
                    post_talk(false);
                }
                return LRESULT(1); // key repeats while talking, and the release
            }
            let chord = held(VK_CONTROL) && !held(VK_SHIFT) && !held(VK_MENU) && !held(VK_LWIN) && !held(VK_RWIN);
            if down && chord {
                TALKING.store(true, Ordering::SeqCst);
                post_talk(true);
                return LRESULT(1);
            }
        } else if !injected
            && up
            && [VK_CONTROL.0, VK_LCONTROL.0, VK_RCONTROL.0].contains(&vk)
            && TALKING.swap(false, Ordering::SeqCst)
        {
            post_talk(false); // Ctrl let go first: that ends it too
        }
    }
    // SAFETY: pass everything else on.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Install the talk-keys hook while voice is on, remove it while it is off:
/// with voice off, Ctrl+Space stays the front app's.
fn set_talk_hook(main: isize, on: bool) {
    TALK_WINDOW.store(main, Ordering::SeqCst);
    let current = handles().hook;
    if on && current == 0 {
        // SAFETY: a low-level hook for this process's UI thread, which pumps messages.
        let made = unsafe {
            let instance: Option<HINSTANCE> = GetModuleHandleW(None).ok().map(Into::into);
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(talk_hook), instance, 0)
        };
        match made {
            Ok(hook) => set_handles(|h| h.hook = hook.0 as isize),
            Err(e) => append_log(main, &format!("⚠ {TALK_KEYS} for push to talk is not available: {e}")),
        }
    } else if !on && current != 0 {
        // SAFETY: our own hook, removed once.
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(current as *mut _));
        }
        set_handles(|h| h.hook = 0);
        TALKING.store(false, Ordering::SeqCst);
    }
}

/// The talk keys went down: start a spoken request, and show the window
/// without taking the keyboard from the app the user is talking about.
fn talk_down(main: isize) {
    let released = Arc::new(AtomicBool::new(false));
    if start_request(main, Some(released.clone()), false, false) {
        with_state(|s| s.talk = Some(released));
        // SAFETY: our own window, shown without activating it.
        unsafe {
            let _ = ShowWindow(hwnd(main), SW_SHOWNOACTIVATE);
        }
    } else if with_state(|s| s.running) {
        append_log(main, "⚠ Still working on the last request: wait for it, or press Stop.");
    } else {
        // The log says why (no speech model, no brain...): show it.
        // SAFETY: as above.
        unsafe {
            let _ = ShowWindow(hwnd(main), SW_SHOWNOACTIVATE);
        }
    }
}

// ------------------------------------------------------------------ requests

struct Request {
    /// Typed; None for push to talk.
    text: Option<String>,
    /// Push to talk: set when the talk keys are released.
    released: Option<Arc<AtomicBool>>,
    mode: Mode,
    app: Option<String>,
    /// No request of its own: an agent drives through the brain's MCP server.
    agent: bool,
    /// Hands-free: the microphone stays open until Stop; requests start
    /// with "WinDive", and replies are spoken.
    hands_free: bool,
    /// Hands-free requests go to the person's Claude Code.
    claude: bool,
    /// Hands-free goes to Gemini Live (live mode).
    live: bool,
    /// Claude Code's model (`CLAUDE_MODELS` id), read on the UI thread.
    claude_model: String,
    /// Replies are spoken / written on the screen (Settings::replies).
    speak: bool,
    show: bool,
}

/// Shown when hands-free listening starts.
const HANDS_FREE_ON: &str = "🎙 Hands-free: say \"WinDive\" once, then talk normally; pauses are fine. After 30 s \
     of quiet, or \"thanks\", say \"WinDive\" again. \"Stop\" stops a task. Stop or Esc twice turns listening off.";

/// Shown while an agent may drive.
const AGENT_WAITING: &str = "🤖 Waiting for your agent. In Claude Code, ask it to use WinDive (windive_observe, \
     windive_act). Stop or Esc twice ends it.";

/// Start a typed request (`released` None) or a spoken one. Returns whether
/// it started; when not, the log says why (a busy app says nothing here).
fn start_request(main: isize, released: Option<Arc<AtomicBool>>, agent: bool, hands_free: bool) -> bool {
    if with_state(|s| s.running) {
        return false;
    }
    // A new request starts on a clean screen.
    ink::clear();
    ink_cleared().store(false, Ordering::SeqCst);
    let spoken = released.is_some();
    let text = get_text(main, ID_REQUEST).trim().to_string();
    if !spoken && !agent && !hands_free && text.is_empty() {
        return false;
    }
    let mode = MODES[combo_selected(main, ID_MODE).min(MODES.len() - 1)].0;
    let picked = combo_text(main, ID_APP);
    let settings = with_state(|s| {
        s.settings.mode = mode.as_str().into();
        s.settings.app = if picked == WHOLE_SCREEN {
            String::new()
        } else {
            picked.clone()
        };
        s.settings.clone()
    });
    let _ = settings.save();
    let has_key = settings
        .provider()
        .key_env
        .is_none_or(|v| credentials::load(v).is_some());
    // Claude Code or Gemini Live plans hands-free requests: the model in
    // Settings is not used then.
    let why = if hands_free && !settings.brain.is_empty() {
        let has_gemini = credentials::load("GEMINI_API_KEY").is_some_and(|k| !k.trim().is_empty());
        app::own_brain_not_ready(&settings, has_gemini, mode, &picked)
    } else {
        app::not_ready(&settings, has_key, mode, &picked)
    };
    if let Some(why) = why {
        append_log(main, &format!("⚠ {why}"));
        return false;
    }
    // Drive uses the person's own mouse and keyboard: ask first, once for
    // this mode and app.
    if mode == Mode::Drive && !with_state(|s| s.drive_ok) {
        let app = (picked != WHOLE_SCREEN && !picked.is_empty()).then_some(picked.as_str());
        if !ask_drive(&app::drive_question(app)) {
            append_log(main, "Drive mode not allowed: nothing was done.");
            return false;
        }
        with_state(|s| s.drive_ok = true);
        append_log(main, "Drive mode allowed for this mode and app.");
        if spoken {
            // The box took the talk keys' release: nothing was recorded.
            append_log(main, &format!("Hold {TALK_KEYS} again to talk."));
            return false;
        }
    }
    // Gemini Live hears the microphone itself: no speech model needed.
    if spoken || (hands_free && !settings.live()) {
        let has_voice_key = settings.voice().key_env.is_none_or(|v| credentials::load(v).is_some());
        if test_stt().is_none()
            && let Some(why) = app::talk_not_ready(&settings, has_voice_key)
        {
            append_log(main, &format!("⚠ {why}"));
            return false;
        }
    }
    let (slot, stop, starting) = with_state(|s| (s.brain.clone(), s.stop.clone(), s.starting));
    let conn = {
        let g = slot.lock().unwrap_or_else(|e| e.into_inner());
        g.brain.as_ref().map(|b| (b.url.clone(), b.owner_token.clone())).ok_or(
            g.problem
                .clone()
                .unwrap_or_else(|| "The brain is still starting; try again in a moment.".into()),
        )
    };
    let (url, token) = match conn {
        Ok(c) => c,
        Err(why) => {
            let why = if starting && why.contains("still starting") {
                why
            } else {
                format!("No brain: {why}")
            };
            append_log(main, &format!("⚠ {why}"));
            return false;
        }
    };
    let request = Request {
        text: (!spoken && !agent && !hands_free).then(|| text.clone()),
        released,
        mode,
        app: (picked != WHOLE_SCREEN && !picked.is_empty()).then_some(picked),
        agent,
        hands_free,
        claude: hands_free && with_state(|s| s.settings.brain == app::CLAUDE_CODE),
        live: hands_free && with_state(|s| s.settings.live()),
        claude_model: with_state(|s| s.settings.claude_model.clone()),
        speak: with_state(|s| s.settings.speaks()),
        show: with_state(|s| s.settings.shows()),
    };
    stop.store(false, Ordering::SeqCst);
    set_running(main, true);
    append_log(main, "");
    if hands_free {
        append_log(main, HANDS_FREE_ON);
        if request.claude {
            append_log(
                main,
                "🤖 Claude Code is the brain: it acts through WinDive's tools and safety gate.",
            );
        }
        set_status(main, "Hands-free: say \"WinDive, …\" · Stop or Esc twice ends it");
    } else if agent {
        append_log(main, AGENT_WAITING);
        set_status(main, "An agent may drive · Stop or Esc twice ends it");
    } else if spoken {
        append_log(main, &format!("🎤 Listening… let go of {TALK_KEYS} to send"));
        set_status(
            main,
            &format!("Listening… let go of {TALK_KEYS} to send · Esc twice stops"),
        );
    } else {
        append_log(main, &format!("▶ {text}"));
        set_status(main, "Working… Esc twice or Stop to stop");
    }
    std::thread::spawn(move || {
        // A panic in the run must still end it: the tray otherwise stays
        // "running" and Stop has nothing to stop.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_request(main, &request, &url, token, stop, |line| post(main, WM_LINE, line))
        }))
        .unwrap_or_else(|panic| {
            let why = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            Err(format!("WinDive hit an internal error and stopped this run: {why}"))
        });
        // If the brain died, its own output says why.
        let result = result.map_err(|e| {
            let mut g = slot.lock().unwrap_or_else(|p| p.into_inner());
            match g
                .brain
                .as_mut()
                .and_then(|b| b.started.as_mut())
                .and_then(|b| b.exited())
            {
                Some(why) => {
                    g.brain = None;
                    g.problem = Some("the brain stopped; choose Restart brain".into());
                    format!("{e}\n{why}")
                }
                None => e,
            }
        });
        post(
            main,
            WM_DONE,
            match result {
                Ok(()) => String::new(),
                Err(e) => e,
            },
        );
    });
    true
}

/// One request, start to end, on a worker thread.
fn run_request(
    main: isize,
    r: &Request,
    url: &str,
    owner_token: Option<String>,
    stop: Arc<AtomicBool>,
    output: impl Fn(String),
) -> Result<(), String> {
    // Push to talk records from the moment the keys go down: the session,
    // consent and first frame come while the user is already speaking.
    let mut mic = match &r.released {
        Some(_) => Some(mic::Mic::start()?),
        None if r.hands_free => Some(mic::Mic::start()?),
        None => None,
    };
    // Hands-free answers aloud with Windows' own voice, and the microphone
    // is muted while it speaks.
    let speaker = if r.hands_free && r.speak {
        match speak::Speaker::start() {
            Ok(s) => Some(Arc::new(s)),
            Err(why) => {
                output(format!("⚠ {why}. Replies are shown here only."));
                None
            }
        }
    } else {
        None
    };
    let mut claude = if r.claude {
        Some(start_claude(main, url, speaker.clone(), r.show, &r.claude_model)?)
    } else {
        None
    };
    // Which microphone, and whether it can hear anything: said before the
    // session, so a muted mic is known while the user still speaks.
    let heard_from = mic.as_ref().map(|m| (m.device.clone(), m.muted, m.peak()));
    if let Some((device, muted, _)) = &heard_from {
        output(format!("Recording from {device}"));
        if *muted && let Some(hint) = mic::silence_hint(device, true, 0) {
            output(format!("⚠ {hint}"));
        }
    }
    super::init()?;
    let target = r.app.as_deref().map(super::find_target).transpose()?;
    let backends = super::backends(target, r.mode == Mode::Background)?;
    let monitor = monitor::Monitor::start()?;
    let args = Args {
        brain: url.to_string(),
        text: r.text.clone(),
        mode: r.mode,
        private: r.app.clone(),
        fake: false,
        seconds: TASK_SECONDS,
        yes: false,
    };
    let what = match &r.app {
        Some(name) => format!("only the windows of {name} (Private mode)"),
        None => "your full screen (display 1)".into(),
    };
    let until = if r.agent || r.hands_free {
        "until you press Stop"
    } else {
        "until this request ends"
    };
    let sharing = format!(
        "Sharing {what} {until}. Windows draws a yellow border around what is shared. \
         Press Esc twice, or Stop, to stop everything."
    );
    let gate = Gate::new(consent::default_path(), false, Box::new(ask_consent)).sharing(sharing);
    let hooks = RunHooks {
        target: target.unwrap_or(FAKE_TARGET),
        user_events: Box::new(move || monitor.drain_or_stop(&stop)),
        consent: Some(gate),
        owner_token,
        listen: if r.hands_free {
            let muted = speaker.as_ref().map(|s| s.speaking());
            mic.take().map(|mic| runner::Listen {
                live: r.live,
                hand_off: claude.take().map(|mut claude| {
                    Box::new(move |text: &str, stop: bool| {
                        if stop {
                            claude.stop();
                        } else if let Err(e) = claude.ask(text) {
                            post(main, WM_LINE, format!("✗ {e}"));
                        }
                    }) as runner::HandOff
                }),
                mic: Box::new(move |wait| {
                    let heard = mic.poll(wait)?;
                    // Its own voice is silence to the listener.
                    match heard {
                        runner::Heard::Audio(pcm) if muted.as_ref().is_some_and(|m| m.load(Ordering::SeqCst)) => {
                            Ok(runner::Heard::Audio(vec![0; pcm.len()]))
                        }
                        heard => Ok(heard),
                    }
                }) as runner::Speech,
            })
        } else {
            None
        },
        speech: mic.zip(r.released.clone()).map(|(mic, released)| {
            Box::new(move |wait| {
                if released.load(Ordering::SeqCst) {
                    mic.stop(); // the rest of the buffer, then Ended
                }
                mic.poll(wait)
            }) as runner::Speech
        }),
        // Stop and Esc twice end it through the user monitor.
        agent: (r.agent || r.hands_free).then(|| Box::new(|| true) as runner::Agent),
        ask: Some(Box::new(move |summary: &str, countdown| {
            ask_person(main, summary, countdown)
        })),
        // start_request asked the person before any Drive run.
        drive_consent: r.mode == Mode::Drive,
        show: Some(Box::new(move |hint: &windive_client_core::session::ActHint| {
            show_act(main, hint)
        })),
        ink: Some((
            Box::new(move |drawing: &windive_client_core::draw::Ink| show_ink(main, drawing)),
            ink_cleared(),
        )),
    };
    let hands_free = r.hands_free;
    let show = r.show;
    let result = runner::run_with_output(crate::CLIENT_NAME, &args, backends, hooks, |line| {
        if let Some(a) = line.strip_prefix(runner::ANSWERED_PREFIX) {
            // SAFETY: a message to our own window; nothing is passed by pointer.
            unsafe {
                let _ = PostMessageW(Some(hwnd(main)), WM_PILL_CLOSE, WPARAM(0), LPARAM(0));
            }
            output(format!("ðŸ—£ You said {a}"));
        }
        if show && let Some(text) = app::caption_text(&line) {
            post(main, WM_CAPTION, text);
        }
        if let Some(speaker) = &speaker
            && let Some(reply) = app::spoken_reply(&line)
        {
            speaker.say(&reply);
        }
        let pretty = if hands_free {
            app::hands_free_line(&line)
        } else {
            app::pretty_line(&line)
        };
        if let Some(pretty) = pretty {
            output(pretty);
        }
    });
    // "No speech heard" from a mic that recorded nothing: say why.
    match (result, heard_from) {
        (Err(e), Some((device, muted, peak))) if e == "No speech heard" => {
            let hint = mic::silence_hint(&device, muted, peak.load(Ordering::Relaxed));
            Err(hint.map_or(e.clone(), |h| format!("{e}. {h}")))
        }
        (result, _) => result,
    }
}

/// The person's Claude Code, ready to take hands-free requests: what it
/// does shows in the log, and its answer is shown and said.
fn start_claude(
    main: isize,
    url: &str,
    speaker: Option<Arc<speak::Speaker>>,
    show: bool,
    chosen: &str,
) -> Result<agent::Claude, String> {
    let exe = agent::find_claude().ok_or(app::NO_CLAUDE)?;
    let python = std::env::current_exe()
        .ok()
        .and_then(|e| brain::app_python(&e))
        .ok_or(brain::NO_PYTHON)?;
    let port = url
        .rsplit(':')
        .next()
        .and_then(|rest| rest.split('/').next())
        .and_then(|p| p.parse().ok())
        .unwrap_or(8765);
    let workdir = Settings::path()
        .and_then(|p| p.parent().map(|d| d.join("claude-code")))
        .ok_or("cannot find the WinDive folder")?;
    // WINDIVE_CLAUDE_MODEL, when set, wins over the tray's choice. (A
    // worker thread: the tray's state lives on the UI thread only.)
    let model = std::env::var("WINDIVE_CLAUDE_MODEL")
        .ok()
        .filter(|m| !m.is_empty())
        .or_else(|| Some(chosen.to_string()).filter(|m| !m.is_empty()));
    let on: agent::OnEvent = Arc::new(move |event| match event {
        agent::Event::Tool(what) => post(main, WM_LINE, format!("🤖 {what}")),
        agent::Event::Reply(text) => {
            if let Some(s) = &speaker {
                s.say(&text);
            }
            if show {
                post(main, WM_CAPTION, text.clone());
            }
            post(main, WM_LINE, format!("Claude Code: {text}"));
        }
        agent::Event::Failed(why) => {
            if let Some(s) = &speaker {
                s.say("That did not work.");
            }
            post(main, WM_LINE, format!("✗ Claude Code: {why}"));
        }
        agent::Event::Ready(_) => {}
    });
    agent::Claude::new(exe, &python, port, workdir, model, on)
}

/// The consent question as a Yes/No box, before the first frame.
/// The Drive question as a Yes/No box; No is the default button.
fn ask_drive(question: &str) -> bool {
    let text = wide(question);
    // SAFETY: a modal box with live strings.
    let answer = unsafe {
        MessageBoxW(
            None,
            &text,
            w!("WinDive: use your mouse and keyboard?"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND | MB_TOPMOST,
        )
    };
    answer == IDYES
}

fn ask_consent(question: &str) -> Option<String> {
    // The terminal wording asks for Enter; a box has buttons.
    let question = question.split(" Press Enter").next().unwrap_or(question);
    let text = wide(&format!("{question}\n\nAllow WinDive to share this now?"));
    // SAFETY: a modal box with live strings.
    let answer = unsafe {
        MessageBoxW(
            None,
            &text,
            w!("WinDive: before the first screenshot"),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
        )
    };
    Some(if answer == IDYES { "y" } else { "n" }.into())
}

// ------------------------------------------------------------------ settings window

fn build_settings(win: isize) {
    let st = |s: u32| WINDOW_STYLE(s);
    control(win, w!("STATIC"), "", WINDOW_STYLE(0), ID_INTRO);
    control(
        win,
        w!("STATIC"),
        "Model that plans your requests",
        WINDOW_STYLE(0),
        ID_PROVIDER_LABEL,
    );
    control(
        win,
        w!("COMBOBOX"),
        "",
        WS_TABSTOP | WS_VSCROLL | st(CBS_DROPDOWNLIST as u32),
        ID_PROVIDER,
    );
    control(win, w!("STATIC"), "Model name", WINDOW_STYLE(0), ID_MODEL_LABEL);
    control(win, w!("EDIT"), "", WS_TABSTOP | st(ES_AUTOHSCROLL as u32), ID_MODEL);
    control(win, w!("STATIC"), "API key", WINDOW_STYLE(0), ID_KEY_LABEL);
    control(
        win,
        w!("EDIT"),
        "",
        WS_TABSTOP | st(ES_AUTOHSCROLL as u32) | st(ES_PASSWORD as u32),
        ID_KEY,
    );
    control(win, w!("STATIC"), "", WINDOW_STYLE(0), ID_NOTE);
    let talk_label = format!("Voice: hold {TALK_KEYS} in any app, speak, let go");
    control(win, w!("STATIC"), &talk_label, WINDOW_STYLE(0), ID_VOICE_LABEL);
    control(
        win,
        w!("COMBOBOX"),
        "",
        WS_TABSTOP | WS_VSCROLL | st(CBS_DROPDOWNLIST as u32),
        ID_VOICE,
    );
    control(
        win,
        w!("STATIC"),
        "OpenAI key for speech",
        WINDOW_STYLE(0),
        ID_VOICE_KEY_LABEL,
    );
    control(
        win,
        w!("EDIT"),
        "",
        WS_TABSTOP | st(ES_AUTOHSCROLL as u32) | st(ES_PASSWORD as u32),
        ID_VOICE_KEY,
    );
    control(win, w!("STATIC"), "", WINDOW_STYLE(0), ID_VOICE_NOTE);
    control(
        win,
        w!("BUTTON"),
        "Download speech model",
        WS_TABSTOP | st(BS_PUSHBUTTON as u32),
        ID_DOWNLOAD,
    );
    control(
        win,
        w!("BUTTON"),
        "Save",
        WS_TABSTOP | st(BS_DEFPUSHBUTTON as u32),
        ID_SAVE,
    );
    control(
        win,
        w!("BUTTON"),
        "Cancel",
        WS_TABSTOP | st(BS_PUSHBUTTON as u32),
        ID_CANCEL,
    );
    let labels: Vec<&str> = PROVIDERS.iter().map(|p| p.label).collect();
    combo_fill(win, ID_PROVIDER, &labels, 0);
    let voices: Vec<&str> = VOICES.iter().map(|v| v.label).collect();
    combo_fill(win, ID_VOICE, &voices, 0);
}

fn layout_settings(win: isize) {
    let (w, h) = client_size(win);
    let m = 16;
    let full = w - 2 * m;
    place(win, ID_INTRO, m, 14, full, 54);
    place(win, ID_PROVIDER_LABEL, m, 76, full, 20);
    place(win, ID_PROVIDER, m, 98, full, 260);
    place(win, ID_MODEL_LABEL, m, 136, full, 20);
    place(win, ID_MODEL, m, 158, full, 26);
    place(win, ID_KEY_LABEL, m, 196, full, 20);
    place(win, ID_KEY, m, 218, full, 26);
    place(win, ID_NOTE, m, 252, full, 60);
    place(win, ID_VOICE_LABEL, m, 322, full, 20);
    place(win, ID_VOICE, m, 344, full, 200);
    place(win, ID_VOICE_KEY_LABEL, m, 382, full, 20);
    place(win, ID_VOICE_KEY, m, 404, full, 26);
    place(win, ID_VOICE_NOTE, m, 440, full, (h - 440 - m - 40).max(40));
    place(win, ID_DOWNLOAD, m, h - m - 28, 190, 28);
    place(win, ID_SAVE, w - m - 2 * 96 - 8, h - m - 28, 96, 28);
    place(win, ID_CANCEL, w - m - 96, h - m - 28, 96, 28);
}

/// Fill the settings window from the saved settings.
fn open_settings(first_run: bool) {
    let win = handles().settings;
    let settings = with_state(|s| s.settings.clone());
    let at = PROVIDERS.iter().position(|p| p.vendor == settings.vendor).unwrap_or(0);
    combo_fill(
        win,
        ID_PROVIDER,
        &PROVIDERS.iter().map(|p| p.label).collect::<Vec<_>>(),
        at,
    );
    let p = settings.provider();
    let model = if settings.model.trim().is_empty() {
        p.default_model
    } else {
        settings.model.trim()
    };
    set_text(win, ID_MODEL, model);
    set_text(win, ID_KEY, "");
    let intro = if first_run {
        "Welcome to WinDive. Pick the model that plans what you ask. Start with Demo if you like: \
         it needs no key, sends nothing anywhere, and only shows what it would do."
    } else {
        "Pick the model that plans what you ask. Saving restarts WinDive's brain with it."
    };
    set_text(win, ID_INTRO, intro);
    let at = VOICES.iter().position(|v| v.stt == settings.voice().stt).unwrap_or(0);
    combo_fill(win, ID_VOICE, &VOICES.iter().map(|v| v.label).collect::<Vec<_>>(), at);
    set_text(win, ID_VOICE_KEY, "");
    provider_changed(win, false);
    voice_changed(win);
    show(win);
}

fn picked_voice(win: isize) -> &'static app::Voice {
    &VOICES[combo_selected(win, ID_VOICE).min(VOICES.len() - 1)]
}

/// The voice's own key field applies when its key is not the planner's.
fn voice_key_separate(win: isize) -> Option<&'static str> {
    let planner = PROVIDERS[combo_selected(win, ID_PROVIDER).min(PROVIDERS.len() - 1)].key_env;
    picked_voice(win).key_env.filter(|k| Some(*k) != planner)
}

/// Update the voice's key field, note and Download button for the picked voice.
fn voice_changed(win: isize) {
    let v = picked_voice(win);
    let separate = voice_key_separate(win);
    enable(win, ID_VOICE_KEY, separate.is_some());
    enable(win, ID_VOICE_KEY_LABEL, separate.is_some());
    enable(win, ID_DOWNLOAD, false);
    let note = match v.stt {
        "off" => format!("Push to talk is off: {TALK_KEYS} stays the app's own, and no audio is recorded."),
        stt if v.key_env.is_none() => {
            check_speech_model(win, stt);
            format!("{}. Checking whether it is downloaded…", v.runs)
        }
        _ => {
            let var = v.key_env.unwrap_or_default();
            let saved = if credentials::load(var).is_some() {
                " An OpenAI key is already saved."
            } else {
                ""
            };
            format!(
                "What you say goes to {}. The microphone is open only while you hold {TALK_KEYS}.{saved}",
                v.runs
            )
        }
    };
    set_text(win, ID_VOICE_NOTE, &note);
}

fn python() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().unwrap_or_default();
    brain::app_python(&exe).ok_or_else(|| brain::NO_PYTHON.to_string())
}

/// Ask the brain whether `stt` is downloaded, on a worker thread; the answer
/// comes back to the Settings note as WM_SPEECH.
fn check_speech_model(win: isize, stt: &'static str) {
    std::thread::spawn(move || {
        let (text, download) = match python().and_then(|py| {
            brain::speech_model(&py, "status", stt)
                .output()
                .map_err(|e| format!("cannot ask the brain about speech models: {e}"))
        }) {
            Err(e) => (e, false),
            Ok(out) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                match app::speech_model_status(&stdout, &stderr, stt) {
                    app::SpeechModel::Ready => (
                        format!(
                            "{} is downloaded. Nothing you say leaves this PC.",
                            app::voice(stt).runs
                        ),
                        false,
                    ),
                    app::SpeechModel::Missing => (
                        format!(
                            "{}. It is not downloaded yet: Download speech model fetches it once, \
                             checked against its published hashes.",
                            app::voice(stt).runs
                        ),
                        true,
                    ),
                    app::SpeechModel::CannotRun(why) => (why, false),
                }
            }
        };
        post_with(win, WM_SPEECH, download as usize, text);
    });
}

/// Download the picked on-device model through the brain, with progress in
/// the Settings note.
fn download_speech_model(win: isize) {
    let v = picked_voice(win);
    if v.key_env.is_some() || v.stt == "off" || with_state(|s| s.downloading) {
        return;
    }
    with_state(|s| s.downloading = true);
    enable(win, ID_DOWNLOAD, false);
    set_text(win, ID_VOICE_NOTE, "Starting the download…");
    let stt = v.stt;
    std::thread::spawn(move || {
        use std::io::BufRead;
        let result = python().and_then(|py| {
            let mut child = brain::speech_model(&py, "install", stt)
                .spawn()
                .map_err(|e| format!("cannot start the download: {e}"))?;
            let stdout = child.stdout.take().ok_or("no output from the download")?;
            let mut outcome = Err("the download stopped without saying why".to_string());
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                match app::install_line(&line) {
                    Some(app::Install::Progress(p)) => post_with(
                        win,
                        WM_SPEECH,
                        0,
                        format!("Downloading the speech model… {:.0}%", p * 100.0),
                    ),
                    Some(app::Install::Ready) => outcome = Ok(()),
                    Some(app::Install::Failed(why)) => outcome = Err(why),
                    None => {}
                }
            }
            let _ = child.wait();
            outcome
        });
        let text = match result {
            Ok(()) => format!(
                "{} is ready. Save, then hold {TALK_KEYS} in any app and speak.",
                app::voice(stt).runs
            ),
            Err(why) => format!("The download did not finish: {why}"),
        };
        post_with(win, WM_SPEECH, 2, text);
    });
}

/// Update the model name, the key field and the note for the picked provider.
/// `reset_model`: put the provider's default model in the name field.
fn provider_changed(win: isize, reset_model: bool) {
    let p = &PROVIDERS[combo_selected(win, ID_PROVIDER).min(PROVIDERS.len() - 1)];
    if reset_model {
        set_text(win, ID_MODEL, p.default_model);
    }
    enable(win, ID_MODEL, p.vendor != "fake");
    enable(win, ID_KEY, p.key_env.is_some());
    enable(win, ID_KEY_LABEL, p.key_env.is_some());
    let note = match p.key_env {
        Some(var) => {
            let saved = if credentials::load(var).is_some() {
                " A key is already saved: leave the field empty to keep it."
            } else {
                ""
            };
            format!(
                "Your screen and requests go to {} while a request runs. The key is kept in Windows \
                 Credential Manager as {} and given only to WinDive's brain on this PC.{saved}",
                p.runs,
                credentials::target(var)
            )
        }
        None => format!("No key needed. The planner is {}.", p.runs),
    };
    set_text(win, ID_NOTE, &note);
    // OpenAI speech shares the planner's key when the planner is OpenAI.
    let separate = voice_key_separate(win);
    enable(win, ID_VOICE_KEY, separate.is_some());
    enable(win, ID_VOICE_KEY_LABEL, separate.is_some());
}

fn save_settings(win: isize) {
    let p = &PROVIDERS[combo_selected(win, ID_PROVIDER).min(PROVIDERS.len() - 1)];
    let model = get_text(win, ID_MODEL).trim().to_string();
    let key = get_text(win, ID_KEY);
    let main = handles().main;
    if let Some(var) = p.key_env {
        if !key.trim().is_empty() {
            if let Err(e) = credentials::save(var, key.trim()) {
                set_text(win, ID_NOTE, &e);
                return;
            }
        } else if credentials::load(var).is_none() {
            set_text(
                win,
                ID_NOTE,
                &format!("{} needs an API key: paste it above, or pick Demo for now.", p.label),
            );
            return;
        }
    }
    let v = picked_voice(win);
    if let Some(var) = voice_key_separate(win) {
        let voice_key = get_text(win, ID_VOICE_KEY);
        if !voice_key.trim().is_empty() {
            if let Err(e) = credentials::save(var, voice_key.trim()) {
                set_text(win, ID_VOICE_NOTE, &e);
                return;
            }
        } else if credentials::load(var).is_none() {
            set_text(
                win,
                ID_VOICE_NOTE,
                "OpenAI speech needs an OpenAI key: paste it above, or pick another voice.",
            );
            return;
        }
    }
    set_text(win, ID_KEY, "");
    set_text(win, ID_VOICE_KEY, "");
    let settings = with_state(|s| {
        s.settings.voice = v.stt.into();
        s.settings.vendor = p.vendor.into();
        s.settings.model = if model == p.default_model { String::new() } else { model };
        s.settings.set_up = true;
        s.settings.clone()
    });
    if let Err(e) = settings.save() {
        append_log(main, &format!("⚠ {e}"));
    }
    hide(win);
    set_talk_hook(main, voice_on(&settings));
    restart_brain(main);
    open_ask(main);
}

// ------------------------------------------------------------------ procedures

fn command_parts(wparam: WPARAM) -> (i32, u32) {
    ((wparam.0 & 0xFFFF) as i32, ((wparam.0 >> 16) & 0xFFFF) as u32)
}

extern "system" fn main_proc(win: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let raw = win.0 as isize;
    match msg {
        WM_SIZE => {
            layout_main(raw);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            // SAFETY: lparam points to the MINMAXINFO Windows passes.
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize = POINT {
                x: scale(raw, 480),
                y: scale(raw, 360),
            };
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // SAFETY: lparam is the suggested RECT; the old font is ours.
            unsafe {
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    win,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let old = handles().font;
            let font = make_font(raw);
            set_handles(|h| h.font = font);
            apply_font(raw, font);
            apply_font(handles().settings, font);
            if old != 0 {
                // SAFETY: the font we made before; no control uses it any more.
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(old as *mut _));
                }
            }
            layout_main(raw);
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            // SAFETY: the HDC Windows passes for one of our static controls.
            unsafe {
                SetBkMode(HDC(wparam.0 as *mut _), TRANSPARENT);
                LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
            }
        }
        WM_COMMAND => {
            let (id, code) = command_parts(wparam);
            match id {
                ID_GO | IDOK_CMD => {
                    start_request(raw, None, false, false);
                }
                ID_STOP => {
                    with_state(|s| s.stop.store(true, Ordering::SeqCst));
                    append_log(raw, "Stopping…");
                }
                ID_AGENT => {
                    start_request(raw, None, true, false);
                }
                ID_HANDS => {
                    start_request(raw, None, false, true);
                }
                ID_REFRESH => refresh_apps(raw),
                ID_SETTINGS => open_settings(false),
                IDCANCEL_CMD => hide(raw),
                ID_APP if code == CBN_DROPDOWN => refresh_apps(raw),
                // Drive consent names the mode and app: a new pick asks again.
                ID_MODE | ID_APP if code == CBN_SELCHANGE => with_state(|s| s.drive_ok = false),
                ID_REPLIES if code == CBN_SELCHANGE => {
                    let at = combo_selected(raw, ID_REPLIES).min(REPLIES.len() - 1);
                    let settings = with_state(|s| {
                        s.settings.replies = REPLIES[at].0.into();
                        s.settings.clone()
                    });
                    let _ = settings.save();
                }
                ID_CLEAR => {
                    // The brain hears of it, so the planner knows they are gone.
                    if ink::clear() && with_state(|s| s.running) {
                        ink_cleared().store(true, Ordering::SeqCst);
                    }
                }
                ID_CURSOR => {
                    // SAFETY: a checkbox of our own window.
                    let on = unsafe {
                        SendMessageW(
                            GetDlgItem(Some(hwnd(raw)), ID_CURSOR).unwrap_or_default(),
                            BM_GETCHECK,
                            None,
                            None,
                        )
                        .0 == BST_CHECKED as isize
                    };
                    let settings = with_state(|s| {
                        s.settings.cursor = on;
                        s.settings.clone()
                    });
                    let _ = settings.save();
                    if !on {
                        cursor::close();
                    }
                }
                ID_CLAUDE_MODEL if code == CBN_SELCHANGE => {
                    // Used from the next hands-free start.
                    let at = combo_selected(raw, ID_CLAUDE_MODEL).min(CLAUDE_MODELS.len() - 1);
                    let settings = with_state(|s| {
                        s.settings.claude_model = CLAUDE_MODELS[at].0.into();
                        s.settings.clone()
                    });
                    let _ = settings.save();
                }
                ID_BRAIN if code == CBN_SELCHANGE => {
                    let at = combo_selected(raw, ID_BRAIN).min(BRAINS.len() - 1);
                    let (settings, was_live) = with_state(|s| {
                        let was = s.settings.live();
                        s.settings.brain = BRAINS[at].0.into();
                        (s.settings.clone(), was)
                    });
                    let _ = settings.save();
                    enable(raw, ID_CLAUDE_MODEL, settings.brain == app::CLAUDE_CODE);
                    // Live runs on its own checker and key: the brain restarts.
                    if settings.live() != was_live {
                        if settings.live() && credentials::load("GEMINI_API_KEY").is_none_or(|k| k.trim().is_empty()) {
                            append_log(raw, app::NO_GEMINI_KEY);
                        }
                        restart_brain(raw);
                    }
                }
                _ => match id as usize {
                    MENU_OPEN => open_ask(raw),
                    MENU_SETTINGS => open_settings(false),
                    MENU_RESTART => restart_brain(raw),
                    MENU_QUIT => quit(raw),
                    _ => {}
                },
            }
            LRESULT(0)
        }
        WM_TRAY => {
            match (lparam.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => {
                    if visible(raw) {
                        hide(raw);
                    } else {
                        open_ask(raw);
                    }
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => tray_menu(raw),
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            open_ask(raw);
            LRESULT(0)
        }
        WM_SHOW_ASK => {
            open_ask(raw);
            LRESULT(0)
        }
        WM_TALK => {
            if wparam.0 == 1 {
                talk_down(raw);
            } else if let Some(released) = with_state(|s| s.talk.take()) {
                released.store(true, Ordering::SeqCst);
                set_status(raw, "Sending what you said… Esc twice stops");
            }
            LRESULT(0)
        }
        WM_LINE => {
            let line = take(lparam);
            append_log(raw, &line);
            LRESULT(0)
        }
        WM_CONFIRM => {
            if lparam.0 != 0 {
                // SAFETY: boxed by ask_person, owned from here.
                let q = unsafe { Box::from_raw(lparam.0 as *mut pill::Question) };
                pill::show(*q, handles().font, exclude_from_capture());
            }
            LRESULT(0)
        }
        WM_PILL_CLOSE => {
            pill::close();
            LRESULT(0)
        }
        WM_ACT => {
            if lparam.0 != 0 {
                // SAFETY: boxed by show_act, owned from here.
                let h = unsafe { Box::from_raw(lparam.0 as *mut windive_client_core::session::ActHint) };
                overlay::show(&h, handles().font, exclude_from_capture());
                if let Some(at) = h.at
                    && with_state(|s| s.settings.cursor)
                {
                    cursor::go(at, h.dry_run, handles().font, exclude_from_capture());
                }
            }
            LRESULT(0)
        }
        WM_INK => {
            if lparam.0 != 0 {
                // SAFETY: boxed by show_ink, owned from here.
                let d = unsafe { Box::from_raw(lparam.0 as *mut windive_client_core::draw::Ink) };
                ink::show(*d, exclude_from_capture());
            }
            LRESULT(0)
        }
        WM_CAPTION => {
            let text = take(lparam);
            caption::show(&text, exclude_from_capture());
            LRESULT(0)
        }
        WM_DONE => {
            overlay::close();
            cursor::close();
            pill::close(); // the request ended: an open question is a "no"
            let error = take(lparam);
            if error.is_empty() {
                append_log(raw, "Done.");
            } else {
                append_log(raw, &format!("✗ {}", error.replace('\n', "\r\n")));
            }
            if let Some(released) = with_state(|s| s.talk.take()) {
                released.store(true, Ordering::SeqCst); // the run ended first: close the mic
            }
            set_running(raw, false);
            set_status(raw, &status_ready());
            LRESULT(0)
        }
        WM_BRAIN => {
            let error = take(lparam);
            with_state(|s| s.starting = false);
            if error.is_empty() {
                set_status(raw, &status_ready());
            } else {
                set_status(raw, "The brain did not start: see below.");
                append_log(raw, &format!("⚠ {}", error.replace('\n', "\r\n")));
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // Closing hides; Quit is in the tray menu.
            hide(raw);
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends the UI thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: default handling for everything else.
        _ => unsafe { DefWindowProcW(win, msg, wparam, lparam) },
    }
}

extern "system" fn settings_proc(win: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let raw = win.0 as isize;
    match msg {
        WM_SIZE => {
            layout_settings(raw);
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            // SAFETY: as in the main window.
            unsafe {
                SetBkMode(HDC(wparam.0 as *mut _), TRANSPARENT);
                LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
            }
        }
        WM_COMMAND => {
            let (id, code) = command_parts(wparam);
            match id {
                ID_SAVE | IDOK_CMD => save_settings(raw),
                ID_CANCEL | IDCANCEL_CMD => hide(raw),
                ID_PROVIDER if code == CBN_SELCHANGE => provider_changed(raw, true),
                ID_VOICE if code == CBN_SELCHANGE => voice_changed(raw),
                ID_DOWNLOAD => download_speech_model(raw),
                _ => {}
            }
            LRESULT(0)
        }
        WM_SPEECH => {
            // wparam: 0 progress, 1 status (Download applies), 2 download over.
            let text = take(lparam);
            if wparam.0 == 2 {
                with_state(|s| s.downloading = false);
            }
            // A status for a voice no longer picked is dropped.
            let downloading = with_state(|s| s.downloading);
            if picked_voice(raw).key_env.is_none() && picked_voice(raw).stt != "off" {
                set_text(raw, ID_VOICE_NOTE, &text);
                enable(raw, ID_DOWNLOAD, wparam.0 == 1 && !downloading);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            hide(raw);
            LRESULT(0)
        }
        // SAFETY: default handling for everything else.
        _ => unsafe { DefWindowProcW(win, msg, wparam, lparam) },
    }
}

fn quit(main: isize) {
    if with_state(|s| s.running) {
        with_state(|s| s.stop.store(true, Ordering::SeqCst));
    }
    tray_remove(main);
    set_talk_hook(main, false);
    // Stop the brain: dropping it ends the process.
    let slot = with_state(|s| s.brain.clone());
    slot.lock().unwrap_or_else(|e| e.into_inner()).brain = None;
    // SAFETY: our own windows.
    unsafe {
        let _ = DestroyWindow(hwnd(handles().settings));
        let _ = DestroyWindow(hwnd(main));
    }
}

// ------------------------------------------------------------------ main

/// The tray app. Returns the process exit code.
pub fn main() -> i32 {
    match run() {
        Ok(()) => 0,
        Err(e) => {
            let text = wide(&e);
            // SAFETY: a plain error box.
            unsafe {
                MessageBoxW(None, &text, w!("WinDive"), MB_OK | MB_ICONERROR);
            }
            1
        }
    }
}

fn run() -> Result<(), String> {
    // One tray per user session: a second launch shows the first one's window.
    // SAFETY: a named mutex held for the life of the process.
    let _instance = unsafe { CreateMutexW(None, true, INSTANCE_MUTEX) }.map_err(|e| e.to_string())?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: finding and messaging the first instance's window.
        unsafe {
            if let Ok(other) = FindWindowW(MAIN_CLASS, PCWSTR::null()) {
                let _ = PostMessageW(Some(other), WM_SHOW_ASK, WPARAM(0), LPARAM(0));
            }
        }
        return Ok(());
    }
    super::init()?;
    let settings = Settings::load();
    let first_run = !settings.set_up;
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            settings,
            running: false,
            stop: Arc::new(AtomicBool::new(false)),
            brain: Arc::new(Mutex::new(BrainSlot::default())),
            starting: false,
            talk: None,
            downloading: false,
            drive_ok: false,
        })
    });
    let icon = make_icon();
    set_handles(|h| h.icon = icon);
    register(MAIN_CLASS, Some(main_proc), icon)?;
    register(SETTINGS_CLASS, Some(settings_proc), icon)?;
    register(pill::CLASS, Some(pill::proc_), icon)?;
    register(overlay::CLASS, Some(overlay::proc_), icon)?;
    register(caption::CLASS, Some(caption::proc_), icon)?;
    register(cursor::CLASS, Some(cursor::proc_), icon)?;
    register(ink::CLASS, Some(ink::proc_), icon)?;
    let main = top_window(MAIN_CLASS, "WinDive", 620, 500)?;
    let settings_win = top_window(SETTINGS_CLASS, "WinDive Settings", 540, 600)?;
    set_handles(|h| {
        h.main = main;
        h.settings = settings_win;
    });
    build_main(main);
    build_settings(settings_win);
    let font = make_font(main);
    set_handles(|h| h.font = font);
    apply_font(main, font);
    apply_font(settings_win, font);
    layout_main(main);
    layout_settings(settings_win);
    tray_add(main);
    // SAFETY: a hotkey for our own window.
    let hotkey = unsafe {
        RegisterHotKey(
            Some(hwnd(main)),
            HOTKEY_ID,
            MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        )
    };
    if hotkey.is_err() {
        append_log(
            main,
            &format!("⚠ {HOTKEY_TEXT} is taken by another app; open WinDive from its tray icon instead."),
        );
    }
    let on = with_state(|s| voice_on(&s.settings));
    set_talk_hook(main, on);
    restart_brain(main);
    if first_run {
        open_settings(true);
    } else {
        open_ask(main);
    }
    message_loop();
    Ok(())
}

fn message_loop() {
    let mut msg = MSG::default();
    // SAFETY: the standard loop. IsDialogMessage gives both windows Tab
    // between controls, Enter for the default button and Esc to close.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let h = handles();
            let dialog = [h.main, h.settings]
                .into_iter()
                .find(|w| *w != 0 && IsChild(hwnd(*w), msg.hwnd).as_bool() || msg.hwnd.0 as isize == *w);
            if let Some(w) = dialog
                && IsDialogMessageW(hwnd(w), &msg).as_bool()
            {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
