//! WinDive's own cursor: an orange arrow with a "WinDive" tag (blue in a
//! dry run) that glides to each spot WinDive is about to act on, like a
//! second person's pointer. In Background mode the real cursor does not move,
//! so this is the only way to see where it works. Clicks pass through it, it
//! never takes focus, it is kept out of every screenshot, and it fades after
//! a while with nothing to do. The request's end takes it away.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

pub const CLASS: PCWSTR = w!("WinDiveTrayCursor");
const TICK: usize = 1;
/// The glide from the last spot to the next.
pub const GLIDE: Duration = Duration::from_millis(280);
/// Shown this long after the last step, then fading for FADE.
pub const IDLE: Duration = Duration::from_secs(6);
const FADE: Duration = Duration::from_millis(600);

const KEY: COLORREF = COLORREF(0x00FF_00FF);
const ACT: COLORREF = COLORREF(0x0030_6AF5); // BGR of #F56A30
const DRY: COLORREF = COLORREF(0x00E0_8A2E); // BGR of #2E8AE0
const WHITE: COLORREF = COLORREF(0x00FF_FFFF);
/// The arrow, tip at (0, 0), in 96-DPI pixels.
const ARROW: [(i32, i32); 7] = [(0, 0), (0, 22), (6, 17), (10, 26), (14, 24), (10, 16), (17, 16)];
const LABEL: &str = "WinDive";

/// Where the tip is `since` a glide from `from` to `to` began (ease-out).
pub fn glide(from: (f64, f64), to: (f64, f64), since: Duration) -> (f64, f64) {
    let t = (since.as_secs_f64() / GLIDE.as_secs_f64()).clamp(0.0, 1.0);
    let e = 1.0 - (1.0 - t).powi(3);
    (from.0 + (to.0 - from.0) * e, from.1 + (to.1 - from.1) * e)
}

/// The cursor's opacity `idle` after its last move; None once gone.
pub fn alpha(idle: Duration) -> Option<u8> {
    if idle < IDLE {
        return Some(255);
    }
    let fading = idle - IDLE;
    (fading < FADE).then(|| (255.0 * (1.0 - fading.as_secs_f64() / FADE.as_secs_f64())).round() as u8)
}

struct Shown {
    win: isize,
    font: isize,
    from: (f64, f64),
    to: (f64, f64),
    moved: Instant,
    dry_run: bool,
    scale: f64,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

/// Glide to `to` (global pixels), showing the cursor first if needed.
pub fn go(to: (f64, f64), dry_run: bool, font: isize, exclude_from_capture: bool) {
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = shown.as_mut() {
        s.from = glide(s.from, s.to, s.moved.elapsed());
        s.to = to;
        s.moved = Instant::now();
        s.dry_run = dry_run;
        // SAFETY: our own window, on the UI thread.
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd(s.win), KEY, 255, LWA_COLORKEY | LWA_ALPHA);
            let _ = InvalidateRect(Some(hwnd(s.win)), None, true);
        }
        return;
    }
    // SAFETY: a top-level window of our own class, made on the UI thread.
    unsafe {
        let Ok(win) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("WinDive cursor"),
            WS_POPUP,
            to.0 as i32,
            to.1 as i32,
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
        let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(win).max(96) as f64 / 96.0;
        let dc = GetDC(Some(win));
        let old = (font != 0).then(|| SelectObject(dc, HGDIOBJ(font as *mut _)));
        let label: Vec<u16> = LABEL.encode_utf16().collect();
        let mut text = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &label, &mut text);
        if let Some(old) = old {
            SelectObject(dc, old);
        }
        ReleaseDC(Some(win), dc);
        let s = |v: f64| (v * scale).round() as i32;
        let size = (s(16.0) + text.cx + s(16.0), s(26.0) + text.cy + s(6.0));
        let _ = SetLayeredWindowAttributes(win, KEY, 255, LWA_COLORKEY | LWA_ALPHA);
        *shown = Some(Shown {
            win: win.0 as isize,
            font,
            from: to,
            to,
            moved: Instant::now(),
            dry_run,
            scale,
        });
        let _ = SetWindowPos(
            win,
            Some(HWND_TOPMOST),
            to.0 as i32,
            to.1 as i32,
            size.0,
            size.1,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        SetTimer(Some(win), TICK, 15, None);
    }
}

/// Take the cursor away, if it is there.
pub fn close() {
    let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(s) = shown {
        // SAFETY: our own window, on the UI thread.
        unsafe {
            let _ = DestroyWindow(hwnd(s.win));
        }
    }
}

/// SAFETY: `dc` is the paint DC of the cursor window.
unsafe fn paint(dc: HDC, s: &Shown, client: RECT) {
    unsafe {
        let key = CreateSolidBrush(KEY);
        FillRect(dc, &client, key);
        let _ = DeleteObject(key.into());
        let colour = if s.dry_run { DRY } else { ACT };
        let at = |v: f64| (v * s.scale).round() as i32;
        let pad = at(2.0);
        let points: Vec<POINT> = ARROW
            .iter()
            .map(|&(x, y)| POINT {
                x: pad + at(x as f64),
                y: pad + at(y as f64),
            })
            .collect();
        let fill = CreateSolidBrush(colour);
        let pen = CreatePen(PS_SOLID, at(1.5).max(1), WHITE);
        let old_brush = SelectObject(dc, fill.into());
        let old_pen = SelectObject(dc, pen.into());
        let _ = Polygon(dc, &points);
        // The name tag, below and right of the arrow.
        let label: Vec<u16> = LABEL.encode_utf16().collect();
        let old_font = (s.font != 0).then(|| SelectObject(dc, HGDIOBJ(s.font as *mut _)));
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &label, &mut size);
        let (tx, ty) = (at(14.0), at(22.0));
        let (tw, th) = (size.cx + at(12.0), size.cy + at(4.0));
        let _ = RoundRect(dc, tx, ty, tx + tw, ty + th, th / 2, th / 2);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, WHITE);
        let mut text = label.clone();
        let mut r = RECT {
            left: tx,
            top: ty,
            right: tx + tw,
            bottom: ty + th,
        };
        DrawTextW(
            dc,
            &mut text,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        if let Some(old) = old_font {
            SelectObject(dc, old);
        }
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(fill.into());
        let _ = DeleteObject(pen.into());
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
                .map(|s| (glide(s.from, s.to, s.moved.elapsed()), s.moved.elapsed(), s.scale));
            match state {
                Some((at, idle, scale)) => match alpha(idle) {
                    // SAFETY: our own layered window; the tip sits on `at`.
                    Some(a) => unsafe {
                        let pad = (2.0 * scale).round() as i32;
                        let _ = SetWindowPos(
                            win,
                            Some(HWND_TOPMOST),
                            at.0.round() as i32 - pad,
                            at.1.round() as i32 - pad,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOSIZE,
                        );
                        if idle >= IDLE {
                            let _ = SetLayeredWindowAttributes(win, KEY, a, LWA_COLORKEY | LWA_ALPHA);
                        }
                    },
                    None => close(),
                },
                // SAFETY: a stale cursor window of our own.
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
    fn the_cursor_glides_to_the_spot_and_fades_when_idle() {
        let (a, b) = ((0.0, 0.0), (100.0, 200.0));
        assert_eq!(glide(a, b, Duration::ZERO), a);
        let mid = glide(a, b, GLIDE / 2);
        assert!(mid.0 > 50.0 && mid.0 < 100.0, "eases out: {mid:?}");
        assert_eq!(glide(a, b, GLIDE), b);
        assert_eq!(glide(a, b, GLIDE * 3), b);
        assert_eq!(alpha(Duration::ZERO), Some(255));
        assert!(alpha(IDLE + FADE / 2).is_some_and(|x| x < 255));
        assert_eq!(alpha(IDLE + FADE), None);
    }
}
