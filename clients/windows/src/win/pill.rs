//! The confirmation pill: WinDive's safety gate holds a step (Return in a
//! focused chat field, a risky click) and asks the person first.
//!
//! A small always-on-top box with the step, a countdown, Allow and Deny. It
//! never takes focus (typing elsewhere cannot press it), Deny is the default
//! button, Allow counts only after the pill has been on screen for a moment
//! (a click already on its way cannot approve it), and it is kept out of
//! every screenshot, so the model never sees it. Closing it, the countdown
//! running out, or the request ending answers "no".

use std::sync::Mutex;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, GetSysColorBrush, HDC, SetBkMode, TRANSPARENT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

pub const CLASS: PCWSTR = w!("WinDiveTrayConfirm");

const ID_TEXT: i32 = 301;
const ID_COUNT: i32 = 302;
const ID_ALLOW: i32 = 303;
const ID_DENY: i32 = 304;
const TICK: usize = 1;

/// Allow is ignored until the pill has been visible this long.
pub const ARM_AFTER: Duration = Duration::from_millis(700);

/// The one question on screen.
struct Open {
    win: isize,
    answer: Sender<bool>,
    shown: Instant,
    deadline: Instant,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);

/// A question for the pill, posted to the UI thread.
pub struct Question {
    pub summary: String,
    pub countdown: Duration,
    pub answer: Sender<bool>,
}

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

/// What the pill says about a held step.
pub fn wording(summary: &str) -> String {
    format!("WinDive wants to: {summary}\r\n\r\nAllow this step?")
}

/// The countdown line.
pub fn countdown_text(left: Duration) -> String {
    format!("Deny in {} s unless you allow it", left.as_secs_f64().ceil() as u64)
}

/// Whether a click on Allow counts, `since` the pill appeared.
pub fn armed(since: Duration) -> bool {
    since >= ARM_AFTER
}

/// Show `q` (on the UI thread). An older question still open is closed
/// first, which answers it "no".
pub fn show(q: Question, font: isize, exclude_from_capture: bool) {
    close();
    // SAFETY: a top-level window of our own class on the UI thread.
    unsafe {
        let Ok(win) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            &HSTRING::from("WinDive asks first"),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_BORDER,
            0,
            0,
            10,
            10,
            None,
            None,
            None,
            None,
        ) else {
            return; // q.answer drops: "no"
        };
        if exclude_from_capture {
            let _ = SetWindowDisplayAffinity(win, WDA_EXCLUDEFROMCAPTURE);
        }
        let dpi = GetDpiForWindow(win).max(96) as i32;
        let s = |v: i32| v * dpi / 96;
        let child = |class: PCWSTR, text: &str, style: WINDOW_STYLE, id: i32, x, y, w, h| {
            let c = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | style,
                s(x),
                s(y),
                s(w),
                s(h),
                Some(win),
                Some(HMENU(id as isize as *mut _)),
                None,
                None,
            );
            if let Ok(c) = c
                && font != 0
            {
                SendMessageW(c, WM_SETFONT, Some(WPARAM(font as usize)), Some(LPARAM(1)));
            }
        };
        let (w, h) = (460, 168);
        child(
            w!("STATIC"),
            &wording(&q.summary),
            WINDOW_STYLE(0),
            ID_TEXT,
            16,
            12,
            w - 32,
            72,
        );
        child(
            w!("STATIC"),
            &countdown_text(q.countdown),
            WINDOW_STYLE(0),
            ID_COUNT,
            16,
            88,
            w - 32,
            20,
        );
        child(
            w!("BUTTON"),
            "Allow",
            WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
            ID_ALLOW,
            w - 16 - 2 * 96 - 8,
            116,
            96,
            30,
        );
        child(
            w!("BUTTON"),
            "Deny",
            WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            ID_DENY,
            w - 16 - 96,
            116,
            96,
            30,
        );
        // Top centre of the primary screen, above everything, without focus.
        let (sw, frame_w, frame_h) = (
            GetSystemMetrics(SM_CXSCREEN),
            s(w) + 2 * GetSystemMetrics(SM_CXFIXEDFRAME),
            s(h) + GetSystemMetrics(SM_CYCAPTION) + 2 * GetSystemMetrics(SM_CYFIXEDFRAME),
        );
        let _ = SetWindowPos(
            win,
            Some(HWND_TOPMOST),
            (sw - frame_w) / 2,
            s(40),
            frame_w,
            frame_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let now = Instant::now();
        *OPEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Open {
            win: win.0 as isize,
            answer: q.answer,
            shown: now,
            deadline: now + q.countdown,
        });
        SetTimer(Some(win), TICK, 250, None);
    }
}

/// Close the pill, if any; an unanswered question is a "no".
pub fn close() {
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(o) = open {
        // SAFETY: our own window, on the UI thread.
        unsafe {
            let _ = DestroyWindow(hwnd(o.win));
        }
    } // o.answer drops here: "no", unless answered
}

/// Answer and close.
fn answer(yes: bool) {
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(o) = open {
        let _ = o.answer.send(yes);
        // SAFETY: our own window, on the UI thread.
        unsafe {
            let _ = DestroyWindow(hwnd(o.win));
        }
    }
}

pub extern "system" fn proc_(win: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as i32;
            match id {
                ID_ALLOW => {
                    let since = OPEN
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .map(|o| o.shown.elapsed());
                    if since.is_some_and(armed) {
                        answer(true);
                    }
                }
                ID_DENY | 2 /* IDCANCEL: Esc */ => answer(false),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let left = OPEN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map(|o| o.deadline.saturating_duration_since(Instant::now()));
            match left {
                Some(left) if left.is_zero() => answer(false),
                Some(left) => {
                    // SAFETY: our own child control.
                    unsafe {
                        if let Ok(count) = GetDlgItem(Some(win), ID_COUNT) {
                            let _ = SetWindowTextW(count, &HSTRING::from(countdown_text(left)));
                        }
                    }
                }
                None => {}
            }
            LRESULT(0)
        }
        // Never activated by a click either: the app the user works in keeps focus.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => {
            answer(false);
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            // SAFETY: the DC Windows handed us for this paint.
            unsafe {
                SetBkMode(HDC(wparam.0 as *mut _), TRANSPARENT);
                LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
            }
        }
        // SAFETY: default handling for our own window.
        _ => unsafe { DefWindowProcW(win, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_names_the_step_and_counts_down_to_no() {
        assert!(wording("press return (text field \"Message\")").contains("press return (text field \"Message\")"));
        assert_eq!(
            countdown_text(Duration::from_millis(59_100)),
            "Deny in 60 s unless you allow it"
        );
        assert_eq!(
            countdown_text(Duration::from_secs(1)),
            "Deny in 1 s unless you allow it"
        );
    }

    #[test]
    fn allow_counts_only_once_the_pill_has_been_seen() {
        assert!(!armed(Duration::ZERO));
        assert!(!armed(Duration::from_millis(200)));
        assert!(armed(ARM_AFTER));
    }
}
