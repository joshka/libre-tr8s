//! The two displays: the 16 x 2 character LCD and the four-digit tempo display.
use crate::engine::Frame;
use crate::theme::Ui;
use rune::{Color, El, Shape, canvas_with, el};

/// 5 x 7 character shapes from space to ~, a byte per column with the top dot in bit 0. The LCD
/// controller has its own font chip, which no dump includes, so these stand in for it.
const FONT: [[u8; 5]; 95] = [
    [0, 0, 0, 0, 0], [0, 0, 0x5f, 0, 0], [0, 7, 0, 7, 0], [0x14, 0x7f, 0x14, 0x7f, 0x14],
    [0x24, 0x2a, 0x7f, 0x2a, 0x12], [0x23, 0x13, 8, 0x64, 0x62], [0x36, 0x49, 0x55, 0x22, 0x50], [0, 5, 3, 0, 0],
    [0, 0x1c, 0x22, 0x41, 0], [0, 0x41, 0x22, 0x1c, 0], [0x14, 8, 0x3e, 8, 0x14], [8, 8, 0x3e, 8, 8],
    [0, 0x50, 0x30, 0, 0], [8, 8, 8, 8, 8], [0, 0x60, 0x60, 0, 0], [0x20, 0x10, 8, 4, 2],
    [0x3e, 0x51, 0x49, 0x45, 0x3e], [0, 0x42, 0x7f, 0x40, 0], [0x42, 0x61, 0x51, 0x49, 0x46], [0x21, 0x41, 0x45, 0x4b, 0x31],
    [0x18, 0x14, 0x12, 0x7f, 0x10], [0x27, 0x45, 0x45, 0x45, 0x39], [0x3c, 0x4a, 0x49, 0x49, 0x30], [1, 0x71, 9, 5, 3],
    [0x36, 0x49, 0x49, 0x49, 0x36], [6, 0x49, 0x49, 0x29, 0x1e], [0, 0x36, 0x36, 0, 0], [0, 0x56, 0x36, 0, 0],
    [8, 0x14, 0x22, 0x41, 0], [0x14, 0x14, 0x14, 0x14, 0x14], [0, 0x41, 0x22, 0x14, 8], [2, 1, 0x51, 9, 6],
    [0x32, 0x49, 0x79, 0x41, 0x3e], [0x7e, 0x11, 0x11, 0x11, 0x7e], [0x7f, 0x49, 0x49, 0x49, 0x36], [0x3e, 0x41, 0x41, 0x41, 0x22],
    [0x7f, 0x41, 0x41, 0x22, 0x1c], [0x7f, 0x49, 0x49, 0x49, 0x41], [0x7f, 9, 9, 9, 1], [0x3e, 0x41, 0x49, 0x49, 0x7a],
    [0x7f, 8, 8, 8, 0x7f], [0, 0x41, 0x7f, 0x41, 0], [0x20, 0x40, 0x41, 0x3f, 1], [0x7f, 8, 0x14, 0x22, 0x41],
    [0x7f, 0x40, 0x40, 0x40, 0x40], [0x7f, 2, 0x0c, 2, 0x7f], [0x7f, 4, 8, 0x10, 0x7f], [0x3e, 0x41, 0x41, 0x41, 0x3e],
    [0x7f, 9, 9, 9, 6], [0x3e, 0x41, 0x51, 0x21, 0x5e], [0x7f, 9, 0x19, 0x29, 0x46], [0x46, 0x49, 0x49, 0x49, 0x31],
    [1, 1, 0x7f, 1, 1], [0x3f, 0x40, 0x40, 0x40, 0x3f], [0x1f, 0x20, 0x40, 0x20, 0x1f], [0x3f, 0x40, 0x38, 0x40, 0x3f],
    [0x63, 0x14, 8, 0x14, 0x63], [7, 8, 0x70, 8, 7], [0x61, 0x51, 0x49, 0x45, 0x43], [0, 0x7f, 0x41, 0x41, 0],
    [2, 4, 8, 0x10, 0x20], [0, 0x41, 0x41, 0x7f, 0], [4, 2, 1, 2, 4], [0x40, 0x40, 0x40, 0x40, 0x40],
    [0, 1, 2, 4, 0], [0x20, 0x54, 0x54, 0x54, 0x78], [0x7f, 0x48, 0x44, 0x44, 0x38], [0x38, 0x44, 0x44, 0x44, 0x20],
    [0x38, 0x44, 0x44, 0x48, 0x7f], [0x38, 0x54, 0x54, 0x54, 0x18], [8, 0x7e, 9, 1, 2], [0x0c, 0x52, 0x52, 0x52, 0x3e],
    [0x7f, 8, 4, 4, 0x78], [0, 0x44, 0x7d, 0x40, 0], [0x20, 0x40, 0x44, 0x3d, 0], [0x7f, 0x10, 0x28, 0x44, 0],
    [0, 0x41, 0x7f, 0x40, 0], [0x7c, 4, 0x18, 4, 0x78], [0x7c, 8, 4, 4, 0x78], [0x38, 0x44, 0x44, 0x44, 0x38],
    [0x7c, 0x14, 0x14, 0x14, 8], [8, 0x14, 0x14, 0x18, 0x7c], [0x7c, 8, 4, 4, 8], [0x48, 0x54, 0x54, 0x54, 0x20],
    [4, 0x3f, 0x44, 0x40, 0x20], [0x3c, 0x40, 0x40, 0x20, 0x7c], [0x1c, 0x20, 0x40, 0x20, 0x1c], [0x3c, 0x40, 0x30, 0x40, 0x3c],
    [0x44, 0x28, 0x10, 0x28, 0x44], [0x0c, 0x50, 0x50, 0x50, 0x3c], [0x44, 0x64, 0x54, 0x4c, 0x44], [0, 8, 0x36, 0x41, 0],
    [0, 0, 0x7f, 0, 0], [0, 0x41, 0x36, 8, 0], [8, 8, 0x2a, 0x1c, 8],
];

/// Eight rows of five dots, the leftmost in bit 4, as the controller stores its own characters.
fn dots(frame: &Frame, code: u8) -> [u8; 8] {
    match code {
        0..=0x0f => std::array::from_fn(|y| frame.glyphs[(code as usize & 7) * 8 + y] & 0x1f),
        0x20..=0x7e => {
            let columns = FONT[code as usize - 0x20];
            std::array::from_fn(|y| (0..5).fold(0, |row, x| row | (columns[x] >> y & 1) << (4 - x)))
        }
        _ => [0; 8],
    }
}

/// Dots across and down, counting a dot of space between characters and two between rows.
const ACROSS: f32 = 16.0 * 6.0 - 1.0;
const DOWN: f32 = 18.0;

pub fn lcd(frame: &Frame, ui: Ui, w: f32, h: f32) -> El {
    let pitch = ((w - 12.0) / ACROSS).min((h - 10.0) / DOWN);
    let rows: Vec<Vec<[u8; 8]>> = frame.lcd.iter().map(|r| r.iter().map(|&c| dots(frame, c)).collect()).collect();
    let (on, cursor) = (frame.lcd_on, frame.cursor);
    el().key("display")
        .role("status")
        .label(frame.text())
        .size(w, h)
        .radius(3.0)
        .fill(ui.glass)
        .border(1.0, ui.key_edge)
        .child(
            canvas_with(move |[w, h], _| {
                let (left, top) = ((w - pitch * ACROSS) / 2.0, (h - pitch * DOWN) / 2.0);
                let dot = pitch * 0.86;
                let mut s = Shape::new();
                for (r, row) in rows.iter().enumerate() {
                    for (c, shape) in row.iter().enumerate() {
                        for (y, bits) in shape.iter().enumerate() {
                            let under = cursor == Some((c, r)) && y == 7;
                            for x in 0..5 {
                                let lit = on && (bits >> (4 - x) & 1 == 1 || under);
                                let at = [left + (c * 6 + x) as f32 * pitch, top + (r * 10 + y) as f32 * pitch, dot, dot];
                                s = s.rect(at, if lit { ui.glyph } else { ui.glyph_off });
                            }
                        }
                    }
                }
                s
            })
            .size(w, h)
            .a11y_hidden(),
        )
}

/// Segments a to g and the point, in a cell 24 wide and 40 high.
fn segments(mut s: Shape, x: f32, k: f32, lit: u8, on: Color, off: Color) -> Shape {
    let slant = |px: f32, py: f32| [x + (px + (40.0 - py) * 0.08) * k, py * k];
    let bar = |points: [[f32; 2]; 6]| points.map(|p| slant(p[0], p[1])).to_vec();
    let across = |y: f32| bar([[3.0, y], [5.0, y - 2.0], [17.0, y - 2.0], [19.0, y], [17.0, y + 2.0], [5.0, y + 2.0]]);
    let down = |x: f32, y: f32| bar([[x, y], [x + 2.0, y + 2.0], [x + 2.0, y + 14.0], [x, y + 16.0], [x - 2.0, y + 14.0], [x - 2.0, y + 2.0]]);
    let shapes = [across(2.0), down(20.0, 3.0), down(20.0, 21.0), across(38.0), down(2.0, 21.0), down(2.0, 3.0), across(20.0)];
    for (n, shape) in shapes.into_iter().enumerate() {
        s = s.fill(shape, if lit >> n & 1 == 1 { on } else { off });
    }
    let [px, py] = slant(25.5, 38.0);
    s.rounded_rect([px - 2.2 * k, py - 2.2 * k, 4.4 * k, 4.4 * k], 2.2 * k, if lit >> 7 & 1 == 1 { on } else { off })
}

/// What the tempo display shows, as text.
pub fn digits(frame: &Frame) -> String {
    frame
        .digits
        .iter()
        .flat_map(|d| {
            let n = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x27, 0x7f, 0x6f].iter().position(|g| g == &(d & 0x7f));
            [n.map(|n| (b'0' + n as u8) as char), (d & 0x80 != 0).then_some('.')]
        })
        .flatten()
        .collect()
}

pub fn tempo(frame: &Frame, ui: Ui, width: f32, height: f32) -> El {
    let k = ((height - 12.0) / 40.0).min((width - 12.0) / (4.0 * 31.0));
    let digits = frame.digits;
    el().key("tempo-display")
        .role("status")
        .label(format!("Tempo {}", self::digits(frame)))
        .size(width, height)
        .radius(3.0)
        .fill(rune::hex("#0b0606").expect("colour literal"))
        .border(1.0, ui.key_edge)
        .child(
            canvas_with(move |_, _| {
                digits.iter().enumerate().fold(Shape::new(), |s, (i, &d)| segments(s, i as f32 * 31.0 * k, k, d, ui.segment, ui.segment_off))
            })
            .absolute((width - 4.0 * 31.0 * k) / 2.0 + 1.0, (height - 40.0 * k) / 2.0)
            .size(4.0 * 31.0 * k, 40.0 * k)
            .a11y_hidden(),
        )
}
