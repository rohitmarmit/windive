//! Captions: what WinDive says, written on the screen instead of (or as
//! well as) spoken. A dark box at the bottom centre of the screen, above
//! everything; clicks pass through, it never takes focus, it is kept out of
//! every screenshot (the model never reads it), and it fades by itself after
//! long enough to read it. The next caption replaces it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

pub const CLASS: PCWSTR = w!("WinDiveTrayCaption");
const TICK: usize = 1;
const FADE: Duration = Duration::from_millis(500);
const OPAQUE: u8 = 230;

const KEY: COLORREF = COLORREF(0x00FF_00FF);
const BOX: COLORREF = COLORREF(0x0024_1E1C); // BGR of #1C1E24
const EDGE: COLORREF = COLORREF(0x0030_6AF5); // WinDive's orange
const WHITE: COLORREF = COLORREF(0x00FF_FFFF);

/// How long a caption stays fully shown: long enough to read it.
pub fn hold(text: &str) -> Duration {
    let chars = text.chars().count() as u64;
    Duration::from_millis((2500 + 60 * chars).min(12_000))
}

/// The caption's opacity `since` it appeared; None once it is gone.
pub fn alpha(since: Duration, hold: Duration) -> Option<u8> {
    if since < hold {
        return Some(OPAQUE);
    }
    let fading = since - hold;
    (fading < FADE).then(|| (OPAQUE as f64 * (1.0 - fading.as_secs_f64() / FADE.as_secs_f64())).round() as u8)
}

struct Shown {
    win: isize,
    text: Vec<u16>,
    font: isize,
    pad: i32,
    born: Instant,
    hold: Duration,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

/// Show `text` (on the UI thread), replacing any caption on screen.
pub fn show(text: &str, exclude_from_capture: bool) {
    close();
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: a top-level window of our own class, made and painted on the UI thread.
    unsafe {
        let Ok(win) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("WinDive caption"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        ) else {
            return;
        };
        if exclude_from_capture {
            let _ = SetWindowDisplayAffinity(win, WDA_EXCLUDEFROMCAPTURE);
        }
        let mut area = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut area as *mut RECT as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let scale = windows::Win32::UI::HiDpi::GetDpiForSystem().max(96) as i32;
        let s = |v: i32| v * scale / 96;
        let font = CreateFontW(
            -s(22),
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let pad = s(18);
        let width = (area.right - area.left) * 6 / 10;
        let max_w = width.min(s(900));
        let dc = GetDC(Some(win));
        let old = SelectObject(dc, font.into());
        let mut measure = RECT {
            left: 0,
            top: 0,
            right: max_w,
            bottom: 0,
        };
        let mut copy = wide.clone();
        DrawTextW(
            dc,
            &mut copy,
            &mut measure,
            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX | DT_CENTER,
        );
        SelectObject(dc, old);
        ReleaseDC(Some(win), dc);
        let w_ = measure.right.min(max_w) + 2 * pad;
        let h_ = measure.bottom.min(s(220)) + 2 * pad;
        let x = area.left + (area.right - area.left - w_) / 2;
        let y = area.bottom - h_ - s(36);
        let hold = hold(text);
        let _ = SetLayeredWindowAttributes(win, KEY, OPAQUE, LWA_COLORKEY | LWA_ALPHA);
        *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Shown {
            win: win.0 as isize,
            text: wide,
            font: font.0 as isize,
            pad,
            born: Instant::now(),
            hold,
        });
        let _ = SetWindowPos(win, Some(HWND_TOPMOST), x, y, w_, h_, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        SetTimer(Some(win), TICK, 50, None);
    }
}

/// Take the caption off the screen, if it is there.
pub fn close() {
    let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(s) = shown {
        // SAFETY: our own window and font, on the UI thread.
        unsafe {
            let _ = DestroyWindow(hwnd(s.win));
            let _ = DeleteObject(HGDIOBJ(s.font as *mut _));
        }
    }
}

/// SAFETY: `dc` is the paint DC of the caption window.
unsafe fn paint(dc: HDC, s: &Shown, client: RECT) {
    unsafe {
        let key = CreateSolidBrush(KEY);
        FillRect(dc, &client, key);
        let _ = DeleteObject(key.into());
        let fill = CreateSolidBrush(BOX);
        let pen = CreatePen(PS_SOLID, (s.pad / 8).max(2), EDGE);
        let old_brush = SelectObject(dc, fill.into());
        let old_pen = SelectObject(dc, pen.into());
        let corner = s.pad;
        let _ = RoundRect(dc, 1, 1, client.right - 1, client.bottom - 1, corner, corner);
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(fill.into());
        let _ = DeleteObject(pen.into());
        let old_font = SelectObject(dc, HGDIOBJ(s.font as *mut _));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, WHITE);
        let mut text = s.text.clone();
        let mut r = RECT {
            left: s.pad,
            top: s.pad,
            right: client.right - s.pad,
            bottom: client.bottom - s.pad,
        };
        DrawTextW(
            dc,
            &mut text,
            &mut r,
            DT_WORDBREAK | DT_NOPREFIX | DT_CENTER | DT_END_ELLIPSIS,
        );
        SelectObject(dc, old_font);
    }
}

pub extern "system" fn proc_(win: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            // SAFETY: the standard paint sequence on our own window.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(win, &mut ps);
                let mut client = RECT::default();
                let _ = GetClientRect(win, &mut client);
                if let Some(s) = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                    && s.win == win.0 as isize
                {
                    paint(dc, s, client);
                }
                let _ = EndPaint(win, &ps);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let state = SHOWN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .filter(|s| s.win == win.0 as isize)
                .map(|s| (s.born.elapsed(), s.hold));
            match state.and_then(|(since, hold)| alpha(since, hold)) {
                // SAFETY: our own layered window.
                Some(a) => unsafe {
                    let _ = SetLayeredWindowAttributes(win, KEY, a, LWA_COLORKEY | LWA_ALPHA);
                },
                None if state.is_some() => close(),
                // SAFETY: a stale caption window of our own.
                None => unsafe {
                    let _ = DestroyWindow(win);
                },
            }
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // SAFETY: default handling for our own window.
        _ => unsafe { DefWindowProcW(win, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caption_stays_long_enough_to_read_then_fades() {
        assert_eq!(hold("Okay."), Duration::from_millis(2800));
        assert_eq!(hold(&"x".repeat(1000)), Duration::from_secs(12));
        let h = hold("Okay.");
        assert_eq!(alpha(Duration::ZERO, h), Some(OPAQUE));
        let mid = alpha(h + FADE / 2, h).unwrap();
        assert!(mid > 0 && mid < OPAQUE);
        assert_eq!(alpha(h + FADE, h), None);
    }
}
