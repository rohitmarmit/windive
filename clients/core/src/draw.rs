//! Draw lines (the `draw` capability, docs in the brain's draw.py): shapes,
//! labels, cards, ink and pointers on the person's screen, in the same
//! stream as click and type. Pure: parse a line, then place it on the
//! screen with the frame's mapping (and the turn's element table for `#N`).
//! A client overlay paints the result; nothing here posts input.
//!
//! ```text
//!     box X Y W H ["label"]     circle X Y R ["label"]   ellipse X Y W H
//!     line X1 Y1 X2 Y2          arrow X1 Y1 X2 Y2 ["label"]
//!     stroke X1 Y1 X2 Y2 ...    pen|marker X Y DX DY [DX DY ...]
//!     step K X Y ["label"]      label|card|text X Y "text"
//!     answer "text" | answer X Y "text"         point X Y ["label"]
//!     erase @id | erase X Y W H                 clear
//!     #N in place of the geometry: an element of the turn's table.
//! ```
//!
//! Options in any order: `@id` / `id=`, `color=` (a name or #RRGGBB[AA]),
//! `keep`, `width=N`, `straight`; `icon=` and `speed=` are read and ignored.

use crate::plan::Mapping;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Box,
    Ellipse,
    Circle,
    Line,
    Arrow,
    Stroke,
    Pen,
    Marker,
    Step,
    Label,
    Card,
    Text,
    Answer,
    Point,
    Erase,
    Clear,
}

/// Where a parsed line draws, in frame pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Geom {
    Rect(i64, i64, i64, i64),
    Circle(i64, i64, i64),
    Seg(i64, i64, i64, i64),
    Points(Vec<(i64, i64)>),
    At(i64, i64),
    Element(u32),
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Draw {
    pub kind: Kind,
    pub geom: Geom,
    pub text: Option<String>,
    pub step: Option<u32>,
    pub id: Option<String>,
    pub color: Option<String>,
    pub keep: bool,
    pub width: Option<u32>,
    pub straight: bool,
}

/// Where it draws on the screen, in global points.
#[derive(Debug, Clone, PartialEq)]
pub enum Placed {
    /// `[x, y, w, h]`.
    Rect([f64; 4]),
    Circle(f64, f64, f64),
    Seg([f64; 4]),
    Points(Vec<(f64, f64)>),
    At(f64, f64),
    /// No place given (an answer card, clear, erase @id): the area the
    /// session sees, `[x, y, w, h]`.
    Free([f64; 4]),
}

/// A drawing ready for the overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct Ink {
    pub draw: Draw,
    pub at: Placed,
    /// Points per frame pixel (line widths and text follow the screen).
    pub scale: f64,
    pub dry_run: bool,
}

const KINDS: [(&str, Kind); 22] = [
    ("box", Kind::Box),
    ("highlight", Kind::Box),
    ("rect", Kind::Box),
    ("rectangle", Kind::Box),
    ("ellipse", Kind::Ellipse),
    ("oval", Kind::Ellipse),
    ("circle", Kind::Circle),
    ("line", Kind::Line),
    ("arrow", Kind::Arrow),
    ("stroke", Kind::Stroke),
    ("polyline", Kind::Stroke),
    ("pen", Kind::Pen),
    ("marker", Kind::Marker),
    ("highlighter", Kind::Marker),
    ("step", Kind::Step),
    ("badge", Kind::Step),
    ("label", Kind::Label),
    ("card", Kind::Card),
    ("callout", Kind::Card),
    ("text", Kind::Text),
    ("answer", Kind::Answer),
    ("point", Kind::Point),
];

/// The draw verb a line starts with, or None (not a draw line).
pub fn kind_of(line: &str) -> Option<Kind> {
    let word: String = line
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_alphabetic() || *c == '_')
        .collect::<String>()
        .to_ascii_lowercase();
    match word.as_str() {
        "erase" | "eraser" => Some(Kind::Erase),
        "clear" => Some(Kind::Clear),
        w => KINDS.iter().find(|(name, _)| *name == w).map(|(_, k)| *k),
    }
}

fn tokens(rest: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut chars = rest.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace() || *c == ',') {
            chars.next();
        }
        let Some(&c) = chars.peek() else { return Ok(out) };
        if c == '"' || c == '\'' {
            chars.next();
            let mut text = String::from('"');
            let mut closed = false;
            while let Some(ch) = chars.next() {
                match ch {
                    '\\' => match chars.next() {
                        Some('n') => text.push('\n'),
                        Some('t') => text.push('\t'),
                        Some(other) => text.push(other),
                        None => break,
                    },
                    ch if ch == c => {
                        closed = true;
                        break;
                    }
                    ch => text.push(ch),
                }
            }
            if !closed {
                return Err("unterminated quoted string".into());
            }
            out.push(text);
        } else {
            let mut word = String::new();
            while let Some(&ch) = chars.peek() {
                if ch.is_whitespace() || ch == ',' || ch == '"' {
                    break;
                }
                word.push(ch);
                chars.next();
            }
            out.push(word);
        }
    }
}

fn number(t: &str) -> Option<i64> {
    let v: f64 = t.parse().ok()?;
    (v.is_finite() && v.abs() < 1e9).then(|| v.round() as i64)
}

fn element(t: &str) -> Option<u32> {
    t.strip_prefix('#')?.parse().ok()
}

/// Parse a draw line; None when it is not one.
pub fn parse(line: &str) -> Option<Result<Draw, String>> {
    let kind = kind_of(line)?;
    let line = line.trim();
    let verb_len = line
        .find(|c: char| !(c.is_ascii_alphabetic() || c == '_'))
        .unwrap_or(line.len());
    Some(parse_rest(kind, &line[verb_len..]))
}

fn parse_rest(kind: Kind, rest: &str) -> Result<Draw, String> {
    let toks = tokens(rest)?;
    let mut d = Draw {
        kind,
        geom: Geom::None,
        text: None,
        step: None,
        id: None,
        color: None,
        keep: false,
        width: None,
        straight: false,
    };
    let mut i = 0;
    if kind == Kind::Step {
        let k = toks.first().and_then(|t| number(t)).ok_or("step needs K X Y or K #N")?;
        if !(1..=99).contains(&k) {
            return Err("step number must be 1-99".into());
        }
        d.step = Some(k as u32);
        i = 1;
    }
    if let Some(n) = toks.get(i).and_then(|t| element(t)) {
        d.geom = Geom::Element(n);
        i += 1;
    } else {
        let mut nums = Vec::new();
        while let Some(v) = toks.get(i).and_then(|t| number(t)) {
            nums.push(v);
            i += 1;
        }
        d.geom = geom(kind, &nums)?;
    }
    for t in &toks[i..] {
        if let Some(text) = t.strip_prefix('"') {
            if d.text.is_some() {
                return Err("only one quoted text".into());
            }
            d.text = Some(text.to_string());
            continue;
        }
        let (key, value) = t.split_once('=').unwrap_or((t.as_str(), ""));
        let key = key.to_ascii_lowercase();
        match key.as_str() {
            _ if t.starts_with('@') => d.id = Some(t[1..].to_string()),
            "id" => d.id = Some(value.to_string()),
            "keep" => d.keep = true,
            "straight" => d.straight = true,
            "color" | "colour" => d.color = Some(value.to_ascii_lowercase()),
            "width" => d.width = number(value).map(|w| w.clamp(1, 24) as u32),
            "icon" | "speed" => {}
            _ if color(&key).is_some() && value.is_empty() => d.color = Some(key),
            _ => return Err(format!("unknown option {t:?}")),
        }
    }
    let needs_text = matches!(kind, Kind::Label | Kind::Card | Kind::Text | Kind::Answer);
    if needs_text && d.text.as_deref().is_none_or(|t| t.trim().is_empty()) {
        return Err(format!("{kind:?} needs text").to_lowercase());
    }
    Ok(d)
}

fn geom(kind: Kind, n: &[i64]) -> Result<Geom, String> {
    let need = |count: usize, what: &str| -> Result<(), String> {
        if n.len() == count {
            Ok(())
        } else {
            Err(what.to_string())
        }
    };
    Ok(match kind {
        Kind::Box | Kind::Ellipse => {
            need(4, "needs X Y W H or #N")?;
            Geom::Rect(n[0], n[1], n[2], n[3])
        }
        Kind::Circle => {
            need(3, "circle needs X Y R or #N")?;
            Geom::Circle(n[0], n[1], n[2])
        }
        Kind::Line | Kind::Arrow => {
            need(4, "needs X1 Y1 X2 Y2")?;
            Geom::Seg(n[0], n[1], n[2], n[3])
        }
        Kind::Stroke => {
            if n.len() < 4 || n.len() % 2 == 1 || n.len() > 96 {
                return Err("stroke needs 2-48 points".into());
            }
            Geom::Points(n.chunks(2).map(|p| (p[0], p[1])).collect())
        }
        Kind::Pen | Kind::Marker => {
            if n.len() < 4 || n.len() % 2 == 1 || n.len() > 130 {
                return Err("needs X Y then moves DX DY".into());
            }
            let mut at = (n[0], n[1]);
            let mut points = vec![at];
            for m in n[2..].chunks(2) {
                at = (at.0 + m[0], at.1 + m[1]);
                points.push(at);
            }
            Geom::Points(points)
        }
        Kind::Step | Kind::Label | Kind::Card | Kind::Text | Kind::Point => {
            need(2, "needs X Y or #N")?;
            Geom::At(n[0], n[1])
        }
        Kind::Answer => match n.len() {
            0 => Geom::None,
            2 => Geom::At(n[0], n[1]),
            _ => return Err("answer needs \"text\", X Y \"text\" or #N \"text\"".into()),
        },
        Kind::Erase => match n.len() {
            0 => Geom::None,
            4 => Geom::Rect(n[0], n[1], n[2], n[3]),
            _ => return Err("erase needs @id or X Y W H".into()),
        },
        Kind::Clear => {
            need(0, "clear takes nothing")?;
            Geom::None
        }
    })
}

/// A colour as 0xAARRGGBB: a name the brain allows, or #RRGGBB[AA].
pub fn color(name: &str) -> Option<u32> {
    let named = match name {
        "red" => 0xFF3B30,
        "orange" => 0xFF9500,
        "yellow" => 0xFFCC00,
        "green" => 0x34C759,
        "mint" => 0x00C7BE,
        "teal" => 0x30B0C7,
        "cyan" => 0x32ADE6,
        "blue" => 0x007AFF,
        "indigo" => 0x5856D6,
        "purple" => 0xAF52DE,
        "pink" => 0xFF2D55,
        "brown" => 0xA2845E,
        "gray" | "grey" => 0x8E8E93,
        "white" => 0xFFFFFF,
        "black" => 0x000000,
        hex => {
            let h = hex.strip_prefix('#')?;
            let v = u32::from_str_radix(h, 16).ok()?;
            return match h.len() {
                6 => Some(0xFF00_0000 | v),
                8 => Some((v & 0xFF) << 24 | v >> 8),
                _ => None,
            };
        }
    };
    Some(0xFF00_0000 | named)
}

/// Place `d` on the screen. `elements`: the turn's table (`#N` frames in
/// the pixels of a frame `table_size`).
pub fn place(
    d: Draw,
    mapping: &Mapping,
    elements: Option<(&[windive_protocol::AxElement], [u32; 2])>,
    dry_run: bool,
) -> Result<Ink, String> {
    let [w, h] = mapping.frame;
    let sx = mapping.region[2] / w.max(1) as f64;
    let sy = mapping.region[3] / h.max(1) as f64;
    let inside = |x: i64, y: i64| x >= 0 && y >= 0 && x <= w as i64 && y <= h as i64;
    let pt = |x: i64, y: i64| -> Result<(f64, f64), String> {
        if !inside(x, y) {
            return Err("bad_command: point outside the frame".into());
        }
        Ok((mapping.region[0] + x as f64 * sx, mapping.region[1] + y as f64 * sy))
    };
    let at = match &d.geom {
        Geom::Rect(x, y, rw, rh) => {
            let (gx, gy) = pt(*x, *y)?;
            pt(x + rw, y + rh)?;
            Placed::Rect([gx, gy, *rw as f64 * sx, *rh as f64 * sy])
        }
        Geom::Circle(x, y, r) => {
            let (gx, gy) = pt(*x, *y)?;
            Placed::Circle(gx, gy, *r as f64 * (sx + sy) / 2.0)
        }
        Geom::Seg(x1, y1, x2, y2) => {
            let (a, b) = pt(*x1, *y1)?;
            let (c, e) = pt(*x2, *y2)?;
            Placed::Seg([a, b, c, e])
        }
        Geom::Points(p) => Placed::Points(p.iter().map(|(x, y)| pt(*x, *y)).collect::<Result<_, _>>()?),
        Geom::At(x, y) => {
            let (gx, gy) = pt(*x, *y)?;
            Placed::At(gx, gy)
        }
        Geom::Element(n) => {
            let (table, size) = elements.ok_or("bad_command: no element table for #N")?;
            let el = table
                .iter()
                .find(|e| e.n == Some(*n))
                .ok_or_else(|| format!("bad_command: no element #{n} in the table"))?;
            let m = Mapping {
                region: mapping.region,
                frame: size,
            };
            let ex = m.region[2] / size[0].max(1) as f64;
            let ey = m.region[3] / size[1].max(1) as f64;
            let rect = [
                m.region[0] + el.x as f64 * ex,
                m.region[1] + el.y as f64 * ey,
                el.w as f64 * ex,
                el.h as f64 * ey,
            ];
            match d.kind {
                Kind::Circle => Placed::Circle(
                    rect[0] + rect[2] / 2.0,
                    rect[1] + rect[3] / 2.0,
                    rect[2].max(rect[3]) / 2.0 + 6.0,
                ),
                // Pointing at an element: from below-right towards its middle.
                Kind::Arrow => {
                    let (cx, cy) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
                    Placed::Seg([cx + 90.0, cy + 70.0, cx + 8.0, cy + 6.0])
                }
                Kind::Box | Kind::Ellipse => Placed::Rect(rect),
                // Beside it: a label, card, badge or pointer at its right edge.
                _ => Placed::At(rect[0] + rect[2], rect[1] + rect[3] / 2.0),
            }
        }
        Geom::None => Placed::Free(mapping.region),
    };
    if let Some(c) = &d.color
        && color(c).is_none()
    {
        return Err(format!("bad_command: unknown color {c:?}"));
    }
    Ok(Ink {
        draw: d,
        at,
        scale: (sx + sy) / 2.0,
        dry_run,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> Mapping {
        Mapping {
            region: [100.0, 0.0, 2000.0, 1000.0],
            frame: [1000, 500],
        }
    }

    #[test]
    fn draw_lines_parse_with_their_options_and_other_lines_are_not_draws() {
        let d = parse(r#"box 10 20 30 40 "Save here" @save color=red keep width=4"#)
            .unwrap()
            .unwrap();
        assert_eq!(d.kind, Kind::Box);
        assert_eq!(d.geom, Geom::Rect(10, 20, 30, 40));
        assert_eq!(d.text.as_deref(), Some("Save here"));
        assert_eq!(
            (d.id.as_deref(), d.color.as_deref(), d.keep, d.width),
            (Some("save"), Some("red"), true, Some(4))
        );
        let s = parse(r#"step 2 #7 "Then this""#).unwrap().unwrap();
        assert_eq!((s.step, &s.geom), (Some(2), &Geom::Element(7)));
        let p = parse("marker 10 10 5 0 5 5").unwrap().unwrap();
        assert_eq!(p.geom, Geom::Points(vec![(10, 10), (15, 10), (20, 15)]));
        let a = parse(r#"answer "Line one\nLine two""#).unwrap().unwrap();
        assert_eq!((a.geom, a.text.as_deref()), (Geom::None, Some("Line one\nLine two")));
        assert_eq!(
            parse("arrow 1 2 3 4 blue straight").unwrap().unwrap().color.as_deref(),
            Some("blue")
        );
        assert_eq!(parse("erase @save").unwrap().unwrap().id.as_deref(), Some("save"));
        assert!(parse("clear").unwrap().is_ok());
        assert!(parse("circle 1 2").unwrap().is_err());
        assert!(parse("label 1 2").unwrap().is_err(), "a label needs text");
        assert!(parse(r#"card 1 2 "open"#).unwrap().is_err());
        assert!(parse("click 1 2").is_none());
        assert!(parse("type \"box\"").is_none());
    }

    #[test]
    fn drawings_land_on_the_screen_and_on_elements() {
        let ink = place(parse("box 10 20 30 40").unwrap().unwrap(), &map(), None, false).unwrap();
        assert_eq!(ink.at, Placed::Rect([120.0, 40.0, 60.0, 80.0]));
        assert_eq!(ink.scale, 2.0);
        assert!(place(parse("circle 2000 5 3").unwrap().unwrap(), &map(), None, false).is_err());
        let el = windive_protocol::AxElement {
            n: Some(7),
            role: "button".into(),
            title: None,
            label: None,
            placeholder: None,
            id: None,
            value: None,
            enabled: None,
            dialog: None,
            x: 100,
            y: 50,
            w: 20,
            h: 10,
        };
        let table = (std::slice::from_ref(&el), [1000, 500]);
        let boxed = place(parse("box #7").unwrap().unwrap(), &map(), Some(table), false).unwrap();
        assert_eq!(boxed.at, Placed::Rect([300.0, 100.0, 40.0, 20.0]));
        let label = place(
            parse(r#"label #7 "Here""#).unwrap().unwrap(),
            &map(),
            Some(table),
            false,
        )
        .unwrap();
        assert_eq!(label.at, Placed::At(340.0, 110.0));
        assert!(place(parse("box #8").unwrap().unwrap(), &map(), Some(table), false).is_err());
        let free = place(parse(r#"answer "Hi""#).unwrap().unwrap(), &map(), None, true).unwrap();
        assert_eq!(free.at, Placed::Free([100.0, 0.0, 2000.0, 1000.0]));
        assert!(place(parse("box 1 1 2 2 color=nope").unwrap().unwrap(), &map(), None, false).is_err());
    }

    #[test]
    fn colors_are_names_or_hex() {
        assert_eq!(color("red"), Some(0xFFFF3B30));
        assert_eq!(color("#112233"), Some(0xFF112233));
        assert_eq!(color("#11223380"), Some(0x80112233));
        assert_eq!(color("chartreuse"), None);
    }
}
