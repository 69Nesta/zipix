//! Draws the zipix app icon (1024×1024 PNG).
//!
//! `cargo run --release --example icon -- assets/icon.png`
//! (also writes `assets/zipix.ico` for Windows)
//!
//! A violet→pink rounded square holding a photo (sky, sun, mountains)
//! framed by white crop brackets. Shapes are drawn with signed distance
//! functions and 4×4 supersampling for smooth edges.

use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::{Rgba, RgbaImage};

const SIZE: u32 = 1024;
const SAMPLES: u32 = 4;

type Color = [f32; 4]; // straight RGBA, 0..=1

fn hex(rgb: u32) -> Color {
    let c = |shift: u32| ((rgb >> shift) & 0xff) as f32 / 255.0;
    [c(16), c(8), c(0), 1.0]
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// Paint `src` with `alpha` coverage over `dst`.
fn over(dst: Color, src: Color, alpha: f32) -> Color {
    let a = src[3] * alpha.clamp(0.0, 1.0);
    let out_a = a + dst[3] * (1.0 - a);
    if out_a <= 0.0 {
        return [0.0; 4];
    }
    let c = |i: usize| (src[i] * a + dst[i] * dst[3] * (1.0 - a)) / out_a;
    [c(0), c(1), c(2), out_a]
}

/// Signed distance to a rounded rectangle centered at (cx, cy).
fn rrect(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - hw + r;
    let qy = (y - cy).abs() - hh + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    (x - cx).hypot(y - cy) - r
}

fn inside_polygon(x: f32, y: f32, pts: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let ((xi, yi), (xj, yj)) = (pts[i], pts[j]);
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Layout (Apple's icon grid: an 824px body inside the 1024px canvas).
const C: f32 = 512.0;
const BODY: f32 = 412.0;
const BODY_R: f32 = 185.0;
// Photo card.
const CARD_X: f32 = 512.0;
const CARD_Y: f32 = 522.0;
const CARD_HW: f32 = 238.0;
const CARD_HH: f32 = 184.0;
const BORDER: f32 = 20.0;
// Crop brackets.
const GAP: f32 = 38.0;
const ARM: f32 = 118.0;
const THICK: f32 = 30.0;

/// Color of one sample point, painted back to front.
fn sample(x: f32, y: f32) -> Color {
    let mut px: Color = [0.0; 4];

    // Soft drop shadow under the body.
    let d = rrect(x, y, C, C + 14.0, BODY, BODY, BODY_R);
    px = over(px, [0.0, 0.0, 0.0, 0.32], 1.0 - smoothstep(-10.0, 34.0, d));

    // Body: diagonal violet→pink gradient with a soft top glow.
    if rrect(x, y, C, C, BODY, BODY, BODY_R) <= 0.0 {
        let t = ((x - 100.0) + (y - 100.0)) / 1648.0;
        let mut body = mix(hex(0x6D4AFF), hex(0xF0458F), t);
        let glow = 1.0 - smoothstep(0.0, 520.0, (x - 360.0).hypot(y - 150.0));
        body = mix(body, [1.0, 1.0, 1.0, 1.0], glow * 0.22);
        px = over(px, body, 1.0);
    }

    // Card shadow, then the white card with the picture inset.
    let d = rrect(x, y, CARD_X + 6.0, CARD_Y + 16.0, CARD_HW, CARD_HH, 40.0);
    px = over(px, [0.12, 0.0, 0.25, 0.35], 1.0 - smoothstep(-6.0, 26.0, d));
    if rrect(x, y, CARD_X, CARD_Y, CARD_HW, CARD_HH, 40.0) <= 0.0 {
        px = over(px, hex(0xFFFFFF), 1.0);
    }
    let (pl, pt) = (CARD_X - CARD_HW + BORDER, CARD_Y - CARD_HH + BORDER);
    let (pr, pb) = (CARD_X + CARD_HW - BORDER, CARD_Y + CARD_HH - BORDER);
    if rrect(
        x,
        y,
        CARD_X,
        CARD_Y,
        CARD_HW - BORDER,
        CARD_HH - BORDER,
        24.0,
    ) <= 0.0
    {
        // Sky.
        let t = (y - pt) / (pb - pt);
        px = over(px, mix(hex(0x7DD3FC), hex(0xFBCFE8), t), 1.0);
        // Sun.
        if circle(x, y, pr - 118.0, pt + 98.0, 46.0) <= 0.0 {
            px = over(px, hex(0xFFC93C), 1.0);
        }
        // Back and front mountains.
        let back = [
            (pl, pb),
            (pl, pb - 120.0),
            (pl + 150.0, pt + 128.0),
            (pl + 300.0, pb - 70.0),
            (pr, pb - 150.0),
            (pr, pb),
        ];
        if inside_polygon(x, y, &back) {
            px = over(px, hex(0x8B7BFF), 1.0);
        }
        let front = [
            (pl, pb),
            (pl + 70.0, pb - 90.0),
            (pl + 230.0, pt + 190.0),
            (pr - 60.0, pb - 20.0),
            (pr, pb - 40.0),
            (pr, pb),
        ];
        if inside_polygon(x, y, &front) {
            px = over(px, hex(0x5B3CF0), 1.0);
        }
    }

    // Crop brackets just outside each card corner.
    let (l, r) = (CARD_X - CARD_HW - GAP, CARD_X + CARD_HW + GAP);
    let (t, b) = (CARD_Y - CARD_HH - GAP, CARD_Y + CARD_HH + GAP);
    let mut bracket = f32::MAX;
    for (cx, cy, sx, sy) in [
        (l, t, 1.0, 1.0),
        (r, t, -1.0, 1.0),
        (l, b, 1.0, -1.0),
        (r, b, -1.0, -1.0),
    ] {
        // Horizontal and vertical arm, each a capsule starting at the corner.
        let h = rrect(
            x,
            y,
            cx + sx * (ARM / 2.0 - THICK / 2.0),
            cy,
            ARM / 2.0,
            THICK / 2.0,
            THICK / 2.0,
        );
        let v = rrect(
            x,
            y,
            cx,
            cy + sy * (ARM / 2.0 - THICK / 2.0),
            THICK / 2.0,
            ARM / 2.0,
            THICK / 2.0,
        );
        bracket = bracket.min(h.min(v));
    }
    px = over(
        px,
        [0.1, 0.0, 0.25, 0.25],
        1.0 - smoothstep(-4.0, 14.0, bracket - 3.0),
    );
    if bracket <= 0.0 {
        px = over(px, hex(0xFFFFFF), 1.0);
    }

    px
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "assets/icon.png".to_owned());
    let n = (SAMPLES * SAMPLES) as f32;
    let img = RgbaImage::from_fn(SIZE, SIZE, |px, py| {
        let mut acc = [0.0f32; 4];
        for sy in 0..SAMPLES {
            for sx in 0..SAMPLES {
                let x = px as f32 + (sx as f32 + 0.5) / SAMPLES as f32;
                let y = py as f32 + (sy as f32 + 0.5) / SAMPLES as f32;
                let c = sample(x, y);
                // Average premultiplied so transparent samples don't darken edges.
                for i in 0..3 {
                    acc[i] += c[i] * c[3];
                }
                acc[3] += c[3];
            }
        }
        let a = acc[3] / n;
        let ch = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        if a <= 0.0 {
            return Rgba([0, 0, 0, 0]);
        }
        Rgba([
            ch(acc[0] / acc[3]),
            ch(acc[1] / acc[3]),
            ch(acc[2] / acc[3]),
            ch(a),
        ])
    });
    if let Some(dir) = std::path::Path::new(&out).parent() {
        std::fs::create_dir_all(dir).expect("create output folder");
    }
    img.save(&out).expect("write icon");
    println!("wrote {out}");

    // Windows icon next to it: several sizes in one .ico, embedded by build.rs.
    let ico = std::path::Path::new(&out).with_file_name("zipix.ico");
    let resized: Vec<RgbaImage> = [16, 24, 32, 48, 64, 128, 256]
        .iter()
        .map(|&s| image::imageops::resize(&img, s, s, image::imageops::FilterType::Lanczos3))
        .collect();
    let frames: Vec<IcoFrame> = resized
        .iter()
        .map(|i| {
            IcoFrame::as_png(
                i.as_raw(),
                i.width(),
                i.height(),
                image::ExtendedColorType::Rgba8,
            )
            .expect("encode ico frame")
        })
        .collect();
    let file = std::fs::File::create(&ico).expect("create ico");
    IcoEncoder::new(std::io::BufWriter::new(file))
        .encode_images(&frames)
        .expect("write ico");
    println!("wrote {}", ico.display());
}
