//! Operations on binary masks held as [`GrayImage`]: any nonzero pixel is
//! foreground, and results use 0 and 255.
//!
//! - [`connected_components`] labels each connected region and gives its bounding box.
//! - [`fill_holes`] fills background enclosed by foreground.
//! - [`dilate`], [`erode`] and [`close`] grow, shrink and close gaps with a square.
//!
//! All run in time and memory linear in the pixel count, without recursion.

use image::GrayImage;

/// Which neighbours of a pixel it is connected to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Connectivity {
    /// Up, down, left, right.
    #[default]
    Four,
    /// The four sides and the four corners.
    Eight,
}

impl Connectivity {
    fn offsets(self) -> &'static [(isize, isize)] {
        const FOUR: [(isize, isize); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
        const EIGHT: [(isize, isize); 8] = [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ];
        match self {
            Connectivity::Four => &FOUR,
            Connectivity::Eight => &EIGHT,
        }
    }
}

/// One connected region of foreground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    /// Its label in [`Labels`]: 1, 2, 3… (0 is background).
    pub label: u32,
    /// Left of the bounding box.
    pub x: u32,
    /// Top of the bounding box.
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Number of pixels in the region.
    pub area: u32,
}

/// A label per pixel, the same size as the mask: 0 for background, otherwise the
/// [`Region::label`] of the region it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels {
    width: u32,
    height: u32,
    labels: Vec<u32>,
}

impl Labels {
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The label at `(x, y)`. Panics outside the image, like [`GrayImage::get_pixel`].
    pub fn get(&self, x: u32, y: u32) -> u32 {
        assert!(
            x < self.width && y < self.height,
            "({x}, {y}) is outside the labels"
        );
        self.labels[y as usize * self.width as usize + x as usize]
    }

    /// Pixels of region `label`, as a mask the size of the image.
    pub fn region_mask(&self, label: u32) -> GrayImage {
        let pixels = self
            .labels
            .iter()
            .map(|&l| if l == label && l != 0 { 255 } else { 0 })
            .collect();
        GrayImage::from_raw(self.width, self.height, pixels).expect("one label per pixel")
    }
}

/// Labels every connected region of foreground. Regions are numbered in raster order of
/// their first (top-most, then left-most) pixel, so the result is deterministic.
pub fn connected_components(mask: &GrayImage, connectivity: Connectivity) -> (Labels, Vec<Region>) {
    let (w, h) = mask.dimensions();
    let wu = w as usize;
    let pixels = mask.as_raw();
    let mut labels = vec![0u32; pixels.len()];
    let mut regions = Vec::new();

    for start in 0..pixels.len() {
        if pixels[start] == 0 || labels[start] != 0 {
            continue;
        }
        let label = regions.len() as u32 + 1;
        let (mut x0, mut y0, mut x1, mut y1, mut area) = (u32::MAX, u32::MAX, 0, 0, 0);
        flood(w, h, connectivity, [start], |i| {
            if pixels[i] == 0 || labels[i] != 0 {
                return false;
            }
            labels[i] = label;
            let (x, y) = ((i % wu) as u32, (i / wu) as u32);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            area += 1;
            true
        });
        regions.push(Region {
            label,
            x: x0,
            y: y0,
            width: x1 - x0 + 1,
            height: y1 - y0 + 1,
            area,
        });
    }

    let labels = Labels {
        width: w,
        height: h,
        labels,
    };
    (labels, regions)
}

/// Turns into foreground every background area that does not touch the image's edges.
/// `connectivity` is the background's: with `Four` (like scipy's `binary_fill_holes`
/// default), background that touches the outside only at a corner counts as a hole.
pub fn fill_holes(mask: &GrayImage, connectivity: Connectivity) -> GrayImage {
    let (w, h) = mask.dimensions();
    let pixels = mask.as_raw();
    let mut outside = vec![false; pixels.len()];
    flood(w, h, connectivity, edge_pixels(w, h), |i| {
        if pixels[i] != 0 || outside[i] {
            return false;
        }
        outside[i] = true;
        true
    });
    let filled = outside.iter().map(|&o| if o { 0 } else { 255 }).collect();
    GrayImage::from_raw(w, h, filled).expect("one value per pixel")
}

/// Morphological dilation with a square of side `2 * radius + 1` (Chebyshev distance):
/// a pixel becomes foreground if any pixel within `radius` of it is. Pixels outside
/// the image count as background. `radius` 0 returns the mask as 0 and 255.
pub fn dilate(mask: &GrayImage, radius: u32) -> GrayImage {
    morph(mask, radius, 0, u8::max)
}

/// Morphological erosion with a square of side `2 * radius + 1`: a pixel stays
/// foreground only if every pixel within `radius` of it is. Pixels outside the image
/// count as foreground, so regions touching the edges are not eaten from there.
pub fn erode(mask: &GrayImage, radius: u32) -> GrayImage {
    morph(mask, radius, 255, u8::min)
}

/// `erode(dilate(mask, radius), radius)`: closes gaps narrower than `2 * radius + 1`.
/// Since [`erode`] counts the outside as foreground, a strip of background at most
/// `radius` wide between a region and the image's edge is filled too.
pub fn close(mask: &GrayImage, radius: u32) -> GrayImage {
    erode(&dilate(mask, radius), radius)
}

/// Visits every pixel reachable from `seeds` with an explicit stack. `claim` decides
/// whether a pixel joins the fill, and must mark it so it returns `false` the next time.
pub(crate) fn flood(
    width: u32,
    height: u32,
    connectivity: Connectivity,
    seeds: impl IntoIterator<Item = usize>,
    mut claim: impl FnMut(usize) -> bool,
) {
    let (w, h) = (width as usize, height as usize);
    let mut stack: Vec<usize> = seeds.into_iter().filter(|&i| claim(i)).collect();
    while let Some(i) = stack.pop() {
        let (x, y) = (i % w, i / w);
        for &(dx, dy) in connectivity.offsets() {
            let (Some(nx), Some(ny)) = (x.checked_add_signed(dx), y.checked_add_signed(dy)) else {
                continue;
            };
            if nx < w && ny < h && claim(ny * w + nx) {
                stack.push(ny * w + nx);
            }
        }
    }
}

/// Indices of the pixels on the image's border (corners more than once).
pub(crate) fn edge_pixels(width: u32, height: u32) -> impl Iterator<Item = usize> {
    let (w, h) = (width as usize, height as usize);
    // An empty image has no border: skip both loops, so `h - 1` and `w - 1` can't wrap.
    let (w, h) = if w == 0 || h == 0 { (0, 0) } else { (w, h) };
    let rows = (0..w).flat_map(move |x| [x, (h - 1) * w + x]);
    let cols = (0..h).flat_map(move |y| [y * w, y * w + w - 1]);
    rows.chain(cols)
}

/// Applies `pick` (max or min) over a square window, rows then columns. `pad` stands
/// for pixels outside the image.
fn morph(mask: &GrayImage, radius: u32, pad: u8, pick: impl Fn(u8, u8) -> u8 + Copy) -> GrayImage {
    let (w, h) = mask.dimensions();
    let wu = w as usize;
    let mut out: Vec<u8> = mask.iter().map(|&v| if v != 0 { 255 } else { 0 }).collect();
    if radius > 0 && !out.is_empty() {
        let radius = radius as usize;
        let mut window = Window::default();
        for row in out.chunks_exact_mut(wu) {
            window.run(row, 1, radius, pad, pick);
        }
        // Columns a whole row at a time, so memory is read in order.
        window.run(&mut out, wu, radius, pad, pick);
    }
    GrayImage::from_raw(w, h, out).expect("one value per pixel")
}

/// Buffers for a running max or min (van Herk / Gil-Werman): three passes whatever
/// the radius.
#[derive(Default)]
struct Window {
    forward: Vec<u8>,
    backward: Vec<u8>,
}

impl Window {
    /// `data` is a line of steps, each `stride` values long (one pixel along a row, or a
    /// whole row down the columns). Replaces each value with `pick` over the same value
    /// in the `2 * radius + 1` steps around it.
    fn run(
        &mut self,
        data: &mut [u8],
        stride: usize,
        radius: usize,
        pad: u8,
        pick: impl Fn(u8, u8) -> u8 + Copy,
    ) {
        let n = data.len() / stride;
        // A wider window covers the whole line and some padding either way.
        let r = radius.min(n);
        let k = 2 * r + 1;
        let len = n + 2 * r;
        self.forward.clear();
        self.forward.resize(r * stride, pad);
        self.forward.extend_from_slice(data);
        self.forward.resize(len * stride, pad);
        self.backward.clear();
        self.backward.extend_from_slice(&self.forward);

        // Running results within blocks of `k` steps, from each block's start and from
        // its end.
        for block in self.forward.chunks_mut(k * stride) {
            for j in 1..block.len() / stride {
                let (before, here) = block.split_at_mut(j * stride);
                combine(&mut here[..stride], &before[(j - 1) * stride..], pick);
            }
        }
        for block in self.backward.chunks_mut(k * stride) {
            for j in (1..block.len() / stride).rev() {
                let (here, after) = block.split_at_mut(j * stride);
                combine(&mut here[(j - 1) * stride..], &after[..stride], pick);
            }
        }
        // The window starting at step `i` spans the end of one block and the start of
        // the next.
        for (i, step) in data.chunks_exact_mut(stride).enumerate() {
            let back = &self.backward[i * stride..(i + 1) * stride];
            let front = &self.forward[(i + k - 1) * stride..(i + k) * stride];
            for ((v, &b), &f) in step.iter_mut().zip(back).zip(front) {
                *v = pick(b, f);
            }
        }
    }
}

fn combine(target: &mut [u8], other: &[u8], pick: impl Fn(u8, u8) -> u8) {
    for (t, &o) in target.iter_mut().zip(other) {
        *t = pick(*t, o);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    /// A mask from rows of text: `#` is foreground.
    fn draw(rows: &[&str]) -> GrayImage {
        let h = rows.len() as u32;
        let w = rows.first().map_or(0, |r| r.len()) as u32;
        GrayImage::from_fn(w, h, |x, y| {
            Luma([if rows[y as usize].as_bytes()[x as usize] == b'#' {
                255
            } else {
                0
            }])
        })
    }

    fn rows(mask: &GrayImage) -> Vec<String> {
        mask.rows()
            .map(|r| r.map(|p| if p.0[0] != 0 { '#' } else { '.' }).collect())
            .collect()
    }

    fn region(label: u32, x: u32, y: u32, width: u32, height: u32, area: u32) -> Region {
        Region {
            label,
            x,
            y,
            width,
            height,
            area,
        }
    }

    #[test]
    fn corners_join_only_with_eight() {
        let mask = draw(&[
            "##...", //
            "##...", "..##.", "..##.",
        ]);
        assert_eq!(connected_components(&mask, Connectivity::Eight).1.len(), 1);
        assert_eq!(connected_components(&mask, Connectivity::Four).1.len(), 2);
    }

    #[test]
    fn regions_have_exact_boxes_in_raster_order() {
        let mask = draw(&[
            "......#.....",
            "#.....#.....",
            "#.....###...",
            "###.........",
            "......#####.",
            "..#...#...#.",
            "......#####.",
        ]);
        let (labels, regions) = connected_components(&mask, Connectivity::Four);
        assert_eq!(
            regions,
            [
                // The upper L starts first, on the top row.
                region(1, 6, 0, 3, 3, 5),
                // The left L.
                region(2, 0, 1, 3, 3, 5),
                // The ring.
                region(3, 6, 4, 5, 3, 12),
                // The single pixel.
                region(4, 2, 5, 1, 1, 1),
            ]
        );
        assert_eq!((labels.width(), labels.height()), (12, 7));
        assert_eq!(labels.get(8, 2), 1);
        assert_eq!(labels.get(1, 3), 2);
        assert_eq!(labels.get(8, 5), 0);
        assert_eq!(labels.get(2, 5), 4);
        let ring = labels.region_mask(3);
        assert_eq!(ring.iter().filter(|&&v| v == 255).count(), 12);
        assert_eq!(ring.get_pixel(10, 5).0[0], 255);
        assert_eq!(ring.get_pixel(2, 5).0[0], 0);
    }

    #[test]
    fn fills_a_ring_but_not_a_u() {
        let mask = draw(&[".......#.#.", ".###...#.#.", ".#.#...###.", ".###......."]);
        let filled = fill_holes(&mask, Connectivity::Four);
        assert_eq!(
            rows(&filled),
            [".......#.#.", ".###...#.#.", ".###...###.", ".###.......",]
        );
    }

    #[test]
    fn diagonal_leak_is_a_hole_only_with_four() {
        // The hole at (1, 1) touches the outside only through the corner at (0, 0).
        let mask = draw(&[
            ".###", //
            "#..#", "#..#", "####",
        ]);
        let four = fill_holes(&mask, Connectivity::Four);
        assert!(four.iter().skip(1).all(|&v| v == 255));
        assert_eq!(four.get_pixel(0, 0).0[0], 0);
        let eight = fill_holes(&mask, Connectivity::Eight);
        assert_eq!(rows(&eight), rows(&mask));
    }

    /// Two vertical bars, 3 pixels wide, `gap` pixels apart, 4 pixels from the edges.
    fn bars(gap: u32) -> GrayImage {
        GrayImage::from_fn(14 + gap, 13, |x, y| {
            let bar = (4..7).contains(&x) || (7 + gap..10 + gap).contains(&x);
            Luma([if bar && (4..9).contains(&y) { 255 } else { 0 }])
        })
    }

    #[test]
    fn close_joins_gaps_up_to_twice_the_radius() {
        for r in 1..4 {
            let joined = close(&bars(2 * r), r);
            assert_eq!(connected_components(&joined, Connectivity::Four).1.len(), 1);
            // Only the gap was filled.
            let (_, regions) = connected_components(&joined, Connectivity::Four);
            assert_eq!(regions[0], region(1, 4, 4, 6 + 2 * r, 5, 5 * (6 + 2 * r)));
            for gap in [2 * r + 1, 2 * r + 2] {
                let apart = close(&bars(gap), r);
                assert_eq!(apart, bars(gap));
            }
        }
    }

    #[test]
    fn close_keeps_regions_touching_the_edges() {
        let mask = GrayImage::from_fn(12, 10, |x, y| Luma([if x < 4 && y < 3 { 255 } else { 0 }]));
        for r in 1..5 {
            assert_eq!(close(&mask, r), mask);
        }
    }

    #[test]
    fn dilate_makes_a_square_and_erode_undoes_it() {
        let mut dot = GrayImage::new(11, 9);
        dot.put_pixel(5, 4, Luma([1]));
        let r = 2;
        let square = dilate(&dot, r);
        let expected = GrayImage::from_fn(11, 9, |x, y| {
            Luma([if (3..8).contains(&x) && (2..7).contains(&y) {
                255
            } else {
                0
            }])
        });
        assert_eq!(square, expected);
        let mut back = dot.clone();
        back.put_pixel(5, 4, Luma([255]));
        assert_eq!(erode(&square, r), back);

        // Clipped at the edges.
        let mut corner = GrayImage::new(6, 6);
        corner.put_pixel(0, 0, Luma([255]));
        let clipped = dilate(&corner, 2);
        let (_, regions) = connected_components(&clipped, Connectivity::Four);
        assert_eq!(regions, [region(1, 0, 0, 3, 3, 9)]);
        assert_eq!(dilate(&corner, 0), corner);
    }

    #[test]
    fn huge_radius_covers_everything() {
        let mut dot = GrayImage::new(7, 5);
        dot.put_pixel(3, 2, Luma([255]));
        assert!(dilate(&dot, u32::MAX).iter().all(|&v| v == 255));
        assert!(erode(&dot, u32::MAX).iter().all(|&v| v == 0));
        let full = GrayImage::from_pixel(7, 5, Luma([255]));
        assert_eq!(erode(&full, 1000), full);
    }

    #[test]
    fn edge_cases_do_not_panic() {
        let one_on = GrayImage::from_pixel(1, 1, Luma([255]));
        let masks = [
            GrayImage::new(0, 0),
            GrayImage::new(0, 5),
            GrayImage::new(5, 0),
            GrayImage::new(1, 1),
            one_on.clone(),
            GrayImage::new(4, 3),
            GrayImage::from_pixel(4, 3, Luma([255])),
        ];
        for mask in &masks {
            for c in [Connectivity::Four, Connectivity::Eight] {
                let (labels, regions) = connected_components(mask, c);
                assert_eq!(labels.width(), mask.width());
                assert!(regions.len() <= 1);
                assert_eq!(fill_holes(mask, c).dimensions(), mask.dimensions());
            }
            for r in [0, 1, 3] {
                assert_eq!(close(mask, r).dimensions(), mask.dimensions());
            }
        }
        assert_eq!(
            connected_components(&one_on, Connectivity::Four).1,
            [region(1, 0, 0, 1, 1, 1)]
        );
    }

    #[test]
    fn large_mask_does_not_overflow_the_stack() {
        let full = GrayImage::from_pixel(3000, 3000, Luma([255]));
        let (_, regions) = connected_components(&full, Connectivity::Eight);
        assert_eq!(regions, [region(1, 0, 0, 3000, 3000, 9_000_000)]);
        assert_eq!(fill_holes(&full, Connectivity::Four), full);
        let empty = GrayImage::new(3000, 3000);
        assert_eq!(fill_holes(&empty, Connectivity::Four), empty);
    }
}
