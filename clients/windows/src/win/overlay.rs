//! The companion overlay: where WinDive is about to act.
//!
//! A ring on the spot it clicks or scrolls (with a line to a drag's end) and
//! a short tag ("click", "typing…", "would click" in a dry run). Keys alone
//! show only the tag, at the bottom of the area WinDive sees. It is a small
//! transparent window above everything that clicks pass through, never takes
//! focus, and is kept out of every screenshot, so the model never sees it.
//! It fades out by itself; the next step replaces it. Typed text is never
//! shown (core::session::ActHint does not carry it).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windive_client_core::session::ActHint;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

pub const CLASS: PCWSTR = w!("WinDiveTrayOverlay");
const TICK: usize = 1;

/// Fully shown this long, then fading for FADE.
pub const HOLD: Duration = Duration::from_millis(1000);
pub const FADE: Duration = Duration::from_millis(500);

/// Painted as transparent (the layered window's colour key).
const KEY: COLORREF = COLORREF(0x00FF_00FF);
/// Acting: WinDive's orange. Dry run: blue, "would".
const ACT: COLORREF = COLORREF(0x0030_6AF5); // BGR of #F56A30
const DRY: COLORREF = COLORREF(0x00E0_8A2E); // BGR of #2E8AE0
const WHITE: COLORREF = COLORREF(0x00FF_FFFF);

/// Where things go inside the window, in window pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The window, `[x, y, w, h]` in global pixels.
    pub window: [i32; 4],
    pub ring: Option<(i32, i32)>,
    pub to: Option<(i32, i32)>,
    pub radius: i32,
    /// The tag's box `[x, y, w, h]`.
    pub tag: [i32; 4],
}

/// The tag's words.
pub fn tag_text(h: &ActHint) -> String {
    match (h.dry_run, h.label.as_str()) {
        (true, "typing…") => "would type".into(),
        (true, label) => format!("would {label}"),
        (false, label) => label.into(),
    }
}

/// Lay out a hint whose tag measures `tag` (w, h) pixels; `scale` is the
/// screen's DPI over 96.
pub fn layout(h: &ActHint, tag: (i32, i32), scale: f64) -> Layout {
    let s = |v: f64| (v * scale).round() as i32;
    let (pad, radius, gap) = (s(12.0), s(18.0), s(8.0));
    let (tw, th) = (tag.0 + 2 * s(8.0), tag.1 + 2 * s(4.0));
    let round = |(x, y): (f64, f64)| (x.round() as i32, y.round() as i32);
    // Global positions first.
    let (ring, to, tag_at) = match h.at.map(round) {
        Some((x, y)) => {
            let to = h.to.map(round);
            // The tag sits to the right of the ring, centred on it.
            (Some((x, y)), to, (x + radius + gap, y - th / 2))
        }
        None => {
            let [rx, ry, rw, rh] = h.region;
            let cx = (rx + rw / 2.0).round() as i32;
            let bottom = (ry + rh).round() as i32;
            (None, None, (cx - tw / 2, bottom - th - s(48.0)))
        }
    };
    let mut left = tag_at.0;
    let mut top = tag_at.1;
    let mut right = tag_at.0 + tw;
    let mut bottom = tag_at.1 + th;
    for (x, y) in ring.into_iter().chain(to) {
        left = left.min(x - radius);
        top = top.min(y - radius);
        right = right.max(x + radius);
        bottom = bottom.max(y + radius);
    }
    let (ox, oy) = (left - pad, top - pad);
    let local = |(x, y): (i32, i32)| (x - ox, y - oy);
    Layout {
        window: [ox, oy, right - left + 2 * pad, bottom - top + 2 * pad],
        ring: ring.map(local),
        to: to.map(local),
        radius,
        tag: [tag_at.0 - ox, tag_at.1 - oy, tw, th],
    }
}

/// The overlay's opacity `since` it appeared; None once it is gone.
pub fn alpha(since: Duration) -> Option<u8> {
    if since < HOLD {
        return Some(235);
    }
    let fading = since - HOLD;
    if fading >= FADE {
        return None;
    }
    Some((235.0 * (1.0 - fading.as_secs_f64() / FADE.as_secs_f64())).round() as u8)
}

struct Shown {
    win: isize,
    text: Vec<u16>,
    layout: Layout,
    dry_run: bool,
    font: isize,
    born: Instant,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

/// Show `h` (on the UI thread), replacing what is on screen.
pub fn show(h: &ActHint, font: isize, exclude_from_capture: bool) {
    close();
    let text: Vec<u16> = tag_text(h).encode_utf16().collect();
    // SAFETY: a top-level window of our own class, made and painted on the UI thread.
    unsafe {
        let Ok(win) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("WinDive"),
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
        // The DPI where the hint lands, and the tag's size in the tray's font.
        let point =
            h.at.unwrap_or((h.region[0] + h.region[2] / 2.0, h.region[1] + h.region[3] / 2.0));
        let _ = SetWindowPos(
            win,
            None,
            point.0 as i32,
            point.1 as i32,
            1,
            1,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(win).max(96) as f64 / 96.0;
        let dc = GetDC(Some(win));
        let old = (font != 0).then(|| SelectObject(dc, HGDIOBJ(font as *mut _)));
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &text, &mut size);
        if let Some(old) = old {
            SelectObject(dc, old);
        }
        ReleaseDC(Some(win), dc);
        let layout = layout(h, (size.cx.max(1), size.cy.max(1)), scale);
        let [x, y, w, hgt] = layout.window;
        let _ = SetLayeredWindowAttributes(win, KEY, alpha(Duration::ZERO).unwrap_or(235), LWA_COLORKEY | LWA_ALPHA);
        *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Shown {
            win: win.0 as isize,
            text,
            layout,
            dry_run: h.dry_run,
            font,
            born: Instant::now(),
        });
        let _ = SetWindowPos(win, Some(HWND_TOPMOST), x, y, w, hgt, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        SetTimer(Some(win), TICK, 40, None);
    }
}

/// Take the overlay off the screen, if it is there.
pub fn close() {
    let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(s) = shown {
        // SAFETY: our own window, on the UI thread.
        unsafe {
            let _ = DestroyWindow(hwnd(s.win));
        }
    }
}

/// Paint the ring, the drag line and the tag.
///
/// SAFETY: `dc` is the paint DC of the overlay window.
unsafe fn paint(dc: HDC, s: &Shown, client: RECT) {
    unsafe {
        let key = CreateSolidBrush(KEY);
        FillRect(dc, &client, key);
        let _ = DeleteObject(key.into());
        let colour = if s.dry_run { DRY } else { ACT };
        let l = &s.layout;
        let width = (l.radius / 6).max(3);
        let pen = CreatePen(PS_SOLID, width, colour);
        let old_pen = SelectObject(dc, pen.into());
        let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        if let (Some((x, y)), Some((tx, ty))) = (l.ring, l.to) {
            let _ = MoveToEx(dc, x, y, None);
            let _ = LineTo(dc, tx, ty);
            let r = l.radius / 2;
            let _ = Ellipse(dc, tx - r, ty - r, tx + r, ty + r);
        }
        if let Some((x, y)) = l.ring {
            let r = l.radius;
            let _ = Ellipse(dc, x - r, y - r, x + r, y + r);
            // A dot in the middle: the exact spot.
            let dot = CreateSolidBrush(colour);
            let inner = SelectObject(dc, dot.into());
            let d = width;
            let _ = Ellipse(dc, x - d, y - d, x + d, y + d);
            SelectObject(dc, inner);
            let _ = DeleteObject(dot.into());
        }
        // The tag: a filled rounded box with white text.
        let fill = CreateSolidBrush(colour);
        SelectObject(dc, fill.into());
        let [tx, ty, tw, th] = l.tag;
        let corner = th / 2;
        let _ = RoundRect(dc, tx, ty, tx + tw, ty + th, corner, corner);
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(fill.into());
        let _ = DeleteObject(pen.into());
        let old_font = (s.font != 0).then(|| SelectObject(dc, HGDIOBJ(s.font as *mut _)));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, WHITE);
        let mut text = s.text.clone();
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
            let since = SHOWN
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .filter(|s| s.win == win.0 as isize)
                .map(|s| s.born.elapsed());
            match since.and_then(alpha) {
                // SAFETY: our own layered window.
                Some(a) => unsafe {
                    let _ = SetLayeredWindowAttributes(win, KEY, a, LWA_COLORKEY | LWA_ALPHA);
                },
                None => {
                    if since.is_some() {
                        close();
                    } else {
                        // SAFETY: a stale overlay window of our own.
                        unsafe {
                            let _ = DestroyWindow(win);
                        }
                    }
                }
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

    fn hint(at: Option<(f64, f64)>, to: Option<(f64, f64)>, dry_run: bool) -> ActHint {
        ActHint {
            at,
            to,
            label: "click".into(),
            region: [0.0, 0.0, 1920.0, 1080.0],
            dry_run,
        }
    }

    #[test]
    fn the_ring_sits_on_the_spot_and_the_tag_beside_it() {
        let l = layout(&hint(Some((500.0, 300.0)), None, false), (40, 16), 1.0);
        let [x, y, w, h] = l.window;
        let (rx, ry) = l.ring.unwrap();
        assert_eq!((x + rx, y + ry), (500, 300), "the ring's centre is the global point");
        let [tx, _, tw, th] = l.tag;
        assert!(tx > rx + l.radius, "the tag is right of the ring");
        assert!(
            tx + tw <= w && l.tag[1] >= 0 && l.tag[1] + th <= h,
            "the tag fits the window"
        );
    }

    #[test]
    fn a_drag_reaches_its_end_and_keys_show_at_the_bottom_of_the_view() {
        let l = layout(&hint(Some((100.0, 100.0)), Some((400.0, 50.0)), false), (40, 16), 1.0);
        let [x, y, w, h] = l.window;
        let (ex, ey) = l.to.unwrap();
        assert_eq!((x + ex, y + ey), (400, 50));
        assert!(ex + l.radius <= w && ey - l.radius >= 0 && ey + l.radius <= h);
        let keys = layout(&hint(None, None, false), (60, 16), 1.0);
        assert!(keys.ring.is_none());
        let [kx, ky, kw, kh] = keys.window;
        assert!((kx + kw / 2 - 960).abs() <= 2, "centred under the view");
        assert!(ky + kh <= 1080 && ky > 900, "near the bottom of the view");
    }

    #[test]
    fn a_dry_run_says_would_and_the_overlay_fades_then_goes() {
        assert_eq!(tag_text(&hint(None, None, true)), "would click");
        assert_eq!(tag_text(&hint(None, None, false)), "click");
        let typing = ActHint {
            label: "typing…".into(),
            ..hint(None, None, true)
        };
        assert_eq!(tag_text(&typing), "would type");
        assert_eq!(alpha(Duration::ZERO), Some(235));
        let mid = alpha(HOLD + FADE / 2).unwrap();
        assert!(mid > 100 && mid < 135, "{mid}");
        assert_eq!(alpha(HOLD + FADE), None);
    }

    #[test]
    fn it_scales_with_the_screen() {
        let small = layout(&hint(Some((500.0, 300.0)), None, false), (40, 16), 1.0);
        let big = layout(&hint(Some((500.0, 300.0)), None, false), (40, 16), 2.0);
        assert_eq!(big.radius, 2 * small.radius);
    }
}
