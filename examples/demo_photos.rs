//! Generates landscape "photos" for the README screenshots, so no real photos are needed.
//!
//! `cargo run --release --example demo_photos -- <output folder>`

use image::{Rgb, RgbImage};

type C = [f32; 3];
fn hex(v: u32) -> C {
    [
        ((v >> 16) & 255) as f32,
        ((v >> 8) & 255) as f32,
        (v & 255) as f32,
    ]
}
fn mix(a: C, b: C, t: f32) -> C {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn hash(n: i64, seed: u64) -> f32 {
    let mut x = (n as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ seed.wrapping_mul(0xBF58476D1CE4E5B9);
    x ^= x >> 31;
    x = x.wrapping_mul(0x94D049BB133111EB);
    x ^= x >> 29;
    (x >> 40) as f32 / (1u64 << 24) as f32
}
fn noise1(x: f32, seed: u64) -> f32 {
    let i = x.floor();
    let f = x - i;
    let t = f * f * (3.0 - 2.0 * f);
    hash(i as i64, seed) * (1.0 - t) + hash(i as i64 + 1, seed) * t
}
fn fbm(x: f32, seed: u64, octaves: u32, rough: f32) -> f32 {
    let (mut sum, mut amp, mut freq, mut norm) = (0.0, 1.0, 1.0, 0.0);
    for o in 0..octaves {
        sum += amp * noise1(x * freq, seed + o as u64 * 101);
        norm += amp;
        amp *= rough;
        freq *= 2.1;
    }
    sum / norm
}

struct Layer {
    base: f32,
    amp: f32,
    scale: f32,
    color: C,
    rough: f32,
}
struct Scene {
    name: &'static str,
    w: u32,
    h: u32,
    sky: (C, C),
    sun: Option<(f32, f32, f32, C)>,
    stars: bool,
    layers: Vec<Layer>,
    water: Option<f32>,
    haze: C,
    seed: u64,
}

fn render(s: &Scene) -> RgbImage {
    let (w, h) = (s.w as f32, s.h as f32);
    let ridge: Vec<Vec<f32>> = s
        .layers
        .iter()
        .enumerate()
        .map(|(li, l)| {
            (0..s.w)
                .map(|x| {
                    h * (l.base
                        - l.amp * fbm(x as f32 / w * l.scale, s.seed + li as u64 * 7, 7, l.rough))
                })
                .collect()
        })
        .collect();
    let horizon = s.water.map(|f| h * f);
    RgbImage::from_fn(s.w, s.h, |x, y| {
        let (xf, mut yf) = (x as f32, y as f32);
        let mut reflect = false;
        if let Some(hz) = horizon
            && yf > hz
        {
            reflect = true;
            let ripple = (yf * 0.35 + (xf * 0.012).sin() * 6.0).sin() * (yf - hz) * 0.012;
            yf = (2.0 * hz - yf + ripple).max(0.0);
        }
        let ty = yf / h;
        let mut c = mix(s.sky.0, s.sky.1, ty.powf(0.8));
        if let Some((sx, sy, r, sc)) = s.sun {
            let d = ((xf - sx * w).powi(2) + (yf - sy * h).powi(2)).sqrt() / h;
            c = mix(c, sc, (1.0 - d / 0.45).max(0.0).powi(3) * 0.8);
            if d < r {
                c = mix(sc, [255.0, 250.0, 235.0], 1.0 - d / r);
            }
        }
        if s.stars && hash((x as i64) * 7919 + y as i64 * 104729, s.seed) > 0.9993 && ty < 0.6 {
            c = mix(c, [255.0; 3], 0.9);
        }
        for (li, l) in s.layers.iter().enumerate() {
            let top = ridge[li][x as usize];
            if yf >= top {
                let depth = li as f32 / s.layers.len().max(1) as f32;
                let shade = ((yf - top) / (h * 0.5)).min(1.0);
                let mut lc = mix(
                    l.color,
                    [l.color[0] * 0.6, l.color[1] * 0.6, l.color[2] * 0.6],
                    shade,
                );
                lc = mix(lc, s.haze, (1.0 - depth) * 0.35 * (1.0 - shade));
                c = lc;
            }
        }
        if reflect {
            c = mix(c, [c[0] * 0.55, c[1] * 0.65, c[2] * 0.8], 0.6);
        }
        let grain = (hash(x as i64 * 92821 + y as i64 * 68917, s.seed + 3) - 0.5) * 9.0;
        Rgb(c.map(|v| (v + grain).clamp(0.0, 255.0) as u8))
    })
}

fn main() {
    let out = std::env::args().nth(1).expect("out dir");
    std::fs::create_dir_all(&out).unwrap();
    let scenes = vec![
        Scene {
            name: "alpine-sunset",
            w: 3600,
            h: 2400,
            sky: (hex(0x2B2E6E), hex(0xFF9A62)),
            sun: Some((0.62, 0.36, 0.035, hex(0xFFD27A))),
            stars: false,
            layers: vec![
                Layer {
                    base: 0.55,
                    amp: 0.25,
                    scale: 3.0,
                    color: hex(0x7A5C9E),
                    rough: 0.55,
                },
                Layer {
                    base: 0.66,
                    amp: 0.2,
                    scale: 4.0,
                    color: hex(0x4B3A78),
                    rough: 0.5,
                },
                Layer {
                    base: 0.74,
                    amp: 0.12,
                    scale: 5.0,
                    color: hex(0x2A2150),
                    rough: 0.5,
                },
            ],
            water: Some(0.78),
            haze: hex(0xFFB38A),
            seed: 11,
        },
        Scene {
            name: "misty-valley",
            w: 3600,
            h: 2400,
            sky: (hex(0xBFD7E6), hex(0xEEF3EA)),
            sun: Some((0.25, 0.3, 0.03, hex(0xFFF6D8))),
            stars: false,
            layers: vec![
                Layer {
                    base: 0.5,
                    amp: 0.2,
                    scale: 2.5,
                    color: hex(0x9FB8A8),
                    rough: 0.5,
                },
                Layer {
                    base: 0.62,
                    amp: 0.2,
                    scale: 3.5,
                    color: hex(0x6E9178),
                    rough: 0.55,
                },
                Layer {
                    base: 0.75,
                    amp: 0.18,
                    scale: 5.0,
                    color: hex(0x3F6650),
                    rough: 0.6,
                },
                Layer {
                    base: 0.9,
                    amp: 0.15,
                    scale: 7.0,
                    color: hex(0x22402F),
                    rough: 0.6,
                },
            ],
            water: None,
            haze: hex(0xE6EEE8),
            seed: 23,
        },
        Scene {
            name: "desert-dunes",
            w: 3600,
            h: 2400,
            sky: (hex(0x3D8BD6), hex(0xF5D9A8)),
            sun: Some((0.8, 0.22, 0.03, hex(0xFFF1C2))),
            stars: false,
            layers: vec![
                Layer {
                    base: 0.62,
                    amp: 0.12,
                    scale: 1.6,
                    color: hex(0xE2A96B),
                    rough: 0.25,
                },
                Layer {
                    base: 0.74,
                    amp: 0.14,
                    scale: 2.0,
                    color: hex(0xC9814A),
                    rough: 0.25,
                },
                Layer {
                    base: 0.88,
                    amp: 0.16,
                    scale: 2.4,
                    color: hex(0xA45E33),
                    rough: 0.3,
                },
            ],
            water: None,
            haze: hex(0xF7DDB4),
            seed: 37,
        },
        Scene {
            name: "night-peaks",
            w: 3600,
            h: 2400,
            sky: (hex(0x070B24), hex(0x2D3F7A)),
            sun: Some((0.3, 0.25, 0.025, hex(0xDCE6FF))),
            stars: true,
            layers: vec![
                Layer {
                    base: 0.58,
                    amp: 0.3,
                    scale: 3.0,
                    color: hex(0x2C3A66),
                    rough: 0.6,
                },
                Layer {
                    base: 0.72,
                    amp: 0.2,
                    scale: 4.5,
                    color: hex(0x18213F),
                    rough: 0.55,
                },
            ],
            water: Some(0.8),
            haze: hex(0x3A4C8C),
            seed: 51,
        },
        Scene {
            name: "coastal-morning",
            w: 3600,
            h: 2400,
            sky: (hex(0x7EC8E3), hex(0xFFE4C4)),
            sun: Some((0.15, 0.45, 0.03, hex(0xFFE9A8))),
            stars: false,
            layers: vec![
                Layer {
                    base: 0.56,
                    amp: 0.1,
                    scale: 2.0,
                    color: hex(0x8DA7B8),
                    rough: 0.5,
                },
                Layer {
                    base: 0.64,
                    amp: 0.22,
                    scale: 3.0,
                    color: hex(0x5E6E5A),
                    rough: 0.6,
                },
            ],
            water: Some(0.62),
            haze: hex(0xFFE4C4),
            seed: 67,
        },
        Scene {
            name: "tall-peak",
            w: 2400,
            h: 3600,
            sky: (hex(0x1E3C72), hex(0xF8B195)),
            sun: Some((0.7, 0.58, 0.03, hex(0xFFE0A3))),
            stars: false,
            layers: vec![
                Layer {
                    base: 0.6,
                    amp: 0.35,
                    scale: 1.8,
                    color: hex(0x6C5B7B),
                    rough: 0.6,
                },
                Layer {
                    base: 0.78,
                    amp: 0.15,
                    scale: 3.0,
                    color: hex(0x355C7D),
                    rough: 0.55,
                },
                Layer {
                    base: 0.9,
                    amp: 0.1,
                    scale: 4.0,
                    color: hex(0x1B2A41),
                    rough: 0.5,
                },
            ],
            water: None,
            haze: hex(0xF8B195),
            seed: 79,
        },
    ];
    for s in &scenes {
        let path = format!("{out}/{}.jpg", s.name);
        let img = render(s);
        let mut f = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 92)
            .encode_image(&img)
            .unwrap();
        println!("{path}");
    }
}
