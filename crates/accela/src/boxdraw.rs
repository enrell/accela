//! Characters drawn as geometry instead of with a font, so that lines connect pixel by
//! pixel whatever the font's metrics or the line height (like kitty and Ghostty): box
//! drawing, blocks, sextants, braille and the Powerline separators.

/// Something to paint, in pixels from the cell's top left corner. Everything is clipped to
/// the cell.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rect(Rect),
    /// A filled circle.
    Disc {
        x: f32,
        y: f32,
        r: f32,
    },
    /// A circle's outline, `t` thick.
    Ring {
        x: f32,
        y: f32,
        r: f32,
        t: f32,
    },
    /// A rounded corner joining an arm to the right (or left) with one down (or up).
    Corner {
        right: bool,
        down: bool,
        t: f32,
    },
    Polygon(Vec<(f32, f32)>),
    Line {
        points: Vec<(f32, f32)>,
        t: f32,
    },
}

/// A rectangle relative to the cell origin, with coverage `alpha`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub alpha: f32,
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h, alpha: 1.0 }
}

// Generated from Unicode character names by a script; (up, right, down, left).
// 0 = none, 1 = light, 2 = heavy, 3 = double.
const BOX_ARMS: [(u32, [u8; 4]); 125] = [
    (0x2500, [0, 1, 0, 1]), // ─ light horizontal
    (0x2501, [0, 2, 0, 2]), // ━ heavy horizontal
    (0x2502, [1, 0, 1, 0]), // │ light vertical
    (0x2503, [2, 0, 2, 0]), // ┃ heavy vertical
    (0x2504, [0, 1, 0, 1]), // ┄ light triple dash horizontal
    (0x2505, [0, 2, 0, 2]), // ┅ heavy triple dash horizontal
    (0x2506, [1, 0, 1, 0]), // ┆ light triple dash vertical
    (0x2507, [2, 0, 2, 0]), // ┇ heavy triple dash vertical
    (0x2508, [0, 1, 0, 1]), // ┈ light quadruple dash horizontal
    (0x2509, [0, 2, 0, 2]), // ┉ heavy quadruple dash horizontal
    (0x250A, [1, 0, 1, 0]), // ┊ light quadruple dash vertical
    (0x250B, [2, 0, 2, 0]), // ┋ heavy quadruple dash vertical
    (0x250C, [0, 1, 1, 0]), // ┌ light down and right
    (0x250D, [0, 2, 1, 0]), // ┍ down light and right heavy
    (0x250E, [0, 1, 2, 0]), // ┎ down heavy and right light
    (0x250F, [0, 2, 2, 0]), // ┏ heavy down and right
    (0x2510, [0, 0, 1, 1]), // ┐ light down and left
    (0x2511, [0, 0, 1, 2]), // ┑ down light and left heavy
    (0x2512, [0, 0, 2, 1]), // ┒ down heavy and left light
    (0x2513, [0, 0, 2, 2]), // ┓ heavy down and left
    (0x2514, [1, 1, 0, 0]), // └ light up and right
    (0x2515, [1, 2, 0, 0]), // ┕ up light and right heavy
    (0x2516, [2, 1, 0, 0]), // ┖ up heavy and right light
    (0x2517, [2, 2, 0, 0]), // ┗ heavy up and right
    (0x2518, [1, 0, 0, 1]), // ┘ light up and left
    (0x2519, [1, 0, 0, 2]), // ┙ up light and left heavy
    (0x251A, [2, 0, 0, 1]), // ┚ up heavy and left light
    (0x251B, [2, 0, 0, 2]), // ┛ heavy up and left
    (0x251C, [1, 1, 1, 0]), // ├ light vertical and right
    (0x251D, [1, 2, 1, 0]), // ┝ vertical light and right heavy
    (0x251E, [2, 1, 1, 0]), // ┞ up heavy and right down light
    (0x251F, [1, 1, 2, 0]), // ┟ down heavy and right up light
    (0x2520, [2, 1, 2, 0]), // ┠ vertical heavy and right light
    (0x2521, [2, 2, 1, 0]), // ┡ down light and right up heavy
    (0x2522, [1, 2, 2, 0]), // ┢ up light and right down heavy
    (0x2523, [2, 2, 2, 0]), // ┣ heavy vertical and right
    (0x2524, [1, 0, 1, 1]), // ┤ light vertical and left
    (0x2525, [1, 0, 1, 2]), // ┥ vertical light and left heavy
    (0x2526, [2, 0, 1, 1]), // ┦ up heavy and left down light
    (0x2527, [1, 0, 2, 1]), // ┧ down heavy and left up light
    (0x2528, [2, 0, 2, 1]), // ┨ vertical heavy and left light
    (0x2529, [2, 0, 1, 2]), // ┩ down light and left up heavy
    (0x252A, [1, 0, 2, 2]), // ┪ up light and left down heavy
    (0x252B, [2, 0, 2, 2]), // ┫ heavy vertical and left
    (0x252C, [0, 1, 1, 1]), // ┬ light down and horizontal
    (0x252D, [0, 1, 1, 2]), // ┭ left heavy and right down light
    (0x252E, [0, 2, 1, 1]), // ┮ right heavy and left down light
    (0x252F, [0, 2, 1, 2]), // ┯ down light and horizontal heavy
    (0x2530, [0, 1, 2, 1]), // ┰ down heavy and horizontal light
    (0x2531, [0, 1, 2, 2]), // ┱ right light and left down heavy
    (0x2532, [0, 2, 2, 1]), // ┲ left light and right down heavy
    (0x2533, [0, 2, 2, 2]), // ┳ heavy down and horizontal
    (0x2534, [1, 1, 0, 1]), // ┴ light up and horizontal
    (0x2535, [1, 1, 0, 2]), // ┵ left heavy and right up light
    (0x2536, [1, 2, 0, 1]), // ┶ right heavy and left up light
    (0x2537, [1, 2, 0, 2]), // ┷ up light and horizontal heavy
    (0x2538, [2, 1, 0, 1]), // ┸ up heavy and horizontal light
    (0x2539, [2, 1, 0, 2]), // ┹ right light and left up heavy
    (0x253A, [2, 2, 0, 1]), // ┺ left light and right up heavy
    (0x253B, [2, 2, 0, 2]), // ┻ heavy up and horizontal
    (0x253C, [1, 1, 1, 1]), // ┼ light vertical and horizontal
    (0x253D, [1, 1, 1, 2]), // ┽ left heavy and right vertical light
    (0x253E, [1, 2, 1, 1]), // ┾ right heavy and left vertical light
    (0x253F, [1, 2, 1, 2]), // ┿ vertical light and horizontal heavy
    (0x2540, [2, 1, 1, 1]), // ╀ up heavy and down horizontal light
    (0x2541, [1, 1, 2, 1]), // ╁ down heavy and up horizontal light
    (0x2542, [2, 1, 2, 1]), // ╂ vertical heavy and horizontal light
    (0x2543, [2, 1, 1, 2]), // ╃ left up heavy and right down light
    (0x2544, [2, 2, 1, 1]), // ╄ right up heavy and left down light
    (0x2545, [1, 1, 2, 2]), // ╅ left down heavy and right up light
    (0x2546, [1, 2, 2, 1]), // ╆ right down heavy and left up light
    (0x2547, [2, 2, 1, 2]), // ╇ down light and up horizontal heavy
    (0x2548, [1, 2, 2, 2]), // ╈ up light and down horizontal heavy
    (0x2549, [2, 1, 2, 2]), // ╉ right light and left vertical heavy
    (0x254A, [2, 2, 2, 1]), // ╊ left light and right vertical heavy
    (0x254B, [2, 2, 2, 2]), // ╋ heavy vertical and horizontal
    (0x254C, [0, 1, 0, 1]), // ╌ light double dash horizontal
    (0x254D, [0, 2, 0, 2]), // ╍ heavy double dash horizontal
    (0x254E, [1, 0, 1, 0]), // ╎ light double dash vertical
    (0x254F, [2, 0, 2, 0]), // ╏ heavy double dash vertical
    (0x2550, [0, 3, 0, 3]), // ═ double horizontal
    (0x2551, [3, 0, 3, 0]), // ║ double vertical
    (0x2552, [0, 3, 1, 0]), // ╒ down single and right double
    (0x2553, [0, 1, 3, 0]), // ╓ down double and right single
    (0x2554, [0, 3, 3, 0]), // ╔ double down and right
    (0x2555, [0, 0, 1, 3]), // ╕ down single and left double
    (0x2556, [0, 0, 3, 1]), // ╖ down double and left single
    (0x2557, [0, 0, 3, 3]), // ╗ double down and left
    (0x2558, [1, 3, 0, 0]), // ╘ up single and right double
    (0x2559, [3, 1, 0, 0]), // ╙ up double and right single
    (0x255A, [3, 3, 0, 0]), // ╚ double up and right
    (0x255B, [1, 0, 0, 3]), // ╛ up single and left double
    (0x255C, [3, 0, 0, 1]), // ╜ up double and left single
    (0x255D, [3, 0, 0, 3]), // ╝ double up and left
    (0x255E, [1, 3, 1, 0]), // ╞ vertical single and right double
    (0x255F, [3, 1, 3, 0]), // ╟ vertical double and right single
    (0x2560, [3, 3, 3, 0]), // ╠ double vertical and right
    (0x2561, [1, 0, 1, 3]), // ╡ vertical single and left double
    (0x2562, [3, 0, 3, 1]), // ╢ vertical double and left single
    (0x2563, [3, 0, 3, 3]), // ╣ double vertical and left
    (0x2564, [0, 3, 1, 3]), // ╤ down single and horizontal double
    (0x2565, [0, 1, 3, 1]), // ╥ down double and horizontal single
    (0x2566, [0, 3, 3, 3]), // ╦ double down and horizontal
    (0x2567, [1, 3, 0, 3]), // ╧ up single and horizontal double
    (0x2568, [3, 1, 0, 1]), // ╨ up double and horizontal single
    (0x2569, [3, 3, 0, 3]), // ╩ double up and horizontal
    (0x256A, [1, 3, 1, 3]), // ╪ vertical single and horizontal double
    (0x256B, [3, 1, 3, 1]), // ╫ vertical double and horizontal single
    (0x256C, [3, 3, 3, 3]), // ╬ double vertical and horizontal
    (0x256D, [0, 1, 1, 0]), // ╭ light arc down and right
    (0x256E, [0, 0, 1, 1]), // ╮ light arc down and left
    (0x256F, [1, 0, 0, 1]), // ╯ light arc up and left
    (0x2570, [1, 1, 0, 0]), // ╰ light arc up and right
    (0x2574, [0, 0, 0, 1]), // ╴ light left
    (0x2575, [1, 0, 0, 0]), // ╵ light up
    (0x2576, [0, 1, 0, 0]), // ╶ light right
    (0x2577, [0, 0, 1, 0]), // ╷ light down
    (0x2578, [0, 0, 0, 2]), // ╸ heavy left
    (0x2579, [2, 0, 0, 0]), // ╹ heavy up
    (0x257A, [0, 2, 0, 0]), // ╺ heavy right
    (0x257B, [0, 0, 2, 0]), // ╻ heavy down
    (0x257C, [0, 2, 0, 1]), // ╼ light left and heavy right
    (0x257D, [1, 0, 2, 0]), // ╽ light up and heavy down
    (0x257E, [0, 1, 0, 2]), // ╾ heavy left and light right
    (0x257F, [2, 0, 1, 0]), // ╿ heavy up and light down
];

fn arms(c: char) -> Option<[u8; 4]> {
    let cp = c as u32;
    BOX_ARMS.binary_search_by_key(&cp, |(k, _)| *k).ok().map(|i| BOX_ARMS[i].1)
}

/// Whether `c` is drawn by [`shapes`] instead of the font.
pub fn is_builtin(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259F | 0x2800..=0x28FF | 0xE0B0..=0xE0BF | 0x1FB00..=0x1FB3B)
}

/// Thickness of a light line.
fn light(cw: f32, ch: f32) -> f32 {
    (cw.min(ch) / 9.0).round().max(1.0)
}

/// What to paint for `c` in a `cw`×`ch` cell; empty if the font should draw it.
pub fn shapes(c: char, cw: f32, ch: f32) -> Vec<Shape> {
    let t = light(cw, ch);
    let line = |points: &[(f32, f32)]| vec![Shape::Line { points: points.to_vec(), t }];
    let polygon = |points: &[(f32, f32)]| vec![Shape::Polygon(points.to_vec())];
    match c as u32 {
        0x256D => vec![Shape::Corner { right: true, down: true, t }],
        0x256E => vec![Shape::Corner { right: false, down: true, t }],
        0x256F => vec![Shape::Corner { right: false, down: false, t }],
        0x2570 => vec![Shape::Corner { right: true, down: false, t }],
        0x2571 => line(&[(0.0, ch), (cw, 0.0)]),
        0x2572 => line(&[(0.0, 0.0), (cw, ch)]),
        0x2573 => [line(&[(0.0, ch), (cw, 0.0)]), line(&[(0.0, 0.0), (cw, ch)])].concat(),
        cp @ 0x2800..=0x28FF => braille(cp - 0x2800, cw, ch),
        cp @ 0x1FB00..=0x1FB3B => {
            // The code points skip the two patterns that already existed as half blocks.
            let n = cp - 0x1FB00;
            sextant(n + 1 + (n >= 20) as u32 + (n >= 40) as u32, cw, ch)
        }
        // Powerline: solid separators and their outlines.
        0xE0B0 => polygon(&[(0.0, 0.0), (cw, ch / 2.0), (0.0, ch)]),
        0xE0B1 => line(&[(0.0, 0.0), (cw - t, ch / 2.0), (0.0, ch)]),
        0xE0B2 => polygon(&[(cw, 0.0), (0.0, ch / 2.0), (cw, ch)]),
        0xE0B3 => line(&[(cw, 0.0), (t, ch / 2.0), (cw, ch)]),
        0xE0B4 => vec![Shape::Disc { x: cw - ch / 2.0, y: ch / 2.0, r: ch / 2.0 }],
        0xE0B5 => vec![Shape::Ring { x: cw - ch / 2.0, y: ch / 2.0, r: ch / 2.0, t }],
        0xE0B6 => vec![Shape::Disc { x: ch / 2.0, y: ch / 2.0, r: ch / 2.0 }],
        0xE0B7 => vec![Shape::Ring { x: ch / 2.0, y: ch / 2.0, r: ch / 2.0, t }],
        0xE0B8 => polygon(&[(0.0, 0.0), (cw, ch), (0.0, ch)]),
        0xE0B9 | 0xE0BF => line(&[(0.0, 0.0), (cw, ch)]),
        0xE0BA => polygon(&[(cw, 0.0), (cw, ch), (0.0, ch)]),
        0xE0BB | 0xE0BD => line(&[(0.0, ch), (cw, 0.0)]),
        0xE0BC => polygon(&[(0.0, 0.0), (cw, 0.0), (0.0, ch)]),
        0xE0BE => polygon(&[(0.0, 0.0), (cw, 0.0), (cw, ch)]),
        _ => rects(c, cw, ch).unwrap_or_default().into_iter().map(Shape::Rect).collect(),
    }
}

/// Dots 1-8 of a braille cell, as two columns of four.
fn braille(bits: u32, cw: f32, ch: f32) -> Vec<Shape> {
    const PLACES: [(f32, f32); 8] =
        [(0.0, 0.0), (0.0, 1.0), (0.0, 2.0), (1.0, 0.0), (1.0, 1.0), (1.0, 2.0), (0.0, 3.0), (1.0, 3.0)];
    let r = (cw / 2.0).min(ch / 4.0) * 0.34;
    let dots = PLACES.iter().enumerate().filter(|(i, _)| bits >> i & 1 == 1);
    dots.map(|(_, (x, y))| Shape::Disc { x: (x + 0.5) * cw / 2.0, y: (y + 0.5) * ch / 4.0, r }).collect()
}

/// A 2×3 mosaic, bits in reading order.
fn sextant(bits: u32, cw: f32, ch: f32) -> Vec<Shape> {
    let (hw, third) = ((cw / 2.0).round(), ch / 3.0);
    let edge = |i: u32| if i == 3 { ch } else { (third * i as f32).round() };
    let cells = (0..6).filter(|i| bits >> i & 1 == 1);
    cells
        .map(|i| {
            let (x, w) = if i % 2 == 0 { (0.0, hw) } else { (hw, cw - hw) };
            Shape::Rect(rect(x, edge(i / 2), w, edge(i / 2 + 1) - edge(i / 2)))
        })
        .collect()
}

/// How many dashes a dashed line has per cell.
fn dashes(cp: u32) -> Option<u32> {
    match cp {
        0x2504..=0x2507 => Some(3),
        0x2508..=0x250B => Some(4),
        0x254C..=0x254F => Some(2),
        _ => None,
    }
}

/// Cut a line that crosses the cell into `n` dashes.
fn dashed(r: Rect, n: u32, cw: f32, ch: f32) -> Vec<Rect> {
    let horizontal = r.w > r.h;
    let step = if horizontal { cw } else { ch } / n as f32;
    let len = (step * 0.6).max(1.0);
    (0..n)
        .map(|i| {
            let at = step * i as f32 + (step - len) / 2.0;
            if horizontal { rect(at, r.y, len, r.h) } else { rect(r.x, at, r.w, len) }
        })
        .collect()
}

/// Rectangles for `c`, for the characters made only of those.
fn rects(c: char, cw: f32, ch: f32) -> Option<Vec<Rect>> {
    let cp = c as u32;
    if let Some(a) = arms(c) {
        let v = lines(a, cw, ch);
        return Some(match (dashes(cp), v.first()) {
            (Some(n), Some(r)) => {
                // Both halves of the line are the same stroke: rebuild it whole.
                let whole = if a[1] > 0 { rect(0.0, r.y, cw, r.h) } else { rect(r.x, 0.0, r.w, ch) };
                dashed(whole, n, cw, ch)
            }
            _ => v,
        });
    }
    let (w8, h8) = (cw / 8.0, ch / 8.0);
    let q = |ul: bool, ur: bool, ll: bool, lr: bool| {
        let (hw, hh) = (cw / 2.0, ch / 2.0);
        let mut v = Vec::new();
        if ul {
            v.push(rect(0.0, 0.0, hw, hh));
        }
        if ur {
            v.push(rect(hw, 0.0, cw - hw, hh));
        }
        if ll {
            v.push(rect(0.0, hh, hw, ch - hh));
        }
        if lr {
            v.push(rect(hw, hh, cw - hw, ch - hh));
        }
        v
    };
    let shade = |alpha| vec![Rect { alpha, ..rect(0.0, 0.0, cw, ch) }];
    Some(match cp {
        0x2580 => vec![rect(0.0, 0.0, cw, ch / 2.0)],
        0x2581..=0x2588 => {
            let h = h8 * (cp - 0x2580) as f32;
            vec![rect(0.0, ch - h, cw, h)]
        }
        0x2589..=0x258F => vec![rect(0.0, 0.0, w8 * (8 - (cp - 0x2588)) as f32, ch)],
        0x2590 => vec![rect(cw / 2.0, 0.0, cw - cw / 2.0, ch)],
        0x2591 => shade(0.25),
        0x2592 => shade(0.5),
        0x2593 => shade(0.75),
        0x2594 => vec![rect(0.0, 0.0, cw, h8)],
        0x2595 => vec![rect(cw - w8, 0.0, w8, ch)],
        0x2596 => q(false, false, true, false),
        0x2597 => q(false, false, false, true),
        0x2598 => q(true, false, false, false),
        0x2599 => q(true, false, true, true),
        0x259A => q(true, false, false, true),
        0x259B => q(true, true, true, false),
        0x259C => q(true, true, false, true),
        0x259D => q(false, true, false, false),
        0x259E => q(false, true, true, false),
        0x259F => q(false, true, true, true),
        _ => return None,
    })
}

fn lines([up, right, down, left]: [u8; 4], cw: f32, ch: f32) -> Vec<Rect> {
    let light = light(cw, ch);
    let thick = |w: u8| match w {
        1 => light,
        2 => light * 2.0,
        3 => light * 3.0, // double: two light strokes with a light-sized gap
        _ => 0.0,
    };
    let cx = (cw / 2.0).floor();
    let cy = (ch / 2.0).floor();
    // How far horizontal arms reach into the center so corners close (and vice versa).
    let vmax = thick(up).max(thick(down));
    let hmax = thick(left).max(thick(right));
    let mut out = Vec::with_capacity(8);

    // A stroke of weight `w` centred on `c` across the given span: one rect, or two for double.
    let mut stroke = |w: u8, horizontal: bool, from: f32, to: f32| {
        let t = thick(w);
        let (center, len) = if horizontal { (cy, to - from) } else { (cx, to - from) };
        let parts: &[(f32, f32)] = if w == 3 {
            &[(center - t / 2.0, light), (center + t / 2.0 - light, light)]
        } else {
            &[(center - (t / 2.0).floor(), t)]
        };
        for &(start, size) in parts {
            out.push(if horizontal { rect(from, start, len, size) } else { rect(start, from, size, len) });
        }
    };
    if left > 0 {
        stroke(left, true, 0.0, cx + (vmax / 2.0).ceil().max(thick(left) / 2.0));
    }
    if right > 0 {
        stroke(right, true, cx - (vmax / 2.0).floor().max(thick(right) / 2.0), cw);
    }
    if up > 0 {
        stroke(up, false, 0.0, cy + (hmax / 2.0).ceil().max(thick(up) / 2.0));
    }
    if down > 0 {
        stroke(down, false, cy - (hmax / 2.0).floor().max(thick(down) / 2.0), ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CW: f32 = 9.0;
    const CH: f32 = 19.0;

    fn covers(rs: &[Rect], x: f32, y: f32) -> bool {
        rs.iter().any(|r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h)
    }

    #[test]
    fn table_is_sorted_and_complete() {
        assert!(BOX_ARMS.windows(2).all(|w| w[0].0 < w[1].0));
        // Everything in U+2500..U+257F except the three diagonals.
        assert_eq!(BOX_ARMS.len(), 128 - 3);
    }

    #[test]
    fn everything_builtin_is_drawn() {
        for cp in (0x2500..=0x259F).chain(0x2801..=0x28FF).chain(0xE0B0..=0xE0BF).chain(0x1FB00..=0x1FB3B) {
            let c = char::from_u32(cp).unwrap();
            assert!(is_builtin(c), "{cp:x}");
            assert!(!shapes(c, CW, CH).is_empty(), "{cp:x} draws nothing");
        }
        assert!(shapes('\u{2800}', CW, CH).is_empty(), "blank braille is blank");
        for c in ['a', ' ', '\u{e0a0}', '✔'] {
            assert!(!is_builtin(c) && shapes(c, CW, CH).is_empty(), "{c}");
        }
    }

    #[test]
    fn braille_dots_are_where_unicode_puts_them() {
        let centers = |c| -> Vec<(bool, i32)> {
            let place = |s: &Shape| match s {
                Shape::Disc { x, y, .. } => (*x > CW / 2.0, (y / CH * 4.0) as i32),
                _ => unreachable!(),
            };
            shapes(c, CW, CH).iter().map(place).collect()
        };
        assert_eq!(centers('⠁'), [(false, 0)]);
        assert_eq!(centers('⠈'), [(true, 0)]);
        assert_eq!(centers('⡀'), [(false, 3)]);
        assert_eq!(centers('⢀'), [(true, 3)]);
        assert_eq!(centers('⣿').len(), 8);
    }

    #[test]
    fn sextants_match_their_names() {
        let cells = |c: char| -> Vec<(bool, u32)> {
            let place = |s: &Shape| match s {
                Shape::Rect(r) => (r.x > 0.0, (r.y / CH * 3.0).round() as u32),
                _ => unreachable!(),
            };
            shapes(c, CW, CH).iter().map(place).collect()
        };
        assert_eq!(cells('\u{1FB00}'), [(false, 0)], "sextant-1");
        assert_eq!(cells('\u{1FB14}'), [(true, 0), (false, 1), (false, 2)], "sextant-235");
        assert_eq!(cells('\u{1FB3B}').len(), 5, "sextant-23456");
    }

    #[test]
    fn dashed_lines_have_gaps() {
        assert_eq!(rects('╌', CW, CH).unwrap().len(), 2);
        assert_eq!(rects('┆', CW, CH).unwrap().len(), 3);
        let r = rects('┈', CW, CH).unwrap();
        assert_eq!(r.len(), 4);
        assert!(r.windows(2).all(|w| w[0].x + w[0].w < w[1].x), "{r:?}");
    }

    #[test]
    fn horizontal_line_spans_cell_width_only() {
        let r = rects('─', CW, CH).unwrap();
        assert!(covers(&r, 0.0, (CH / 2.0).floor()) && covers(&r, CW - 0.5, (CH / 2.0).floor()));
        assert!(!covers(&r, 4.0, 0.0) && !covers(&r, 4.0, CH - 1.0));
    }

    #[test]
    fn cross_reaches_all_four_edges() {
        let r = rects('┼', CW, CH).unwrap();
        let (cx, cy) = ((CW / 2.0).floor(), (CH / 2.0).floor());
        for (x, y) in [(0.0, cy), (CW - 0.5, cy), (cx, 0.0), (cx, CH - 0.5)] {
            assert!(covers(&r, x, y), "({x},{y})");
        }
    }

    #[test]
    fn corners_close_without_gaps() {
        let r = rects('┌', CW, CH).unwrap();
        let (cx, cy) = ((CW / 2.0).floor(), (CH / 2.0).floor());
        assert!(covers(&r, cx, cy));
        assert!(!covers(&r, 0.0, cy) && !covers(&r, cx, 0.0));
    }

    #[test]
    fn heavy_is_thicker_and_double_has_two_strokes() {
        let light = rects('─', CW, CH).unwrap()[0].h;
        let heavy = rects('━', CW, CH).unwrap()[0].h;
        assert!(heavy > light);
        // Double: each arm is two parallel strokes, i.e. two distinct rows of pixels.
        let mut ys: Vec<i32> = rects('═', CW, CH).unwrap().iter().map(|r| r.y as i32).collect();
        ys.dedup();
        ys.sort();
        ys.dedup();
        assert_eq!(ys.len(), 2);
    }

    #[test]
    fn blocks_and_shades() {
        assert_eq!(rects('█', CW, CH).unwrap(), [rect(0.0, 0.0, CW, CH)]);
        assert_eq!(rects('▄', CW, CH).unwrap(), [rect(0.0, CH / 2.0, CW, CH / 2.0)]);
        assert_eq!(rects('▌', CW, CH).unwrap(), [rect(0.0, 0.0, CW / 2.0, CH)]);
        assert_eq!(rects('▒', CW, CH).unwrap()[0].alpha, 0.5);
        assert_eq!(rects('▚', CW, CH).unwrap().len(), 2);
        assert!(rects('a', CW, CH).is_none());
    }
}
