//! Drawing primitives on top of `Canvas::fill` (spans only - cheap on the ST7789).

use crate::canvas::Canvas;

pub fn hline<C: Canvas>(c: &mut C, x: i32, y: i32, w: i32, col: u16) {
    c.fill(x, y, w, 1, col);
}

pub fn vline<C: Canvas>(c: &mut C, x: i32, y: i32, h: i32, col: u16) {
    c.fill(x, y, 1, h, col);
}

/// Straight line; drawn as horizontal or vertical runs (few window setups).
pub fn line<C: Canvas>(c: &mut C, x0: i32, y0: i32, x1: i32, y1: i32, col: u16) {
    let (dx, dy) = ((x1 - x0).abs(), (y1 - y0).abs());
    if dx >= dy {
        let (x0, y0, x1, y1) = if x0 <= x1 { (x0, y0, x1, y1) } else { (x1, y1, x0, y0) };
        let mut run_x = x0;
        let mut run_y = y0;
        for x in x0..=x1 {
            let y = if dx == 0 { y0 } else { y0 + ((y1 - y0) * (x - x0) * 2 + dx * (y1 - y0).signum()) / (2 * dx) };
            if y != run_y {
                hline(c, run_x, run_y, x - run_x, col);
                run_x = x;
                run_y = y;
            }
        }
        hline(c, run_x, run_y, x1 - run_x + 1, col);
    } else {
        let (x0, y0, x1, y1) = if y0 <= y1 { (x0, y0, x1, y1) } else { (x1, y1, x0, y0) };
        let mut run_y = y0;
        let mut run_x = x0;
        for y in y0..=y1 {
            let x = x0 + ((x1 - x0) * (y - y0) * 2 + dy * (x1 - x0).signum()) / (2 * dy);
            if x != run_x {
                vline(c, run_x, run_y, y - run_y, col);
                run_y = y;
                run_x = x;
            }
        }
        vline(c, run_x, run_y, y1 - run_y + 1, col);
    }
}

/// Closed polyline through `pts`.
pub fn polyline<C: Canvas>(c: &mut C, pts: &[(i32, i32)], col: u16) {
    for k in 0..pts.len() {
        let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
        line(c, a.0, a.1, b.0, b.1, col);
    }
}

/// Fills a convex polygon by scanlines.
pub fn fill_convex<C: Canvas>(c: &mut C, pts: &[(i32, i32)], col: u16) {
    let ymin = pts.iter().map(|p| p.1).min().unwrap_or(0);
    let ymax = pts.iter().map(|p| p.1).max().unwrap_or(0);
    for y in ymin..=ymax {
        let (mut lo, mut hi) = (i32::MAX, i32::MIN);
        for k in 0..pts.len() {
            let (a, b) = (pts[k], pts[(k + 1) % pts.len()]);
            if (a.1 <= y && y <= b.1) || (b.1 <= y && y <= a.1) {
                let x = if a.1 == b.1 {
                    lo = lo.min(a.0.min(b.0));
                    hi = hi.max(a.0.max(b.0));
                    continue;
                } else {
                    a.0 + (b.0 - a.0) * (y - a.1) / (b.1 - a.1)
                };
                lo = lo.min(x);
                hi = hi.max(x);
            }
        }
        if lo <= hi {
            hline(c, lo, y, hi - lo + 1, col);
        }
    }
}

/// Frame with the top-right and bottom-left corners cut off by `cut` pixels, as in the
/// neon drafts. `glow` adds a dimmer line outside for the neon effect.
pub fn chamfer_frame<C: Canvas>(c: &mut C, x: i32, y: i32, w: i32, h: i32, cut: i32, col: u16, glow: Option<u16>) {
    let pts = |o: i32| {
        [
            (x - o, y - o),
            (x + w - 1 - cut + o / 2, y - o),
            (x + w - 1 + o, y + cut - o / 2),
            (x + w - 1 + o, y + h - 1 + o),
            (x + cut - o / 2, y + h - 1 + o),
            (x - o, y + h - 1 - cut + o / 2),
        ]
    };
    if let Some(g) = glow {
        polyline(c, &pts(1), g);
    }
    polyline(c, &pts(0), col);
}

/// Filled rectangle with rounded corners of radius `r`.
pub fn fill_round<C: Canvas>(c: &mut C, x: i32, y: i32, w: i32, h: i32, r: i32, col: u16) {
    let r = r.min(w / 2).min(h / 2);
    for row in 0..h {
        let inset = round_inset(row, h, r);
        hline(c, x + inset, y + row, w - 2 * inset, col);
    }
}

/// Left inset of row `row` of a `h` high rectangle with corner radius `r`.
fn round_inset(row: i32, h: i32, r: i32) -> i32 {
    let dy = if row < r { r - row } else if row >= h - r { row - (h - r - 1) } else { 0 };
    if dy == 0 { 0 } else { r - isqrt(r * r - (dy - 1) * (dy - 1)) }
}

/// Rounded rectangle outline (1 px), only the contour is drawn: the inside is left as it
/// is. (Filling the whole area in the frame colour and then the inside again took two
/// slow passes and showed as diagonal tearing for a frame.)
pub fn round_outline<C: Canvas>(c: &mut C, x: i32, y: i32, w: i32, h: i32, r: i32, col: u16) {
    let r = r.min(w / 2).min(h / 2);
    if h < 2 {
        return;
    }
    let top = round_inset(0, h, r);
    hline(c, x + top, y, w - 2 * top, col);
    hline(c, x + top, y + h - 1, w - 2 * top, col);
    for row in 1..h - 1 {
        let a = round_inset(row, h, r);
        // join to the neighbour row towards the nearer edge, so the curve has no gaps
        let nb = if row < h / 2 { round_inset(row - 1, h, r) } else { round_inset(row + 1, h, r) };
        let len = (nb - a).max(1);
        hline(c, x + a, y + row, len, col);
        hline(c, x + w - a - len, y + row, len, col);
    }
}

/// Filled circle.
pub fn fill_circle<C: Canvas>(c: &mut C, cx: i32, cy: i32, r: i32, col: u16) {
    for dy in -r..=r {
        let dx = isqrt(r * r - dy * dy);
        hline(c, cx - dx, cy + dy, 2 * dx + 1, col);
    }
}

/// Ring of thickness `t`.
pub fn ring<C: Canvas>(c: &mut C, cx: i32, cy: i32, r: i32, t: i32, col: u16, bg: u16) {
    fill_circle(c, cx, cy, r, col);
    fill_circle(c, cx, cy, r - t, bg);
}

/// Power symbol (IEC 5009): open ring with a bar.
pub fn icon_power<C: Canvas>(c: &mut C, cx: i32, cy: i32, r: i32, col: u16, bg: u16) {
    ring(c, cx, cy, r, 2, col, bg);
    c.fill(cx - r / 2, cy - r - 1, r + 1, r / 2 + 2, bg); // gap at the top
    c.fill(cx - 1, cy - r - 1, 3, r + 1, col); // bar
}

/// Lightning bolt within a `s`-pixel box.
pub fn icon_bolt<C: Canvas>(c: &mut C, x: i32, y: i32, s: i32, col: u16) {
    fill_convex(c, &[(x + s * 6 / 10, y), (x + s / 5, y + s * 6 / 10), (x + s / 2, y + s * 6 / 10)], col);
    fill_convex(c, &[(x + s / 2, y + s * 4 / 10), (x + s * 8 / 10, y + s * 4 / 10), (x + s * 4 / 10, y + s)], col);
    fill_convex(c, &[(x + s * 6 / 10, y), (x + s * 3 / 10, y + s * 6 / 10), (x + s * 8 / 10, y + s * 4 / 10)], col);
}

/// Shield outline of width `w`, optionally with a check mark.
pub fn icon_shield<C: Canvas>(c: &mut C, x: i32, y: i32, w: i32, col: u16, check: bool) {
    let h = w * 6 / 5;
    let pts = [(x, y + h / 6), (x + w / 2, y), (x + w, y + h / 6), (x + w, y + h / 2), (x + w / 2, y + h), (x, y + h / 2)];
    polyline(c, &pts, col);
    let inner = [(x + 1, y + h / 6 + 1), (x + w / 2, y + 1), (x + w - 1, y + h / 6 + 1), (x + w - 1, y + h / 2), (x + w / 2, y + h - 1), (x + 1, y + h / 2)];
    polyline(c, &inner, col);
    if check {
        line(c, x + w / 4, y + h / 2, x + w / 2 - 1, y + h * 2 / 3, col);
        line(c, x + w / 4, y + h / 2 + 1, x + w / 2 - 1, y + h * 2 / 3 + 1, col);
        line(c, x + w / 2 - 1, y + h * 2 / 3, x + w * 3 / 4 + 1, y + h / 3, col);
        line(c, x + w / 2 - 1, y + h * 2 / 3 + 1, x + w * 3 / 4 + 1, y + h / 3 + 1, col);
    } else {
        c.fill(x + w / 2 - 1, y + h / 4 + 1, 3, h / 3, col); // "!"
        c.fill(x + w / 2 - 1, y + h * 2 / 3, 3, 3, col);
    }
}

/// Small down-pointing triangle (dropdown marker).
pub fn icon_dropdown<C: Canvas>(c: &mut C, x: i32, y: i32, s: i32, col: u16) {
    fill_convex(c, &[(x, y), (x + s, y), (x + s / 2, y + s * 2 / 3)], col);
}

/// Gear: ring with teeth.
pub fn icon_gear<C: Canvas>(c: &mut C, cx: i32, cy: i32, r: i32, col: u16, bg: u16) {
    // 8 teeth as small squares on the circle
    const DIRS: [(i32, i32); 8] = [(10, 0), (7, 7), (0, 10), (-7, 7), (-10, 0), (-7, -7), (0, -10), (7, -7)];
    for (dx, dy) in DIRS {
        let (tx, ty) = (cx + dx * r / 10, cy + dy * r / 10);
        c.fill(tx - 1, ty - 1, 3, 3, col);
    }
    ring(c, cx, cy, r * 8 / 10, (r / 3).max(2), col, bg);
}

pub fn isqrt(v: i32) -> i32 {
    if v <= 0 {
        return 0;
    }
    let mut x = v;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + v / x) / 2;
    }
    x
}
