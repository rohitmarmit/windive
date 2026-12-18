//! Cheap change detection for live screen frames, as the Mac app's
//! FrameGate: a dense 256 x 160 luma grid per frame (one point every ~5 px of
//! a 1280 px frame). A frame counts as changed when any point moves by more
//! than the threshold; the gate returns where, in frame pixels, so the brain
//! can tell a click's reaction from a clock ticking (`changed_rect`). Pure.
//!
//! A live client sends a frame only when the gate says it changed, plus a
//! heartbeat (`[]`: same picture) now and then, so the brain sees an action's
//! effect within one capture tick instead of at the next fixed interval.

pub const COLS: usize = 256;
pub const ROWS: usize = 160;
/// Luma steps a point must move to count (out of 255).
pub const THRESHOLD: u8 = 6;

/// Sample a luma grid from 32-bit BGRA pixels, `stride` bytes a row. Points
/// sit at cell centres. Short input yields what it can (zeros elsewhere).
pub fn grid(bgra: &[u8], width: u32, height: u32, stride: usize) -> Vec<u8> {
    let mut out = vec![0u8; COLS * ROWS];
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 {
        return out;
    }
    let xs: Vec<usize> = (0..COLS).map(|c| ((c * w + w / 2) / COLS).min(w - 1) * 4).collect();
    for r in 0..ROWS {
        let row = ((r * h + h / 2) / ROWS).min(h - 1) * stride;
        for (c, x) in xs.iter().enumerate() {
            if let Some(p) = bgra.get(row + x..row + x + 3) {
                out[r * COLS + c] = ((p[0] as u32 * 29 + p[1] as u32 * 150 + p[2] as u32 * 77) >> 8) as u8;
            }
        }
    }
    out
}

#[derive(Debug, Default)]
pub struct Gate {
    last: Option<(Vec<u8>, [u32; 2])>,
}

impl Gate {
    /// Feed a frame's grid. None: unchanged. Some(`[x, y, w, h]`): where it
    /// changed, in a `width` x `height` frame; the first frame, or one of
    /// another size, is changed everywhere. The baseline moves only on a
    /// reported change, so small updates add up instead of slipping by.
    pub fn feed(&mut self, grid: &[u8], width: u32, height: u32) -> Option<[i64; 4]> {
        let whole = [0, 0, width as i64, height as i64];
        let Some((prev, size)) = &self.last else {
            self.last = Some((grid.to_vec(), [width, height]));
            return Some(whole);
        };
        if *size != [width, height] || prev.len() != grid.len() {
            self.last = Some((grid.to_vec(), [width, height]));
            return Some(whole);
        }
        let (mut c0, mut r0, mut c1, mut r1) = (usize::MAX, usize::MAX, 0usize, 0usize);
        let mut any = false;
        for (i, (a, b)) in grid.iter().zip(prev).enumerate() {
            if a.abs_diff(*b) > THRESHOLD {
                let (r, c) = (i / COLS, i % COLS);
                c0 = c0.min(c);
                c1 = c1.max(c);
                r0 = r0.min(r);
                r1 = r1.max(r);
                any = true;
            }
        }
        if !any {
            return None;
        }
        self.last = Some((grid.to_vec(), [width, height]));
        let cw = width as f64 / COLS as f64;
        let rh = height as f64 / ROWS as f64;
        let x = (c0 as f64 * cw) as i64;
        let y = (r0 as f64 * rh) as i64;
        Some([
            x,
            y,
            ((c1 + 1) as f64 * cw) as i64 - x,
            ((r1 + 1) as f64 * rh) as i64 - y,
        ])
    }

    /// Forget the baseline: the next frame counts as changed everywhere.
    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let l = f(x, y);
                v.extend_from_slice(&[l, l, l, 255]);
            }
        }
        v
    }

    #[test]
    fn the_first_frame_is_changed_everywhere_and_a_repeat_is_not() {
        let mut g = Gate::default();
        let img = image(1280, 800, |_, _| 40);
        let grid = grid(&img, 1280, 800, 1280 * 4);
        assert_eq!(g.feed(&grid, 1280, 800), Some([0, 0, 1280, 800]));
        assert_eq!(g.feed(&grid, 1280, 800), None);
    }

    #[test]
    fn a_few_typed_characters_are_found_where_they_are() {
        let mut g = Gate::default();
        let before = image(1280, 800, |_, _| 240);
        // A word typed at (600..640, 400..412): dark text on white.
        let after = image(1280, 800, |x, y| {
            if (600..640).contains(&x) && (400..412).contains(&y) {
                20
            } else {
                240
            }
        });
        g.feed(&grid(&before, 1280, 800, 1280 * 4), 1280, 800);
        let [x, y, w, h] = g.feed(&grid(&after, 1280, 800, 1280 * 4), 1280, 800).expect("changed");
        // The grid samples every 5 px: the rect is the text to within a cell.
        assert!((595..=600).contains(&x) && (640..=645).contains(&(x + w)), "{x} {w}");
        assert!((395..=402).contains(&y) && (408..=417).contains(&(y + h)), "{y} {h}");
    }

    #[test]
    fn noise_under_the_threshold_is_not_a_change() {
        let mut g = Gate::default();
        g.feed(&grid(&image(640, 400, |_, _| 100), 640, 400, 640 * 4), 640, 400);
        let jitter = image(640, 400, |x, y| 100 + ((x + y) % 2) as u8 * THRESHOLD);
        assert_eq!(g.feed(&grid(&jitter, 640, 400, 640 * 4), 640, 400), None);
    }

    #[test]
    fn small_changes_add_up_against_the_last_reported_frame() {
        // Each step moves 4 luma (under the threshold); the third is 12 from
        // the baseline and counts.
        let mut g = Gate::default();
        for (i, l) in [100u8, 104, 108, 112].into_iter().enumerate() {
            let got = g.feed(&grid(&image(320, 200, |_, _| l), 320, 200, 320 * 4), 320, 200);
            assert_eq!(got.is_some(), i == 0 || i == 2, "step {i}");
        }
    }

    #[test]
    fn a_new_size_resets_and_padded_rows_are_read_by_stride() {
        let mut g = Gate::default();
        g.feed(&grid(&image(320, 200, |_, _| 50), 320, 200, 320 * 4), 320, 200);
        assert_eq!(
            g.feed(&grid(&image(300, 200, |_, _| 50), 300, 200, 300 * 4), 300, 200),
            Some([0, 0, 300, 200])
        );
        // The same picture with 16 bytes of padding a row reads the same.
        let plain = image(300, 200, |x, _| (x % 256) as u8);
        let mut padded = Vec::new();
        for row in plain.chunks(300 * 4) {
            padded.extend_from_slice(row);
            padded.extend_from_slice(&[0; 16]);
        }
        assert_eq!(grid(&plain, 300, 200, 300 * 4), grid(&padded, 300, 200, 300 * 4 + 16));
        g.reset();
        assert!(g.feed(&grid(&plain, 300, 200, 1200), 300, 200).is_some());
    }
}
