//! Removing the background of a photo, three ways:
//!
//! - [`Background::Color`]: a plain backdrop (white sheet, green screen…), cleared
//!   from the edges inward. Instant, no extra dependencies.
//! - [`Background::Ai`]: a model run on this machine with
//!   [ONNX Runtime](https://onnxruntime.ai) (Core ML on macOS, DirectML on Windows),
//!   or [tract](https://github.com/sonos/tract) on Intel Macs, in two qualities (see
//!   [`AiModel`]). Needs the `ai` feature; the model is downloaded once, see
//!   [`download_model`].
//! - [`Background::Api`]: the [remove.bg](https://www.remove.bg) service. Needs the
//!   `api` feature and an API key; each photo is uploaded to remove.bg.
//!
//! Each gives a mask, the same size as the photo, that becomes its alpha channel.

use std::fs;
use std::path::PathBuf;

use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, ImageFormat, Luma, RgbaImage};

use crate::resize::Error;

/// How to find the background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Background {
    /// Clear the area touching the edges whose color is within `tolerance`
    /// (0–255) of `color`, or of the edges' most common color when `None`.
    Color {
        color: Option<[u8; 3]>,
        tolerance: u8,
    },
    /// A model on this machine (`ai` feature).
    Ai(AiModel),
    /// The remove.bg service (`api` feature).
    Api,
}

impl Background {
    /// A good starting tolerance for [`Background::Color`].
    pub const DEFAULT_TOLERANCE: u8 = 40;

    /// Clear the edges' own color, with the default tolerance.
    pub const AUTO_COLOR: Self = Self::Color {
        color: None,
        tolerance: Self::DEFAULT_TOLERANCE,
    };

    pub fn label(self) -> &'static str {
        match self {
            Self::Color { .. } => "Color",
            Self::Ai(_) => "AI",
            Self::Api => "remove.bg",
        }
    }
}

/// Which model [`Background::Ai`] runs: speed against precision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AiModel {
    /// U²-Net small (4.5 MB): about 5 times faster, softer around fine details.
    Fast,
    /// ISNet (170 MB): the most precise edges.
    #[default]
    Best,
}

impl AiModel {
    pub const ALL: [Self; 2] = [Self::Fast, Self::Best];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Best => "Best",
        }
    }

    /// The name used on the command line: `fast` or `best`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Best => "best",
        }
    }

    /// The model called `name` (`fast` or `best`, any case).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(name))
    }

    /// The network behind it.
    pub fn network(self) -> &'static str {
        match self {
            Self::Fast => "U²-Net small",
            Self::Best => "ISNet",
        }
    }

    /// Download size in bytes.
    pub fn bytes(self) -> u64 {
        self.spec().bytes
    }

    fn spec(self) -> &'static ModelSpec {
        match self {
            Self::Fast => &U2NETP,
            Self::Best => &ISNET,
        }
    }
}

// Only read by the `ai` feature.
#[cfg_attr(not(feature = "ai"), allow(dead_code))]
struct ModelSpec {
    file: &'static str,
    sha256: &'static str,
    bytes: u64,
    /// The square input side the model was exported for.
    side: usize,
    mean: [f32; 3],
    std: [f32; 3],
}

/// Both as published by rembg (github.com/danielgatis/rembg), Apache-2.0.
#[cfg_attr(not(feature = "ai"), allow(dead_code))]
const MODELS_URL: &str = "https://github.com/danielgatis/rembg/releases/download/v0.0.0/";

const ISNET: ModelSpec = ModelSpec {
    file: "isnet-general-use.onnx",
    sha256: "60920e99c45464f2ba57bee2ad08c919a52bbf852739e96947fbb4358c0d964a",
    bytes: 178_648_008,
    side: 1024,
    mean: [0.5, 0.5, 0.5],
    std: [1.0, 1.0, 1.0],
};

const U2NETP: ModelSpec = ModelSpec {
    file: "u2netp.onnx",
    sha256: "309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8",
    bytes: 4_574_861,
    side: 320,
    mean: [0.485, 0.456, 0.406],
    std: [0.229, 0.224, 0.225],
};

/// What background removal needs besides the photo.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// remove.bg API key. When `None`: the `REMOVE_BG_API_KEY` environment
    /// variable, then the key saved with [`store_api_key`].
    pub api_key: Option<String>,
    /// Ask remove.bg for a small, free preview (up to 0.25 megapixels) instead of
    /// a full-size result, which costs a credit.
    pub api_preview: bool,
}

/// Whether a format can keep the transparency of a removed background.
pub fn supports_transparency(format: ImageFormat) -> bool {
    matches!(format, ImageFormat::Png | ImageFormat::WebP)
}

/// The photo with its background made transparent (RGBA).
pub fn remove(
    img: &DynamicImage,
    method: Background,
    options: &Options,
) -> Result<DynamicImage, Error> {
    let mask = mask(img, method, options)?;
    Ok(apply_mask(img, &mask))
}

/// The foreground mask: 255 keeps a pixel, 0 clears it. Same size as `img`.
pub fn mask(img: &DynamicImage, method: Background, options: &Options) -> Result<GrayImage, Error> {
    match method {
        Background::Color { color, tolerance } => {
            let rgba = img.to_rgba8();
            let color = color.unwrap_or_else(|| border_color(&rgba));
            Ok(color_mask(&rgba, color, tolerance))
        }
        Background::Ai(model) => ai_mask(img, model),
        Background::Api => api_mask(img, options),
    }
}

/// Use `mask` (resized if needed) as the alpha channel, keeping any existing transparency.
pub fn apply_mask(img: &DynamicImage, mask: &GrayImage) -> DynamicImage {
    let mut rgba = img.to_rgba8();
    let resized;
    let mask = if mask.dimensions() == rgba.dimensions() {
        mask
    } else {
        resized = image::imageops::resize(mask, rgba.width(), rgba.height(), FilterType::Triangle);
        &resized
    };
    for (px, m) in rgba.pixels_mut().zip(mask.pixels()) {
        // Both are 0..=255, so the product divided by 255 is too.
        px.0[3] = (u16::from(px.0[3]) * u16::from(m.0[0]) / 255) as u8;
    }
    DynamicImage::ImageRgba8(rgba)
}

// ---- plain color -------------------------------------------------------------

/// The median color of the pixels on the image's edges.
pub fn border_color(img: &RgbaImage) -> [u8; 3] {
    let (w, h) = img.dimensions();
    let mut channels: [Vec<u8>; 3] = Default::default();
    let mut push = |x, y| {
        let p = img.get_pixel(x, y).0;
        for (c, v) in channels.iter_mut().zip(p) {
            c.push(v);
        }
    };
    for x in 0..w {
        push(x, 0);
        push(x, h - 1);
    }
    for y in 0..h {
        push(0, y);
        push(w - 1, y);
    }
    channels.map(|mut c| {
        let mid = c.len() / 2;
        *c.select_nth_unstable(mid).1
    })
}

/// Distance between two colors, scaled to 0–255.
fn distance(p: [u8; 4], c: [u8; 3]) -> f32 {
    let d: f32 = (0..3)
        .map(|i| (f32::from(p[i]) - f32::from(c[i])).powi(2))
        .sum();
    (d / 3.0).sqrt()
}

fn color_mask(img: &RgbaImage, color: [u8; 3], tolerance: u8) -> GrayImage {
    let (w, h) = img.dimensions();
    let (wu, hu) = (w as usize, h as usize);
    let tol = f32::from(tolerance);
    // Pixels a little beyond the tolerance, along the cut, fade out instead of a hard edge.
    let soft = (tol * 0.5).max(6.0);
    let dist: Vec<f32> = img.pixels().map(|p| distance(p.0, color)).collect();

    // Flood fill from the edges: only background connected to them is removed,
    // so the same color inside the subject stays.
    let mut background = vec![false; wu * hu];
    let mut stack: Vec<usize> = Vec::new();
    let seed = |i: usize, background: &mut [bool], stack: &mut Vec<usize>| {
        if !background[i] && dist[i] <= tol {
            background[i] = true;
            stack.push(i);
        }
    };
    for x in 0..wu {
        seed(x, &mut background, &mut stack);
        seed((hu - 1) * wu + x, &mut background, &mut stack);
    }
    for y in 0..hu {
        seed(y * wu, &mut background, &mut stack);
        seed(y * wu + wu - 1, &mut background, &mut stack);
    }
    while let Some(i) = stack.pop() {
        let (x, y) = (i % wu, i / wu);
        if x > 0 {
            seed(i - 1, &mut background, &mut stack);
        }
        if x + 1 < wu {
            seed(i + 1, &mut background, &mut stack);
        }
        if y > 0 {
            seed(i - wu, &mut background, &mut stack);
        }
        if y + 1 < hu {
            seed(i + wu, &mut background, &mut stack);
        }
    }

    GrayImage::from_fn(w, h, |x, y| {
        let (x, y) = (x as usize, y as usize);
        let i = y * wu + x;
        if background[i] {
            return Luma([0]);
        }
        let touches = (x > 0 && background[i - 1])
            || (x + 1 < wu && background[i + 1])
            || (y > 0 && background[i - wu])
            || (y + 1 < hu && background[i + wu]);
        if touches && dist[i] < tol + soft {
            // Within 0..=255 by construction.
            Luma([((dist[i] - tol) / soft * 255.0).clamp(0.0, 255.0) as u8])
        } else {
            Luma([255])
        }
    })
}

/// HTTP client using the system's TLS (no extra crypto library to build).
#[cfg(any(feature = "ai", feature = "api"))]
fn agent() -> ureq::Agent {
    use ureq::tls::{TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .build(),
        )
        .user_agent(concat!("zipix/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

// ---- AI model ----------------------------------------------------------------

/// The folder the models are kept in, e.g. `~/Library/Application Support/zipix/models`.
pub fn models_dir() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("zipix").join("models"))
}

/// Where Core ML keeps the models compiled for this Mac, in [`models_dir`].
fn coreml_cache_dir() -> Option<PathBuf> {
    Some(models_dir()?.join("coreml"))
}

/// Where a model is kept, in [`models_dir`].
pub fn model_path(model: AiModel) -> Option<PathBuf> {
    Some(models_dir()?.join(model.spec().file))
}

/// Delete a downloaded model, and what's left of an unfinished download.
/// Returns whether there was anything to delete. A model already loaded
/// keeps working until the program ends.
pub fn remove_model(model: AiModel) -> std::io::Result<bool> {
    let Some(path) = model_path(model) else {
        return Ok(false);
    };
    // Compiled copies of the models (macOS); rebuilt when next needed.
    if let Some(cache) = coreml_cache_dir() {
        match fs::remove_dir_all(cache) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let mut removed = false;
    for file in [path.with_extension("part"), path] {
        match fs::remove_file(&file) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

/// The model has been downloaded.
pub fn model_ready(model: AiModel) -> bool {
    model_path(model)
        .and_then(|p| fs::metadata(p).ok())
        .is_some_and(|m| m.len() == model.bytes())
}

#[cfg(feature = "ai")]
mod ai {
    use std::fs;
    use std::io::{Read, Write};
    use std::path::PathBuf;
    use std::sync::Mutex;

    use image::imageops::FilterType;
    use image::{DynamicImage, GrayImage};
    use sha2::{Digest, Sha256};

    use super::{AiModel, MODELS_URL, model_path, model_ready};
    use crate::resize::Error;

    static DOWNLOAD: Mutex<()> = Mutex::new(());

    fn err(e: impl std::fmt::Display) -> Error {
        Error::Background(e.to_string())
    }

    fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn load_failed(e: impl std::fmt::Display) -> Error {
        err(format!("couldn't load the background model: {e}"))
    }

    /// Download a model if it isn't there yet. `progress` gets the bytes
    /// received so far and the total.
    pub fn download_model(
        model: AiModel,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<PathBuf, Error> {
        let spec = model.spec();
        let path = model_path(model).ok_or_else(|| err("no data folder on this system"))?;
        let _one_at_a_time = lock(&DOWNLOAD);
        if model_ready(model) {
            return Ok(path);
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let failed =
            |e: &dyn std::fmt::Display| err(format!("couldn't download the background model: {e}"));
        let partial = path.with_extension("part");
        let mut response = super::agent()
            .get(&format!("{MODELS_URL}{}", spec.file))
            .call()
            .map_err(|e| failed(&e))?;
        let mut body = response
            .body_mut()
            .with_config()
            .limit(spec.bytes + 1)
            .reader();
        let mut file = fs::File::create(&partial)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0; 1 << 16];
        let mut done = 0;
        loop {
            let n = body.read(&mut buf).map_err(|e| failed(&e))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            done += n as u64;
            progress(done, spec.bytes);
        }
        file.sync_all()?;
        drop(file);
        let hash: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if hash != spec.sha256 {
            let _ = fs::remove_file(&partial);
            return Err(err("the downloaded background model is damaged; try again"));
        }
        fs::rename(&partial, &path)?;
        Ok(path)
    }

    pub fn ai_mask(img: &DynamicImage, model: AiModel) -> Result<GrayImage, Error> {
        let spec = model.spec();
        let size = spec.side;
        // Model inputs are small squares (320 or 1024), well within u32.
        let side = size as u32;
        let small = img.resize_exact(side, side, FilterType::Triangle).to_rgb8();
        // 1×3×side×side: one plane per channel.
        let plane = size * size;
        let mut input = vec![0.0; 3 * plane];
        for (i, p) in small.pixels().enumerate() {
            for c in 0..3 {
                input[c * plane + i] = (f32::from(p[c]) / 255.0 - spec.mean[c]) / spec.std[c];
            }
        }
        let values = engine::run(model, input)?;
        if values.len() < plane {
            return Err(err("the background model gave an unexpected result"));
        }
        let values = &values[..plane];
        let (lo, hi) = values
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        let range = (hi - lo).max(f32::EPSILON);
        let pixels: Vec<u8> = values
            .iter()
            // Normalized to 0..=1 first, so the cast stays within u8.
            .map(|&v| ((v - lo) / range * 255.0).round() as u8)
            .collect();
        let mask = GrayImage::from_raw(side, side, pixels)
            .ok_or_else(|| err("the background model gave an unexpected result"))?;
        Ok(image::imageops::resize(
            &mask,
            img.width(),
            img.height(),
            FilterType::Triangle,
        ))
    }

    /// ONNX Runtime, on the GPU or Neural Engine when there is one: Core ML on
    /// macOS, DirectML on Windows. Falls back to the CPU on its own.
    #[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
    mod engine {
        use std::sync::{Arc, Mutex};

        use ort::environment::Environment;
        use ort::ep::ExecutionProviderDispatch;
        use ort::session::Session;
        use ort::value::Tensor;

        use super::{AiModel, Error, download_model, err, load_failed, lock};

        struct Loaded {
            env: Option<Environment>,
            sessions: [Option<Arc<Mutex<Session>>>; 2],
        }

        static LOADED: Mutex<Loaded> = Mutex::new(Loaded {
            env: None,
            sessions: [None, None],
        });

        /// The accelerator to try first; ONNX Runtime keeps what it can't run on the CPU.
        fn providers() -> Vec<ExecutionProviderDispatch> {
            vec![
                #[cfg(target_os = "macos")]
                coreml(),
                #[cfg(windows)]
                ort::ep::DirectML::default().build(),
            ]
        }

        #[cfg(target_os = "macos")]
        fn coreml() -> ExecutionProviderDispatch {
            use ort::ep::coreml::{ComputeUnits, ModelFormat};
            // The older NeuralNetwork format: ISNet doesn't build as an ML Program,
            // and it is the faster of the two for U²-Net.
            let coreml = ort::ep::CoreML::default()
                .with_model_format(ModelFormat::NeuralNetwork)
                .with_compute_units(ComputeUnits::All);
            // The first load compiles the model for the Neural Engine (about 10 s
            // for Best); kept on disk, later loads take a fraction of a second.
            match super::super::coreml_cache_dir() {
                Some(dir) => coreml.with_model_cache_dir(dir.display()).build(),
                None => coreml.build(),
            }
        }

        fn load(
            env: &Environment,
            path: &std::path::Path,
            accelerated: bool,
        ) -> ort::Result<Session> {
            let mut builder = Session::builder(env)?;
            if !accelerated {
                return builder.commit_from_file(path);
            }
            // DirectML can't run nodes in parallel nor reuse memory patterns.
            #[cfg(windows)]
            {
                builder = builder
                    .with_parallel_execution(false)?
                    .with_memory_pattern(false)?;
            }
            builder
                .with_execution_providers(providers())?
                .commit_from_file(path)
        }

        fn session(model: AiModel) -> Result<Arc<Mutex<Session>>, Error> {
            let slot = model as usize;
            let mut loaded = lock(&LOADED);
            if let Some(s) = &loaded.sessions[slot] {
                return Ok(Arc::clone(s));
            }
            let path = download_model(model, &mut |_, _| {})?;
            let env = match &loaded.env {
                Some(env) => env.clone(),
                None => {
                    let env = ort::init()
                        .with_name("zipix")
                        .build()
                        .map_err(load_failed)?;
                    loaded.env = Some(env.clone());
                    env
                }
            };
            // If the GPU won't take the model, the CPU will.
            let session = load(&env, &path, true)
                .or_else(|_| load(&env, &path, false))
                .map_err(load_failed)?;
            let session = Arc::new(Mutex::new(session));
            loaded.sessions[slot] = Some(Arc::clone(&session));
            Ok(session)
        }

        /// Runs the model on a 1×3×side×side input; returns its first output.
        pub fn run(model: AiModel, input: Vec<f32>) -> Result<Vec<f32>, Error> {
            let session = session(model)?;
            let side = model.spec().side;
            let input = Tensor::from_array(([1, 3, side, side], input)).map_err(err)?;
            // One run at a time per model: the GPU is busy anyway, and on the CPU
            // a run already uses every core.
            let mut session = lock(&session);
            let outputs = session.run(ort::inputs![input]).map_err(err)?;
            let (_, values) = outputs[0].try_extract_tensor::<f32>().map_err(err)?;
            Ok(values.to_vec())
        }
    }

    /// tract (pure Rust, CPU) where ONNX Runtime has no ready-made build: Intel Macs.
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    mod engine {
        use std::sync::{Arc, Condvar, Mutex, Once};

        use tract_onnx::prelude::*;

        use super::{AiModel, Error, download_model, err, load_failed, lock};

        /// A run of the Best model needs about 1 GB of memory: at most this many at once.
        const MAX_BEST_RUNS: usize = 2;

        static PLANS: Mutex<[Option<Arc<TypedRunnableModel>>; 2]> = Mutex::new([None, None]);
        static RUNNING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());
        static THREADS: Once = Once::new();

        fn plan(model: AiModel) -> Result<Arc<TypedRunnableModel>, Error> {
            // Matrix products on every core: about twice as fast as tract's default.
            THREADS.call_once(|| {
                use tract_linalg::multithread::{Executor, set_default_executor};
                let n = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
                set_default_executor(Executor::multithread_with_name(n, "zipix-ai"));
            });
            let slot = model as usize;
            let mut plans = lock(&PLANS);
            if let Some(p) = &plans[slot] {
                return Ok(Arc::clone(p));
            }
            let path = download_model(model, &mut |_, _| {})?;
            let side = model.spec().side;
            let onnx = tract_onnx::onnx();
            let mut proto = onnx.proto_model_for_path(&path).map_err(load_failed)?;
            // U²-Net resizes with PyTorch's "half pixel" rule, which tract doesn't know;
            // for these upsamplings it is the same as ONNX's own.
            for node in proto.graph.iter_mut().flat_map(|g| g.node.iter_mut()) {
                for attr in &mut node.attribute {
                    if attr.name == "coordinate_transformation_mode"
                        && attr.s == b"pytorch_half_pixel"
                    {
                        attr.s = b"half_pixel".to_vec();
                    }
                }
            }
            let loaded = onnx
                .model_for_proto_model(&proto)
                .and_then(|m| m.with_input_fact(0, f32::fact([1, 3, side, side]).into()))
                .and_then(|m| m.into_optimized())
                .and_then(|m| m.into_runnable())
                .map_err(load_failed)?;
            plans[slot] = Some(Arc::clone(&loaded));
            Ok(loaded)
        }

        /// Holds one of the [`MAX_BEST_RUNS`] slots until dropped.
        struct Slot;

        impl Slot {
            fn take() -> Self {
                let (count, freed) = &RUNNING;
                let mut n = lock(count);
                while *n >= MAX_BEST_RUNS {
                    n = freed
                        .wait(n)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                *n += 1;
                Slot
            }
        }

        impl Drop for Slot {
            fn drop(&mut self) {
                let (count, freed) = &RUNNING;
                *lock(count) -= 1;
                freed.notify_one();
            }
        }

        /// Runs the model on a 1×3×side×side input; returns its first output.
        pub fn run(model: AiModel, input: Vec<f32>) -> Result<Vec<f32>, Error> {
            let plan = plan(model)?;
            let side = model.spec().side;
            let input = Tensor::from_shape(&[1, 3, side, side], &input).map_err(err)?;
            let output = {
                let _slot = (model == AiModel::Best).then(Slot::take);
                plan.run(tvec!(input.into())).map_err(err)?
            };
            let values = output[0].to_plain_array_view::<f32>().map_err(err)?;
            Ok(values.iter().copied().collect())
        }
    }
}

#[cfg(feature = "ai")]
use ai::ai_mask;
#[cfg(feature = "ai")]
pub use ai::download_model;

/// Download a model if it isn't there yet. `progress` gets the bytes
/// received so far and the total.
#[cfg(not(feature = "ai"))]
pub fn download_model(
    _model: AiModel,
    _progress: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf, Error> {
    Err(no_feature("ai"))
}

#[cfg(not(feature = "ai"))]
fn ai_mask(_img: &DynamicImage, _model: AiModel) -> Result<GrayImage, Error> {
    Err(no_feature("ai"))
}

#[cfg(not(all(feature = "ai", feature = "api")))]
fn no_feature(name: &str) -> Error {
    Error::Background(format!(
        "this build of zipix-core can't do that: enable its \"{name}\" feature"
    ))
}

// ---- remove.bg ---------------------------------------------------------------

/// Where [`store_api_key`] saves the remove.bg API key.
pub fn api_key_path() -> Option<PathBuf> {
    api_key_file()
}

/// Where the remove.bg key in use comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySource {
    /// The `REMOVE_BG_API_KEY` environment variable (it wins over a saved key).
    Env,
    /// The key saved with [`store_api_key`].
    Saved,
}

/// Where the remove.bg key comes from when none is given in [`Options`].
pub fn api_key_source() -> Option<KeySource> {
    if std::env::var("REMOVE_BG_API_KEY").is_ok_and(|k| !k.trim().is_empty()) {
        Some(KeySource::Env)
    } else {
        stored_api_key().map(|_| KeySource::Saved)
    }
}

fn api_key_file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("zipix").join("remove-bg-key"))
}

/// The remove.bg API key saved with [`store_api_key`], if any.
pub fn stored_api_key() -> Option<String> {
    let key = fs::read_to_string(api_key_file()?).ok()?;
    let key = key.trim();
    (!key.is_empty()).then(|| key.to_owned())
}

/// Save the remove.bg API key in the zipix config folder (readable only by
/// you on macOS and Linux). An empty key deletes it.
pub fn store_api_key(key: &str) -> std::io::Result<()> {
    let path =
        api_key_file().ok_or_else(|| std::io::Error::other("no config folder on this system"))?;
    let key = key.trim();
    if key.is_empty() {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&path, key)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(feature = "api")]
fn api_key(options: &Options) -> Option<String> {
    options
        .api_key
        .clone()
        .filter(|k| !k.trim().is_empty())
        .or_else(|| {
            std::env::var("REMOVE_BG_API_KEY")
                .ok()
                .filter(|k| !k.trim().is_empty())
        })
        .or_else(stored_api_key)
}

#[cfg(feature = "api")]
fn api_mask(img: &DynamicImage, options: &Options) -> Result<GrayImage, Error> {
    use std::io::Cursor;
    use ureq::unversioned::multipart::{Form, Part};

    const API_URL: &str = "https://api.remove.bg/v1.0/removebg";
    // remove.bg takes up to 50 megapixels; stay well below to keep uploads quick.
    const API_MAX_SIDE: u32 = 5000;
    const API_PREVIEW_SIDE: u32 = 1000;

    let err = |e: &dyn std::fmt::Display| Error::Background(format!("remove.bg: {e}"));
    let key = api_key(options).ok_or_else(|| {
        Error::Background(
            "remove.bg needs an API key (get one at remove.bg/api): set REMOVE_BG_API_KEY or save it in zipix"
                .into(),
        )
    })?;

    let side = if options.api_preview {
        API_PREVIEW_SIDE
    } else {
        API_MAX_SIDE
    };
    let upload = if img.width().max(img.height()) > side {
        img.resize(side, side, FilterType::Triangle)
    } else {
        img.clone()
    };
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut Cursor::new(&mut jpeg), 92)
        .encode_image(&DynamicImage::ImageRgb8(upload.to_rgb8()))?;

    let size = if options.api_preview {
        "preview"
    } else {
        "auto"
    };
    let part = Part::bytes(&jpeg)
        .file_name("photo.jpg")
        .mime_str("image/jpeg")
        .map_err(|e| err(&e))?;
    let form = Form::new()
        .part("image_file", part)
        .text("size", size)
        .text("format", "png");
    let mut response = agent()
        .post(API_URL)
        .config()
        .http_status_as_error(false)
        .build()
        .header("X-Api-Key", key.trim())
        .send(form)
        .map_err(|e| err(&e))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(128 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| err(&e))?;
    if status != 200 {
        let detail = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v["errors"][0]["title"].as_str().map(str::to_owned));
        let message = match (status, detail) {
            (403, _) => "the API key was refused".to_owned(),
            (402, _) => "no credits left on this account".to_owned(),
            (429, _) => "too many requests, try again in a minute".to_owned(),
            (_, Some(d)) => d,
            (s, None) => format!("request failed (HTTP {s})"),
        };
        return Err(err(&message));
    }
    let cutout = image::load_from_memory_with_format(&body, ImageFormat::Png)?.to_rgba8();
    let alpha = GrayImage::from_fn(cutout.width(), cutout.height(), |x, y| {
        Luma([cutout.get_pixel(x, y).0[3]])
    });
    Ok(if alpha.dimensions() == (img.width(), img.height()) {
        alpha
    } else {
        image::imageops::resize(&alpha, img.width(), img.height(), FilterType::Triangle)
    })
}

#[cfg(not(feature = "api"))]
fn api_mask(_img: &DynamicImage, _options: &Options) -> Result<GrayImage, Error> {
    Err(no_feature("api"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A dark square on a light, slightly noisy backdrop, with a light hole
    /// inside it that must stay.
    fn sample() -> RgbaImage {
        RgbaImage::from_fn(60, 40, |x, y| {
            let inside = (15..45).contains(&x) && (10..30).contains(&y);
            let hole = (28..32).contains(&x) && (18..22).contains(&y);
            if inside && !hole {
                Rgba([30, 60, 90, 255])
            } else {
                let n = ((x * 7 + y * 3) % 5) as u8;
                Rgba([240 + n, 242, 238 + n, 255])
            }
        })
    }

    #[test]
    fn model_names_round_trip() {
        for m in AiModel::ALL {
            assert_eq!(AiModel::from_name(m.name()), Some(m));
        }
        assert_eq!(AiModel::from_name("BEST"), Some(AiModel::Best));
        assert_eq!(AiModel::from_name("huge"), None);
    }

    #[test]
    fn finds_the_backdrop_color() {
        let [r, g, b] = border_color(&sample());
        assert!(r >= 240 && g == 242 && b >= 238);
    }

    #[test]
    fn clears_only_background_touching_the_edges() {
        let img = DynamicImage::ImageRgba8(sample());
        let out = remove(&img, Background::AUTO_COLOR, &Options::default())
            .unwrap()
            .to_rgba8();
        assert_eq!(out.get_pixel(0, 0).0[3], 0);
        assert_eq!(out.get_pixel(59, 39).0[3], 0);
        assert_eq!(out.get_pixel(20, 15).0[3], 255);
        // The light hole is enclosed by the subject: kept.
        assert_eq!(out.get_pixel(30, 20).0[3], 255);
    }

    #[test]
    fn mask_is_resized_to_the_image() {
        let img = DynamicImage::ImageRgba8(sample());
        let mask = GrayImage::from_pixel(6, 4, Luma([0]));
        let out = apply_mask(&img, &mask).to_rgba8();
        assert_eq!(out.dimensions(), (60, 40));
        assert!(out.pixels().all(|p| p.0[3] == 0));
    }
}
