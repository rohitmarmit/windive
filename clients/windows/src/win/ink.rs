//! Drawings: what WinDive draws on the screen to show or explain (the
//! `draw` capability): boxes, circles, arrows, numbered steps, labels,
//! cards, answer cards, pointers and ink, painted smooth (GDI+) on one
//! transparent window over all screens. Clicks pass through it, it never
//! takes focus, and it is kept out of every screenshot, so the model never
//! sees (or acts on) its own drawings. A drawing fades after a while unless
//! it was drawn with `keep`; `@id` replaces or erases one; `clear` and the
//! tray's Clear button take them all away.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windive_client_core::draw::{Ink, Kind, Placed, color};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::*;
// GDI+ has its own `Ok` (a Status): keep the Result one.
use std::result::Result::Ok;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

pub const CLASS: PCWSTR = w!("WinDiveTrayInk");
const TICK: usize = 1;
const FADE: Duration = Duration::from_millis(600);
/// GDI+'s PixelFormat32bppPARGB.
const PARGB: i32 = 0x000E_200B;
/// WinDive's orange; blue in a dry run.
const ORANGE: u32 = 0xFFF5_6A30;
const BLUE: u32 = 0xFF2E_8AE0;
const CARD: u32 = 0xEE1C_1E24;
const WHITE: u32 = 0xFFFF_FFFF;
/// The most drawings on screen at once; the oldest goes first.
const MAX_ITEMS: usize = 48;

/// How long a drawing stays before it fades; None: until erased.
pub fn life(ink: &Ink) -> Option<Duration> {
    if ink.draw.keep {
        return None;
    }
    let chars = ink.draw.text.as_deref().map_or(0, |t| t.chars().count()) as u64;
    Some(match ink.draw.kind {
        Kind::Card | Kind::Answer => Duration::from_millis((6000 + 70 * chars).min(30_000)),
        _ => Duration::from_millis((8000 + 50 * chars).min(15_000)),
    })
}

/// A drawing's opacity, 0-1, `since` it appeared; None once it is gone.
pub fn opacity(since: Duration, life: Option<Duration>) -> Option<f32> {
    let Some(life) = life else { return Some(1.0) };
    if since < life {
        return Some(1.0);
    }
    let fading = since - life;
    (fading < FADE).then(|| 1.0 - fading.as_secs_f32() / FADE.as_secs_f32())
}

/// Card and answer text without markdown marks: headings, bold, code.
pub fn plain(text: &str) -> String {
    text.lines()
        .map(|l| {
            let l = l.trim_start_matches('#').trim_start();
            let l = l
                .strip_prefix("- ")
                .or_else(|| l.strip_prefix("* "))
                .map_or(l.to_string(), |r| format!("• {r}"));
            l.replace("**", "").replace("__", "").replace('`', "")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether a drawing touches the rectangle `[x, y, w, h]` (`erase X Y W H`).
pub fn touches(at: &Placed, r: [f64; 4]) -> bool {
    let inside = |x: f64, y: f64| x >= r[0] && y >= r[1] && x <= r[0] + r[2] && y <= r[1] + r[3];
    match at {
        Placed::Rect([x, y, w, h]) => x + w >= r[0] && *x <= r[0] + r[2] && y + h >= r[1] && *y <= r[1] + r[3],
        Placed::Circle(x, y, _) | Placed::At(x, y) => inside(*x, *y),
        Placed::Seg([a, b, c, d]) => inside(*a, *b) || inside(*c, *d),
        Placed::Points(p) => p.iter().any(|(x, y)| inside(*x, *y)),
        Placed::Free(_) => false,
    }
}

struct Item {
    ink: Ink,
    born: Instant,
    life: Option<Duration>,
}

struct Board {
    win: isize,
    items: Vec<Item>,
    /// The virtual screen, `[x, y, w, h]`.
    screen: [i32; 4],
}

static BOARD: Mutex<Option<Board>> = Mutex::new(None);
static GDIPLUS: Mutex<usize> = Mutex::new(0);

fn hwnd(raw: isize) -> HWND {
    HWND(raw as *mut _)
}

fn start_gdiplus() -> bool {
    let mut token = GDIPLUS.lock().unwrap_or_else(|e| e.into_inner());
    if *token == 0 {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let mut out = GdiplusStartupOutput::default();
        // SAFETY: plain GDI+ start-up, once for the process.
        let status = unsafe { GdiplusStartup(&mut *token, &input, &mut out) };
        if status != windows::Win32::Graphics::GdiPlus::Ok {
            *token = 0;
        }
    }
    *token != 0
}

/// Show a drawing (on the UI thread): `clear`, `erase` or a new shape.
/// Returns false when nothing could be drawn (no GDI+).
pub fn show(ink: Ink, exclude_from_capture: bool) -> bool {
    if !start_gdiplus() {
        return false;
    }
    let mut board = BOARD.lock().unwrap_or_else(|e| e.into_inner());
    match ink.draw.kind {
        Kind::Clear => {
            if let Some(b) = board.as_mut() {
                b.items.clear();
            }
        }
        Kind::Erase => {
            if let Some(b) = board.as_mut() {
                match (&ink.draw.id, &ink.at) {
                    (Some(id), _) => b.items.retain(|i| i.ink.draw.id.as_ref() != Some(id)),
                    (None, Placed::Rect(r)) => b.items.retain(|i| !touches(&i.ink.at, *r)),
                    _ => {}
                }
            }
        }
        _ => {
            if board.is_none() {
                let Some(b) = open(exclude_from_capture) else {
                    return false;
                };
                *board = Some(b);
            }
            let b = board.as_mut().expect("opened above");
            if let Some(id) = &ink.draw.id {
                b.items.retain(|i| i.ink.draw.id.as_ref() != Some(id));
            }
            if b.items.len() >= MAX_ITEMS {
                b.items.remove(0);
            }
            b.items.push(Item {
                life: life(&ink),
                ink,
                born: Instant::now(),
            });
        }
    }
    if let Some(b) = board.as_mut() {
        render(b);
    }
    true
}

/// Take every drawing away (the Clear button, a new request).
pub fn clear() -> bool {
    let mut board = BOARD.lock().unwrap_or_else(|e| e.into_inner());
    let had = board.as_ref().is_some_and(|b| !b.items.is_empty());
    if let Some(b) = board.take() {
        // SAFETY: our own window, on the UI thread.
        unsafe {
            let _ = DestroyWindow(hwnd(b.win));
        }
    }
    had
}

/// Whether any drawing is on screen.
pub fn any() -> bool {
    BOARD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|b| !b.items.is_empty())
}

fn open(exclude_from_capture: bool) -> Option<Board> {
    // SAFETY: a top-level window of our own class, made on the UI thread.
    unsafe {
        let screen = [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        ];
        let win = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("WinDive drawings"),
            WS_POPUP,
            screen[0],
            screen[1],
            screen[2],
            screen[3],
            None,
            None,
            None,
            None,
        )
        .ok()?;
        if exclude_from_capture {
            let _ = SetWindowDisplayAffinity(win, WDA_EXCLUDEFROMCAPTURE);
        }
        let _ = ShowWindow(win, SW_SHOWNOACTIVATE);
        SetTimer(Some(win), TICK, 50, None);
        Some(Board {
            win: win.0 as isize,
            items: Vec::new(),
            screen,
        })
    }
}

/// Drop what has faded and paint the rest.
fn render(b: &mut Board) {
    b.items.retain(|i| opacity(i.born.elapsed(), i.life).is_some());
    let [sx, sy, w, h] = b.screen;
    // SAFETY: a DIB of our own, painted by GDI+ and handed to the layered window.
    unsafe {
        let screen_dc = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen_dc));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen_dc);
            return;
        };
        let old = SelectObject(mem, dib.into());
        let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
        GdipCreateBitmapFromScan0(w, h, w * 4, PARGB, Some(bits as *const u8), &mut bitmap);
        let mut g: *mut GpGraphics = std::ptr::null_mut();
        if !bitmap.is_null() {
            GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut g);
        }
        if !g.is_null() {
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
            let dpi = windows::Win32::UI::HiDpi::GetDpiForSystem().max(96) as f32 / 96.0;
            let mut p = Painter { g, dpi };
            for item in &b.items {
                let op = opacity(item.born.elapsed(), item.life).unwrap_or(0.0);
                p.draw(&item.ink, op, sx as f32, sy as f32);
            }
            GdipDeleteGraphics(g);
        }
        if !bitmap.is_null() {
            GdipDisposeImage(bitmap as *mut GpImage);
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let pos = POINT { x: sx, y: sy };
        let size = SIZE { cx: w, cy: h };
        let src = POINT { x: 0, y: 0 };
        let _ = UpdateLayeredWindow(
            hwnd(b.win),
            Some(screen_dc),
            Some(&pos),
            Some(&size),
            Some(mem),
            Some(&src),
            windows::Win32::Foundation::COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen_dc);
    }
}

/// `c` (0xAARRGGBB) at `op` of its opacity.
fn fade(c: u32, op: f32) -> u32 {
    let a = ((c >> 24) as f32 * op.clamp(0.0, 1.0)).round() as u32;
    a << 24 | (c & 0x00FF_FFFF)
}

struct Painter {
    g: *mut GpGraphics,
    dpi: f32,
}

// GDI+ drawing calls take a place, a size, a colour and a mode: kept flat.
#[allow(clippy::too_many_arguments)]
impl Painter {
    /// SAFETY (all methods): `self.g` is a live GDI+ graphics.
    unsafe fn pen(&self, c: u32, width: f32) -> *mut GpPen {
        let mut pen = std::ptr::null_mut();
        unsafe {
            GdipCreatePen1(c, width, UnitPixel, &mut pen);
            GdipSetPenStartCap(pen, LineCapRound);
            GdipSetPenEndCap(pen, LineCapRound);
            GdipSetPenLineJoin(pen, LineJoinRound);
        }
        pen
    }

    unsafe fn brush(&self, c: u32) -> *mut GpBrush {
        let mut b: *mut GpSolidFill = std::ptr::null_mut();
        unsafe { GdipCreateSolidFill(c, &mut b) };
        b as *mut GpBrush
    }

    unsafe fn rounded(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
        let mut path = std::ptr::null_mut();
        let d = (2.0 * r).min(w).min(h).max(1.0);
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
        }
        path
    }

    /// Text in a box `[x, y, w, h]`; `measure` only: its size, nothing drawn.
    unsafe fn text(
        &self,
        s: &str,
        size: f32,
        bold: bool,
        c: u32,
        rect: [f32; 4],
        center: bool,
        measure: bool,
    ) -> (f32, f32) {
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut family = std::ptr::null_mut();
        let mut font = std::ptr::null_mut();
        let mut format = std::ptr::null_mut();
        let mut out = RectF::default();
        unsafe {
            GdipCreateFontFamilyFromName(w!("Segoe UI"), std::ptr::null_mut(), &mut family);
            GdipCreateFont(
                family,
                size * self.dpi,
                if bold { FontStyleBold.0 } else { 0 },
                UnitPixel,
                &mut font,
            );
            GdipCreateStringFormat(0, 0, &mut format);
            if center {
                GdipSetStringFormatAlign(format, StringAlignmentCenter);
                GdipSetStringFormatLineAlign(format, StringAlignmentCenter);
            }
            let layout = RectF {
                X: rect[0],
                Y: rect[1],
                Width: rect[2],
                Height: rect[3],
            };
            if measure {
                GdipMeasureString(
                    self.g,
                    PCWSTR(wide.as_ptr()),
                    wide.len() as i32,
                    font,
                    &layout,
                    format,
                    &mut out,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
            } else {
                let brush = self.brush(c);
                GdipDrawString(
                    self.g,
                    PCWSTR(wide.as_ptr()),
                    wide.len() as i32,
                    font,
                    &layout,
                    format,
                    brush,
                );
                GdipDeleteBrush(brush);
            }
            GdipDeleteStringFormat(format);
            GdipDeleteFont(font);
            GdipDeleteFontFamily(family);
        }
        (out.Width, out.Height)
    }

    /// A filled pill with white text, its left edge at (x, y-middle).
    unsafe fn tag(&self, s: &str, c: u32, x: f32, y: f32, op: f32) {
        let s: String = s.chars().take(120).collect();
        unsafe {
            let (tw, th) = self.text(&s, 13.0, true, 0, [0.0, 0.0, 600.0 * self.dpi, 200.0], false, true);
            let pad = 8.0 * self.dpi;
            let (w, h) = (tw + 2.0 * pad, th + 0.6 * pad);
            let top = y - h / 2.0;
            let path = self.rounded(x, top, w, h, h / 2.0);
            let fill = self.brush(fade(c, op));
            GdipFillPath(self.g, fill, path);
            GdipDeleteBrush(fill);
            GdipDeletePath(path);
            self.text(&s, 13.0, true, fade(WHITE, op), [x, top, w, h], true, false);
        }
    }

    /// A dark card with white text, top-left at (x, y), kept on `screen`.
    unsafe fn card(&self, s: &str, x: f32, y: f32, max_w: f32, size: f32, op: f32, accent: u32) {
        let s = plain(s);
        unsafe {
            let pad = 14.0 * self.dpi;
            let (tw, th) = self.text(&s, size, false, 0, [0.0, 0.0, max_w, 4000.0], false, true);
            let (w, h) = (tw + 2.0 * pad + 2.0, th + 2.0 * pad);
            let path = self.rounded(x, y, w, h, 12.0 * self.dpi);
            let fill = self.brush(fade(CARD, op));
            GdipFillPath(self.g, fill, path);
            GdipDeleteBrush(fill);
            let edge = self.pen(fade(accent, op), 2.0 * self.dpi);
            GdipDrawPath(self.g, edge, path);
            GdipDeletePen(edge);
            GdipDeletePath(path);
            self.text(
                &s,
                size,
                false,
                fade(WHITE, op),
                [x + pad, y + pad, tw + 2.0, th + 1.0],
                false,
                false,
            );
        }
    }

    unsafe fn draw(&mut self, ink: &Ink, op: f32, ox: f32, oy: f32) {
        let d = &ink.draw;
        let base = d
            .color
            .as_deref()
            .and_then(color)
            .unwrap_or(if ink.dry_run { BLUE } else { ORANGE });
        let c = fade(base, op);
        let width = d.width.map_or(4.0, |w| w as f32) * self.dpi;
        let label = d.text.as_deref();
        let p = |x: f64, y: f64| (x as f32 - ox, y as f32 - oy);
        unsafe {
            match (&d.kind, &ink.at) {
                (Kind::Box | Kind::Ellipse, Placed::Rect([x, y, w, h])) => {
                    let (x, y) = p(*x, *y);
                    let (w, h) = (*w as f32, *h as f32);
                    let pad = 4.0 * self.dpi;
                    let (x, y, w, h) = (x - pad, y - pad, w + 2.0 * pad, h + 2.0 * pad);
                    let pen = self.pen(c, width);
                    let fill = self.brush(fade(base & 0x00FF_FFFF | 0x2E00_0000, op));
                    if d.kind == Kind::Ellipse {
                        GdipFillEllipse(self.g, fill, x, y, w, h);
                        GdipDrawEllipse(self.g, pen, x, y, w, h);
                    } else {
                        let path = self.rounded(x, y, w, h, 8.0 * self.dpi);
                        GdipFillPath(self.g, fill, path);
                        GdipDrawPath(self.g, pen, path);
                        GdipDeletePath(path);
                    }
                    GdipDeleteBrush(fill);
                    GdipDeletePen(pen);
                    if let Some(t) = label {
                        self.tag(t, base, x, y - 16.0 * self.dpi, op);
                    }
                }
                (Kind::Circle, Placed::Circle(x, y, r)) => {
                    let (x, y) = p(*x, *y);
                    let r = *r as f32;
                    let pen = self.pen(c, width);
                    GdipDrawEllipse(self.g, pen, x - r, y - r, 2.0 * r, 2.0 * r);
                    GdipDeletePen(pen);
                    if let Some(t) = label {
                        self.tag(t, base, x + r + 8.0 * self.dpi, y, op);
                    }
                }
                (Kind::Line | Kind::Arrow, Placed::Seg([a, b, cx, cy])) => {
                    let (x1, y1) = p(*a, *b);
                    let (x2, y2) = p(*cx, *cy);
                    let pen = self.pen(c, width);
                    let mut cap = std::ptr::null_mut();
                    if d.kind == Kind::Arrow {
                        GdipCreateAdjustableArrowCap(4.0, 4.0, true, &mut cap);
                        GdipSetPenCustomEndCap(pen, cap as *mut GpCustomLineCap);
                    }
                    if d.kind == Kind::Arrow && !d.straight {
                        // A gentle curve, bowed to one side.
                        let (mx, my) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
                        let (dx, dy) = (x2 - x1, y2 - y1);
                        let pts = [
                            PointF { X: x1, Y: y1 },
                            PointF {
                                X: mx - dy * 0.12,
                                Y: my + dx * 0.12,
                            },
                            PointF { X: x2, Y: y2 },
                        ];
                        GdipDrawCurve(self.g, pen, pts.as_ptr(), 3);
                    } else {
                        GdipDrawLine(self.g, pen, x1, y1, x2, y2);
                    }
                    if !cap.is_null() {
                        GdipDeleteCustomLineCap(cap as *mut GpCustomLineCap);
                    }
                    GdipDeletePen(pen);
                    if let Some(t) = label {
                        self.tag(t, base, x1 + 6.0 * self.dpi, y1, op);
                    }
                }
                (Kind::Stroke | Kind::Pen | Kind::Marker, Placed::Points(points)) => {
                    let pts: Vec<PointF> = points
                        .iter()
                        .map(|(x, y)| {
                            let (x, y) = p(*x, *y);
                            PointF { X: x, Y: y }
                        })
                        .collect();
                    let (colour, w) = match d.kind {
                        Kind::Marker => (fade(base & 0x00FF_FFFF | 0x6600_0000, op), width * 4.0),
                        Kind::Pen => (c, d.width.map_or(3.0, |w| w as f32) * self.dpi),
                        _ => (c, width),
                    };
                    let pen = self.pen(colour, w);
                    if d.kind == Kind::Stroke {
                        GdipDrawCurve(self.g, pen, pts.as_ptr(), pts.len() as i32);
                    } else {
                        GdipDrawLines(self.g, pen, pts.as_ptr(), pts.len() as i32);
                    }
                    GdipDeletePen(pen);
                }
                (Kind::Step, Placed::At(x, y)) => {
                    let (x, y) = p(*x, *y);
                    let r = 15.0 * self.dpi;
                    let fill = self.brush(c);
                    GdipFillEllipse(self.g, fill, x - r, y - r, 2.0 * r, 2.0 * r);
                    GdipDeleteBrush(fill);
                    let ring = self.pen(fade(WHITE, op), 2.0 * self.dpi);
                    GdipDrawEllipse(self.g, ring, x - r, y - r, 2.0 * r, 2.0 * r);
                    GdipDeletePen(ring);
                    let k = d.step.unwrap_or(1).to_string();
                    self.text(
                        &k,
                        14.0,
                        true,
                        fade(WHITE, op),
                        [x - r, y - r, 2.0 * r, 2.0 * r],
                        true,
                        false,
                    );
                    if let Some(t) = label {
                        self.tag(t, base, x + r + 6.0 * self.dpi, y, op);
                    }
                }
                (Kind::Label, Placed::At(x, y)) => {
                    let (x, y) = p(*x, *y);
                    self.tag(label.unwrap_or_default(), base, x + 6.0 * self.dpi, y, op);
                }
                (Kind::Text, Placed::At(x, y)) => {
                    let (x, y) = p(*x, *y);
                    let t = label.unwrap_or_default();
                    let size = 18.0;
                    let box_ = [x, y, 900.0 * self.dpi, 400.0 * self.dpi];
                    // A dark halo keeps it readable on any background.
                    for (dx, dy) in [
                        (-1.5, 0.0),
                        (1.5, 0.0),
                        (0.0, -1.5),
                        (0.0, 1.5),
                        (1.2, 1.2),
                        (-1.2, -1.2),
                    ] {
                        let r = [box_[0] + dx * self.dpi, box_[1] + dy * self.dpi, box_[2], box_[3]];
                        self.text(t, size, true, fade(0xC000_0000, op), r, false, false);
                    }
                    self.text(
                        t,
                        size,
                        true,
                        fade(if d.color.is_some() { base } else { WHITE }, op),
                        box_,
                        false,
                        false,
                    );
                }
                (Kind::Card, Placed::At(x, y)) => {
                    let (x, y) = p(*x, *y);
                    let t = label.unwrap_or_default();
                    self.card(
                        t,
                        x + 10.0 * self.dpi,
                        y - 20.0 * self.dpi,
                        360.0 * self.dpi,
                        14.0,
                        op,
                        base,
                    );
                }
                (Kind::Answer, at) => {
                    let t = label.unwrap_or_default();
                    let max_w = 480.0 * self.dpi;
                    let (x, y) = match at {
                        Placed::At(x, y) => {
                            let (x, y) = p(*x, *y);
                            (x + 10.0 * self.dpi, y)
                        }
                        // No place: the top right of the area WinDive sees.
                        Placed::Free([rx, ry, rw, _]) => {
                            let (x, y) = p(rx + rw, *ry);
                            (x - max_w - 60.0 * self.dpi, y + 40.0 * self.dpi)
                        }
                        _ => return,
                    };
                    self.card(t, x, y, max_w, 15.0, op, base);
                }
                (Kind::Point, Placed::At(x, y)) => {
                    let (x, y) = p(*x, *y);
                    // A pointer arrow like WinDive's cursor, tip on the spot.
                    let s = 1.4 * self.dpi;
                    let shape = [
                        (0.0, 0.0),
                        (0.0, 22.0),
                        (6.0, 17.0),
                        (10.0, 26.0),
                        (14.0, 24.0),
                        (10.0, 16.0),
                        (17.0, 16.0),
                    ];
                    let pts: Vec<PointF> = shape
                        .iter()
                        .map(|(a, b)| PointF {
                            X: x + a * s,
                            Y: y + b * s,
                        })
                        .collect();
                    let fill = self.brush(c);
                    GdipFillPolygon(self.g, fill, pts.as_ptr(), pts.len() as i32, FillModeAlternate);
                    GdipDeleteBrush(fill);
                    let edge = self.pen(fade(WHITE, op), 1.5 * self.dpi);
                    let mut closed = pts.clone();
                    closed.push(pts[0]);
                    GdipDrawLines(self.g, edge, closed.as_ptr(), closed.len() as i32);
                    GdipDeletePen(edge);
                    if let Some(t) = label {
                        self.tag(t, base, x + 22.0 * s, y + 24.0 * s, op);
                    }
                }
                _ => {}
            }
        }
    }
}

pub extern "system" fn proc_(win: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            let mut board = BOARD.lock().unwrap_or_else(|e| e.into_inner());
            match board.as_mut().filter(|b| b.win == win.0 as isize) {
                Some(b) => {
                    // Repaint only while something fades or just went.
                    let fading = b.items.iter().any(|i| {
                        let since = i.born.elapsed();
                        i.life
                            .is_some_and(|l| since >= l && since < l + FADE + Duration::from_millis(100))
                    });
                    let gone = b.items.iter().any(|i| opacity(i.born.elapsed(), i.life).is_none());
                    if fading || gone {
                        render(b);
                    }
                    if b.items.is_empty() {
                        let b = board.take().expect("checked");
                        // SAFETY: our own window, on the UI thread.
                        unsafe {
                            let _ = DestroyWindow(hwnd(b.win));
                        }
                    }
                }
                // SAFETY: a stale window of our own.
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
    use windive_client_core::draw::{Draw, Geom};

    fn ink(kind: Kind, text: Option<&str>, keep: bool) -> Ink {
        Ink {
            draw: Draw {
                kind,
                geom: Geom::None,
                text: text.map(str::to_string),
                step: None,
                id: None,
                color: None,
                keep,
                width: None,
                straight: false,
            },
            at: Placed::At(10.0, 10.0),
            scale: 1.0,
            dry_run: false,
        }
    }

    #[test]
    fn drawings_stay_long_enough_to_read_and_kept_ones_stay() {
        assert_eq!(life(&ink(Kind::Box, None, true)), None);
        assert_eq!(life(&ink(Kind::Box, None, false)), Some(Duration::from_secs(8)));
        let long = "x".repeat(500);
        assert_eq!(
            life(&ink(Kind::Answer, Some(&long), false)),
            Some(Duration::from_secs(30))
        );
        let l = Some(Duration::from_secs(1));
        assert_eq!(opacity(Duration::ZERO, l), Some(1.0));
        assert!(opacity(Duration::from_millis(1300), l).is_some_and(|o| o > 0.0 && o < 1.0));
        assert_eq!(opacity(Duration::from_secs(2), l), None);
        assert_eq!(opacity(Duration::from_secs(999), None), Some(1.0));
    }

    #[test]
    fn markdown_reads_as_plain_text_and_erase_finds_what_it_covers() {
        assert_eq!(
            plain("## Steps\n- **Open** `Settings`\n* then Save"),
            "Steps\n• Open Settings\n• then Save"
        );
        let r = [0.0, 0.0, 100.0, 100.0];
        assert!(touches(&Placed::Rect([90.0, 90.0, 50.0, 50.0]), r));
        assert!(!touches(&Placed::Rect([200.0, 0.0, 10.0, 10.0]), r));
        assert!(touches(&Placed::Seg([500.0, 500.0, 50.0, 50.0]), r));
        assert!(!touches(&Placed::Free(r), r));
        assert_eq!(fade(0xFF11_2233, 0.5), 0x8011_2233);
    }
}
