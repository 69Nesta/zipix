//! Image resizing and encoding, independent of the GUI.

use std::borrow::Cow;
use std::fmt;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader};

use crate::background::{self, Background};

/// File extensions accepted as input.
pub const INPUT_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp"];

/// How the output dimensions are derived from the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SizeMode {
    /// Keep the original dimensions.
    Original,
    /// Fit inside `width` x `height`, keeping the aspect ratio. `None` means "any".
    Fit {
        width: Option<u32>,
        height: Option<u32>,
    },
    /// Scale so the longer side equals this many pixels.
    LongEdge(u32),
    /// Scale by a percentage of the original.
    Percent(u32),
    /// Exact size, stretching the image (aspect ratio is not kept).
    Stretch { width: u32, height: u32 },
    /// Exact size, scaling to cover then center-cropping.
    Crop { width: u32, height: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum OutputFormat {
    SameAsInput,
    Jpeg,
    Png,
    WebP,
    Gif,
    Bmp,
}

impl OutputFormat {
    pub const ALL: [Self; 6] = [
        Self::SameAsInput,
        Self::Jpeg,
        Self::Png,
        Self::WebP,
        Self::Gif,
        Self::Bmp,
    ];

    pub fn short_label(self) -> &'static str {
        match self {
            Self::SameAsInput => "Same",
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::WebP => "WebP",
            Self::Gif => "GIF",
            Self::Bmp => "BMP",
        }
    }

    pub fn resolve(self, input: ImageFormat) -> ImageFormat {
        match self {
            Self::SameAsInput => input,
            Self::Jpeg => ImageFormat::Jpeg,
            Self::Png => ImageFormat::Png,
            Self::WebP => ImageFormat::WebP,
            Self::Gif => ImageFormat::Gif,
            Self::Bmp => ImageFormat::Bmp,
        }
    }
}

/// A crop rectangle, normalized to 0..=1 of the rotated/flipped image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Crop {
    pub const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    pub fn is_full(self) -> bool {
        const EPS: f32 = 1e-4;
        self.x < EPS && self.y < EPS && self.w > 1.0 - EPS && self.h > 1.0 - EPS
    }

    fn rotate_cw(self) -> Self {
        Self {
            x: 1.0 - self.y - self.h,
            y: self.x,
            w: self.h,
            h: self.w,
        }
    }

    fn rotate_ccw(self) -> Self {
        Self {
            x: self.y,
            y: 1.0 - self.x - self.w,
            w: self.h,
            h: self.w,
        }
    }

    fn flip_h(self) -> Self {
        Self {
            x: 1.0 - self.x - self.w,
            ..self
        }
    }

    fn flip_v(self) -> Self {
        Self {
            y: 1.0 - self.y - self.h,
            ..self
        }
    }
}

/// Straightening range, in degrees either way.
pub const MAX_ANGLE: f32 = 45.0;

/// Per-photo edits, applied before resizing: remove the background, rotate,
/// flip, straighten, then crop.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Edits {
    /// Clockwise quarter turns, 0..=3.
    pub quarter_turns: u8,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Free straightening angle in degrees, clockwise, within ±[`MAX_ANGLE`].
    /// The image is zoomed so the rotated picture still fills the frame.
    pub angle: f32,
    pub crop: Option<Crop>,
    /// Make the background transparent (see [`background`]). Done by
    /// [`render`] and [`process`]; [`Edits::apply`] only changes geometry.
    pub background: Option<Background>,
}

impl Edits {
    pub fn is_identity(&self) -> bool {
        self.quarter_turns == 0
            && !self.flip_h
            && !self.flip_v
            && !self.is_straightened()
            && self.crop.is_none_or(Crop::is_full)
            && self.background.is_none()
    }

    /// No rotation, flip, straightening or crop (the background may be removed).
    pub fn keeps_geometry(&self) -> bool {
        Self {
            background: None,
            ..*self
        }
        .is_identity()
    }

    pub fn is_straightened(&self) -> bool {
        self.angle.abs() >= 0.01
    }

    // A rotation after a flip equals the opposite flip after the rotation
    // (R∘H = V∘R), so rotating swaps the flip flags to keep the order rotate→flip.
    pub fn rotate_cw(&mut self) {
        self.quarter_turns = (self.quarter_turns + 1) % 4;
        std::mem::swap(&mut self.flip_h, &mut self.flip_v);
        self.crop = self.crop.map(Crop::rotate_cw);
    }

    pub fn rotate_ccw(&mut self) {
        self.quarter_turns = (self.quarter_turns + 3) % 4;
        std::mem::swap(&mut self.flip_h, &mut self.flip_v);
        self.crop = self.crop.map(Crop::rotate_ccw);
    }

    // Mirroring reverses the direction of the straightening (H∘S(a) = S(-a)∘H),
    // while quarter turns commute with it.
    pub fn flip_horizontal(&mut self) {
        self.flip_h = !self.flip_h;
        self.angle = -self.angle;
        self.crop = self.crop.map(Crop::flip_h);
    }

    pub fn flip_vertical(&mut self) {
        self.flip_v = !self.flip_v;
        self.angle = -self.angle;
        self.crop = self.crop.map(Crop::flip_v);
    }

    /// Dimensions after rotation (before crop).
    pub fn oriented_dims(&self, w: u32, h: u32) -> (u32, u32) {
        if self.quarter_turns % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// Rotate, flip and straighten, without cropping.
    pub fn orient(&self, img: &DynamicImage) -> DynamicImage {
        let mut out = match self.quarter_turns % 4 {
            1 => img.rotate90(),
            2 => img.rotate180(),
            3 => img.rotate270(),
            _ => img.clone(),
        };
        if self.flip_h {
            out = out.fliph();
        }
        if self.flip_v {
            out = out.flipv();
        }
        if self.is_straightened() {
            out = straighten(&out, self.angle);
        }
        out
    }

    /// Rotate, flip and crop.
    pub fn apply<'a>(&self, img: &'a DynamicImage) -> Cow<'a, DynamicImage> {
        if self.keeps_geometry() {
            return Cow::Borrowed(img);
        }
        let oriented = self.orient(img);
        match self.crop.filter(|c| !c.is_full()) {
            None => Cow::Owned(oriented),
            Some(c) => {
                let (w, h) = (oriented.width(), oriented.height());
                // Normalized coordinates map to pixel indices; rounding and clamping keep them in range.
                let px = |v: f32, max: u32| ((v * max as f32).round() as u32).min(max);
                let (x0, y0) = (px(c.x, w).min(w - 1), px(c.y, h).min(h - 1));
                let cw = px(c.w, w).clamp(1, w - x0);
                let ch = px(c.h, h).clamp(1, h - y0);
                Cow::Owned(oriented.crop_imm(x0, y0, cw, ch))
            }
        }
    }
}

/// Zoom needed for an image rotated by `degrees` to still cover its own frame.
pub fn straighten_zoom(w: f32, h: f32, degrees: f32) -> f32 {
    let (s, c) = degrees.to_radians().abs().sin_cos();
    ((w * c + h * s) / w).max((w * s + h * c) / h)
}

/// Rotate `img` by `degrees` clockwise about its center, keeping its size and
/// zooming in just enough that no empty corners appear. Bilinear sampling.
pub fn straighten(img: &DynamicImage, degrees: f32) -> DynamicImage {
    let src = img.to_rgba8();
    let (w, h) = src.dimensions();
    // Image sides are far below f32's exact-integer limit.
    #[allow(clippy::cast_precision_loss)]
    let (wf, hf) = (w as f32, h as f32);
    let zoom = straighten_zoom(wf, hf, degrees);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (cx, cy) = (wf / 2.0, hf / 2.0);

    let mut out = image::RgbaImage::new(w, h);
    let row_bytes = w as usize * 4;
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let rows_per = (h as usize).div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (chunk_index, chunk) in out.chunks_mut(rows_per * row_bytes).enumerate() {
            let src = &src;
            scope.spawn(move || {
                for (r, row) in chunk.chunks_mut(row_bytes).enumerate() {
                    #[allow(clippy::cast_precision_loss)]
                    let y = (chunk_index * rows_per + r) as f32 + 0.5 - cy;
                    for (x, px) in row.chunks_mut(4).enumerate() {
                        #[allow(clippy::cast_precision_loss)]
                        let x = x as f32 + 0.5 - cx;
                        // Inverse mapping: rotate back by -angle and undo the zoom.
                        let sx = (x * cos + y * sin) / zoom + cx - 0.5;
                        let sy = (-x * sin + y * cos) / zoom + cy - 0.5;
                        px.copy_from_slice(&bilinear(src, sx, sy));
                    }
                }
            });
        }
    });
    if img.color().has_alpha() {
        DynamicImage::ImageRgba8(out)
    } else {
        DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(out).to_rgb8())
    }
}

fn bilinear(img: &image::RgbaImage, x: f32, y: f32) -> [u8; 4] {
    let (w, h) = img.dimensions();
    let max_x = (w - 1) as f32;
    let max_y = (h - 1) as f32;
    let (x, y) = (x.clamp(0.0, max_x), y.clamp(0.0, max_y));
    // Truncation is the floor here because x and y are non-negative.
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (p00, p10) = (img.get_pixel(x0, y0).0, img.get_pixel(x1, y0).0);
    let (p01, p11) = (img.get_pixel(x0, y1).0, img.get_pixel(x1, y1).0);
    std::array::from_fn(|i| {
        let top = f32::from(p00[i]) * (1.0 - fx) + f32::from(p10[i]) * fx;
        let bottom = f32::from(p01[i]) * (1.0 - fx) + f32::from(p11[i]) * fx;
        // Result is a blend of u8 values, so it stays within 0..=255.
        (top * (1.0 - fy) + bottom * fy).round() as u8
    })
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub size: SizeMode,
    /// Never make an image larger than the original.
    pub no_upscale: bool,
    pub format: OutputFormat,
    /// JPEG quality, 1..=100.
    pub quality: u8,
    /// Optional upper bound on the output file size, in bytes.
    pub max_bytes: Option<u64>,
    /// Output folder. `None` writes to a `resized` folder next to each input.
    pub out_dir: Option<PathBuf>,
    /// Appended to the file stem, e.g. `_small`.
    pub suffix: String,
    /// What removing a background needs (the remove.bg API key).
    pub background: background::Options,
}

impl Settings {
    /// No resize, no conversion and no size limit: an unedited photo is
    /// copied byte for byte, keeping its quality and metadata.
    pub fn keeps_file(&self) -> bool {
        self.size == SizeMode::Original
            && self.format == OutputFormat::SameAsInput
            && self.max_bytes.is_none()
    }

    /// The format written for an input in `input` format. A photo whose
    /// background is removed is saved as PNG unless the format keeps transparency.
    pub fn output_format(&self, input: ImageFormat, edits: &Edits) -> ImageFormat {
        let format = self.format.resolve(input);
        if edits.background.is_some() && !background::supports_transparency(format) {
            ImageFormat::Png
        } else {
            format
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            size: SizeMode::Fit {
                width: Some(1920),
                height: None,
            },
            no_upscale: true,
            format: OutputFormat::SameAsInput,
            quality: 85,
            max_bytes: None,
            out_dir: None,
            suffix: String::new(),
            background: background::Options::default(),
        }
    }
}

#[derive(Debug)]
pub struct Outcome {
    pub output: PathBuf,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    /// The size limit could not be reached even at minimum quality/size.
    pub over_limit: bool,
}

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Image(image::ImageError),
    SameFile,
    /// Removing the background failed (model download, remove.bg…).
    Background(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Image(e) => write!(f, "{e}"),
            Self::Background(e) => f.write_str(e),
            Self::SameFile => {
                f.write_str("output would overwrite the input; set a suffix or another folder")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<image::ImageError> for Error {
    fn from(e: image::ImageError) -> Self {
        Self::Image(e)
    }
}

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| INPUT_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Supported images directly inside `dir` (not recursive), sorted by name.
pub fn images_in_dir(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_supported(p))
        .collect();
    files.sort();
    Ok(files)
}

/// Target dimensions for an image of `w` x `h`.
pub fn target_dims(w: u32, h: u32, mode: SizeMode, no_upscale: bool) -> (u32, u32) {
    let scale = |s: f64| -> (u32, u32) {
        let s = if no_upscale { s.min(1.0) } else { s };
        (round_dim(f64::from(w) * s), round_dim(f64::from(h) * s))
    };
    match mode {
        SizeMode::Original => (w, h),
        SizeMode::Percent(p) => scale(f64::from(p) / 100.0),
        SizeMode::LongEdge(edge) => scale(f64::from(edge) / f64::from(w.max(h))),
        SizeMode::Fit { width, height } => {
            let sx = width.map(|tw| f64::from(tw) / f64::from(w));
            let sy = height.map(|th| f64::from(th) / f64::from(h));
            match (sx, sy) {
                (None, None) => (w, h),
                (Some(s), None) | (None, Some(s)) => scale(s),
                (Some(a), Some(b)) => scale(a.min(b)),
            }
        }
        SizeMode::Stretch { width, height } | SizeMode::Crop { width, height } => {
            if no_upscale && (width > w || height > h) {
                // Shrink the requested box proportionally so it fits in the original.
                let s = (f64::from(w) / f64::from(width)).min(f64::from(h) / f64::from(height));
                (
                    round_dim(f64::from(width) * s),
                    round_dim(f64::from(height) * s),
                )
            } else {
                (width.max(1), height.max(1))
            }
        }
    }
}

fn round_dim(v: f64) -> u32 {
    // Saturating cast is intended: dimensions are always well within u32.
    (v.round() as u32).max(1)
}

fn apply_size(img: &DynamicImage, mode: SizeMode, (tw, th): (u32, u32)) -> DynamicImage {
    if (tw, th) == (img.width(), img.height()) {
        return img.clone();
    }
    match mode {
        SizeMode::Crop { .. } => img.resize_to_fill(tw, th, FilterType::Lanczos3),
        _ => img.resize_exact(tw, th, FilterType::Lanczos3),
    }
}

fn encode(img: &DynamicImage, format: ImageFormat, quality: u8) -> Result<Vec<u8>, Error> {
    let mut buf = Vec::new();
    match format {
        ImageFormat::Jpeg => {
            let enc = JpegEncoder::new_with_quality(&mut buf, quality.clamp(1, 100));
            DynamicImage::ImageRgb8(img.to_rgb8()).write_with_encoder(enc)?;
        }
        ImageFormat::Png => {
            // "Best" is about 3.5 times slower for files only ~6% smaller.
            let enc = PngEncoder::new_with_quality(
                &mut buf,
                CompressionType::Default,
                PngFilter::Adaptive,
            );
            img.write_with_encoder(enc)?;
        }
        ImageFormat::WebP => {
            let enc = WebPEncoder::new_lossless(&mut buf);
            DynamicImage::ImageRgba8(img.to_rgba8()).write_with_encoder(enc)?;
        }
        ImageFormat::Gif => {
            DynamicImage::ImageRgba8(img.to_rgba8())
                .write_to(&mut Cursor::new(&mut buf), ImageFormat::Gif)?;
        }
        other => {
            let rgb = if img.color().has_alpha() {
                DynamicImage::ImageRgba8(img.to_rgba8())
            } else {
                DynamicImage::ImageRgb8(img.to_rgb8())
            };
            rgb.write_to(&mut Cursor::new(&mut buf), other)?;
        }
    }
    Ok(buf)
}

/// Encode under `limit` bytes: first lower JPEG quality, then shrink dimensions.
/// Returns the data, the final image and whether the limit was still exceeded.
fn encode_within(
    mut img: DynamicImage,
    format: ImageFormat,
    quality: u8,
    limit: u64,
) -> Result<(Vec<u8>, DynamicImage, bool), Error> {
    const MIN_QUALITY: u8 = 20;
    const MAX_ROUNDS: usize = 12;

    let lossy = format == ImageFormat::Jpeg;
    let quality = quality.clamp(MIN_QUALITY, 100);
    let mut smallest;
    for _ in 0..MAX_ROUNDS {
        let data = encode(&img, format, quality)?;
        if data.len() as u64 <= limit {
            return Ok((data, img, false));
        }
        smallest = data;
        if lossy {
            // Binary search the highest quality that still fits.
            let (mut lo, mut hi, mut best) = (MIN_QUALITY, quality - 1, None);
            while lo <= hi {
                let mid = lo + (hi - lo) / 2;
                let d = encode(&img, format, mid)?;
                if d.len() as u64 <= limit {
                    best = Some(d);
                    lo = mid + 1;
                } else {
                    smallest = d;
                    hi = mid - 1; // mid >= MIN_QUALITY > 0
                }
            }
            if let Some(d) = best {
                return Ok((d, img, false));
            }
        }
        if img.width() <= 16 || img.height() <= 16 {
            break; // can't usefully shrink further
        }
        // File size scales roughly with pixel count; aim a bit under the limit.
        let s = ((limit as f64 / smallest.len() as f64).sqrt() * 0.9).clamp(0.3, 0.9);
        let (w, h) = (
            round_dim(f64::from(img.width()) * s),
            round_dim(f64::from(img.height()) * s),
        );
        img = img.resize_exact(w, h, FilterType::Lanczos3);
    }
    // Best effort: smallest encoding of the final image.
    let data = encode(&img, format, if lossy { MIN_QUALITY } else { quality })?;
    let over = data.len() as u64 > limit;
    Ok((data, img, over))
}

fn extension(format: ImageFormat) -> &'static str {
    format.extensions_str().first().copied().unwrap_or("img")
}

pub fn output_path(input: &Path, format: ImageFormat, settings: &Settings) -> PathBuf {
    let dir = match &settings.out_dir {
        Some(d) => d.clone(),
        None => input.parent().unwrap_or(Path::new(".")).join("resized"),
    };
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    dir.join(format!("{stem}{}.{}", settings.suffix, extension(format)))
}

/// Decode an image, detecting its format from content rather than extension.
pub fn decode(input: &Path) -> Result<(DynamicImage, ImageFormat), Error> {
    let reader = ImageReader::open(input)?.with_guessed_format()?;
    let format = reader.format().unwrap_or(ImageFormat::Png);
    Ok((reader.decode()?, format))
}

/// An image resized and encoded in memory, not yet written anywhere.
pub struct Rendered {
    pub data: Vec<u8>,
    pub image: DynamicImage,
    pub format: ImageFormat,
    pub over_limit: bool,
}

/// Resize and encode `img` according to `settings`, without touching the disk.
pub fn render(
    img: &DynamicImage,
    in_format: ImageFormat,
    settings: &Settings,
    edits: &Edits,
) -> Result<Rendered, Error> {
    match edits.background {
        Some(method) => {
            let cutout = background::remove(img, method, &settings.background)?;
            render_cutout(&cutout, in_format, settings, edits)
        }
        None => render_cutout(img, in_format, settings, edits),
    }
}

/// Like [`render`], for an image whose background was already removed when
/// `edits.background` is set (e.g. with [`background::remove`], to reuse it
/// while other settings change).
pub fn render_cutout(
    img: &DynamicImage,
    in_format: ImageFormat,
    settings: &Settings,
    edits: &Edits,
) -> Result<Rendered, Error> {
    let img = edits.apply(img);
    let img = img.as_ref();
    let format = settings.output_format(in_format, edits);
    let dims = target_dims(
        img.width(),
        img.height(),
        settings.size,
        settings.no_upscale,
    );
    let resized = apply_size(img, settings.size, dims);
    let (data, image, over_limit) = match settings.max_bytes {
        Some(limit) => encode_within(resized, format, settings.quality, limit)?,
        None => (encode(&resized, format, settings.quality)?, resized, false),
    };
    Ok(Rendered {
        data,
        image,
        format,
        over_limit,
    })
}

/// A file size for people, e.g. "148 KB" or "2.3 MB".
pub fn human_size(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else {
        format!("{:.0} KB", b / 1024.0)
    }
}

pub fn format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Png => "PNG",
        ImageFormat::WebP => "WebP",
        ImageFormat::Gif => "GIF",
        ImageFormat::Bmp => "BMP",
        _ => "image",
    }
}

/// Resize one image according to `settings` and write it out.
pub fn process(input: &Path, settings: &Settings, edits: &Edits) -> Result<Outcome, Error> {
    if settings.keeps_file() && edits.is_identity() {
        return copy_unchanged(input, settings);
    }
    let (img, in_format) = decode(input)?;
    let output = output_path(input, settings.output_format(in_format, edits), settings);
    if output.canonicalize().ok().as_deref() == input.canonicalize().ok().as_deref() {
        return Err(Error::SameFile);
    }
    let rendered = render(&img, in_format, settings, edits)?;
    drop(img);

    if let Some(dir) = output.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&output, &rendered.data)?;

    Ok(Outcome {
        output,
        width: rendered.image.width(),
        height: rendered.image.height(),
        bytes: rendered.data.len() as u64,
        over_limit: rendered.over_limit,
    })
}

/// Copy the file as-is, without decoding or re-encoding it.
fn copy_unchanged(input: &Path, settings: &Settings) -> Result<Outcome, Error> {
    let reader = ImageReader::open(input)?.with_guessed_format()?;
    let format = reader.format().unwrap_or(ImageFormat::Png);
    let (width, height) = reader.into_dimensions()?;
    let output = output_path(input, format, settings);
    if output.canonicalize().ok().as_deref() == input.canonicalize().ok().as_deref() {
        return Err(Error::SameFile);
    }
    if let Some(dir) = output.parent() {
        fs::create_dir_all(dir)?;
    }
    let bytes = fs::copy(input, &output)?;
    Ok(Outcome {
        output,
        width,
        height,
        bytes,
        over_limit: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_settings_copy_the_file_untouched() {
        let dir = std::env::temp_dir().join(format!("zipix-copy-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("in.png");
        DynamicImage::ImageRgb8(image::RgbImage::from_pixel(30, 20, image::Rgb([9, 8, 7])))
            .save(&input)
            .unwrap();
        // Extra bytes after the PNG end: a re-encode would drop them, a copy keeps them.
        let mut original = fs::read(&input).unwrap();
        original.extend_from_slice(b"metadata");
        fs::write(&input, &original).unwrap();

        let settings = Settings {
            size: SizeMode::Original,
            format: OutputFormat::SameAsInput,
            ..Settings::default()
        };
        assert!(settings.keeps_file());
        let out = process(&input, &settings, &Edits::default()).unwrap();
        assert_eq!(fs::read(&out.output).unwrap(), original);
        assert_eq!((out.width, out.height), (30, 20));

        // Any edit means the pixels change, so the file is re-encoded.
        let mut edits = Edits::default();
        edits.flip_horizontal();
        let out = process(&input, &settings, &edits).unwrap();
        assert_ne!(fs::read(&out.output).unwrap(), original);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn fit_keeps_aspect() {
        let m = SizeMode::Fit {
            width: Some(1000),
            height: None,
        };
        assert_eq!(target_dims(4000, 3000, m, true), (1000, 750));
        let m = SizeMode::Fit {
            width: Some(1000),
            height: Some(500),
        };
        assert_eq!(target_dims(4000, 3000, m, true), (667, 500));
    }

    #[test]
    fn no_upscale_respected() {
        let m = SizeMode::Fit {
            width: Some(1000),
            height: None,
        };
        assert_eq!(target_dims(500, 400, m, true), (500, 400));
        assert_eq!(target_dims(500, 400, m, false), (1000, 800));
        assert_eq!(
            target_dims(500, 400, SizeMode::Percent(200), true),
            (500, 400)
        );
        assert_eq!(
            target_dims(
                200,
                100,
                SizeMode::Crop {
                    width: 400,
                    height: 400
                },
                true
            ),
            (100, 100)
        );
    }

    #[test]
    fn percent_and_exact() {
        assert_eq!(
            target_dims(800, 600, SizeMode::Percent(50), true),
            (400, 300)
        );
        assert_eq!(
            target_dims(600, 800, SizeMode::LongEdge(400), true),
            (300, 400)
        );
        assert_eq!(
            target_dims(
                800,
                600,
                SizeMode::Stretch {
                    width: 300,
                    height: 300
                },
                true
            ),
            (300, 300)
        );
    }

    fn pixels(img: &DynamicImage) -> Vec<u8> {
        img.to_rgb8().into_raw()
    }

    #[test]
    fn rotation_after_flip_matches_direct_transform() {
        // 3x2 image with a unique value per pixel.
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(3, 2, |x, y| {
            image::Rgb([(x + 3 * y) as u8, 0, 0])
        }));
        let mut e = Edits::default();
        e.flip_horizontal();
        e.rotate_cw();
        // Expected: flip first, then rotate.
        assert_eq!(pixels(&e.orient(&img)), pixels(&img.fliph().rotate90()));

        let mut e = Edits::default();
        e.flip_vertical();
        e.rotate_ccw();
        e.flip_horizontal();
        assert_eq!(
            pixels(&e.orient(&img)),
            pixels(&img.flipv().rotate270().fliph())
        );
    }

    #[test]
    fn straighten_keeps_size_and_fills_corners() {
        // Solid red image: after straightening every pixel must still be red
        // (no transparent or black corners leak in).
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            160,
            90,
            image::Rgb([200, 10, 10]),
        ));
        let out = straighten(&img, 17.0);
        assert_eq!((out.width(), out.height()), (160, 90));
        assert!(out.to_rgb8().pixels().all(|p| p.0 == [200, 10, 10]));
        // Zoom is 1 at 0° and grows with the angle.
        assert!((straighten_zoom(160.0, 90.0, 0.0) - 1.0).abs() < 1e-6);
        assert!(straighten_zoom(160.0, 90.0, 10.0) > 1.2);
    }

    #[test]
    fn straighten_rotates_clockwise() {
        // A horizontal line through the center, rotated clockwise, drops on
        // the right side and rises on the left.
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(200, 200, |_, y| {
            if (98..102).contains(&y) {
                image::Rgb([255, 255, 255])
            } else {
                image::Rgb([0, 0, 0])
            }
        }));
        let out = straighten(&img, 20.0).to_rgb8();
        let brightest_row = |x: u32| (0..200).max_by_key(|&y| out.get_pixel(x, y).0[0]).unwrap();
        assert!(brightest_row(170) > 110, "right side should be lower");
        assert!(brightest_row(30) < 90, "left side should be higher");
    }

    #[test]
    fn flip_mirrors_the_angle() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(40, 30, |x, y| {
            image::Rgb([(x * 6) as u8, (y * 8) as u8, 0])
        }));
        let mut e = Edits {
            angle: 12.0,
            ..Edits::default()
        };
        e.flip_horizontal();
        assert_eq!(
            pixels(&e.orient(&img)),
            pixels(&straighten(&img, 12.0).fliph())
        );
        // Quarter turns keep the angle.
        e.rotate_cw();
        assert!((e.angle + 12.0).abs() < 1e-6);
    }

    #[test]
    fn crop_follows_rotation_and_flip() {
        // Mark the top-left 2x1 corner red, crop exactly to it, then rotate/flip:
        // the crop must keep selecting only red pixels.
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(4, 2, |x, y| {
            if x < 2 && y == 0 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            }
        }));
        let mut e = Edits {
            crop: Some(Crop {
                x: 0.0,
                y: 0.0,
                w: 0.5,
                h: 0.5,
            }),
            ..Edits::default()
        };
        for step in 0..6 {
            match step % 3 {
                0 => e.rotate_cw(),
                1 => e.flip_horizontal(),
                _ => e.flip_vertical(),
            }
            let out = e.apply(&img);
            assert_eq!(out.width() * out.height(), 2, "step {step}");
            assert!(
                out.to_rgb8().pixels().all(|p| p.0 == [255, 0, 0]),
                "step {step}"
            );
        }
        for _ in 0..4 {
            e.rotate_ccw();
        }
        assert_eq!(e.apply(&img).to_rgb8().pixels().count(), 2);
    }

    #[test]
    fn end_to_end_with_size_limit() {
        let dir = std::env::temp_dir().join(format!("zipix-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("noise.png");
        let img = image::RgbImage::from_fn(800, 600, |x, y| {
            image::Rgb([((x * 7) ^ (y * 13)) as u8, (x * y) as u8, (x + y * 3) as u8])
        });
        img.save(&input).unwrap();

        let settings = Settings {
            size: SizeMode::Crop {
                width: 400,
                height: 400,
            },
            format: OutputFormat::Jpeg,
            max_bytes: Some(20_000),
            suffix: "_small".into(),
            ..Settings::default()
        };
        let out = process(&input, &settings, &Edits::default()).unwrap();
        assert!(out.bytes <= 20_000, "got {} bytes", out.bytes);
        assert!(!out.over_limit);
        assert_eq!(out.output, dir.join("resized/noise_small.jpg"));
        assert!(out.output.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
