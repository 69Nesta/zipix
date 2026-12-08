//! The main window: preview with edit tools, filmstrip and export settings.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::{DynamicImage, ImageFormat};

use crate::picker;
use crate::preset::{self, Preset, Values};
use crate::resize::{self, Crop, Edits, MAX_ANGLE, OutputFormat, Settings, SizeMode, human_size};
use zipix_core::background::{self, AiModel, Background};

/// Longest side of the on-screen preview (sharp on 2x displays).
const PREVIEW_MAX: u32 = 2048;
const THUMB_MAX: u32 = 240;
/// Wait this long after a settings change before re-rendering the preview.
const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(180);
/// Shorter wait in crop mode, where only the screen-sized image is redrawn.
const CROP_DEBOUNCE: Duration = Duration::from_millis(40);
/// Smallest crop, as a fraction of the image side.
const MIN_CROP: f32 = 0.02;
/// Space around the image in crop mode, in pixels.
const CROP_PAD: f32 = 28.0;
/// Space around the preview when it fits the window, in pixels.
const VIEW_PAD: f32 = 24.0;
/// Closest zoom, in image pixels per screen pixel (800%).
const MAX_ZOOM: f32 = 8.0;
/// Zoom change of one step (keys, buttons, a mouse wheel notch).
const ZOOM_STEP: f32 = 1.25;

actions!(
    zipix,
    [
        SelectPrev,
        SelectNext,
        RemoveSelected,
        RotateLeft,
        RotateRight,
        ExitCrop,
        ZoomIn,
        ZoomOut,
        ZoomFit,
        ZoomActual,
        AddPhotos,
        AddFolder,
        ExportSelected,
        ExportAll,
        ToggleExportSettings,
        ToggleCrop,
        ToggleBackground,
        ToggleOriginal,
        ResetEdits,
        ClearAll
    ]
);

const CONTEXT: &str = "Zipix";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", SelectPrev, Some(CONTEXT)),
        KeyBinding::new("right", SelectNext, Some(CONTEXT)),
        KeyBinding::new("backspace", RemoveSelected, Some(CONTEXT)),
        KeyBinding::new("delete", RemoveSelected, Some(CONTEXT)),
        KeyBinding::new("cmd-[", RotateLeft, Some(CONTEXT)),
        KeyBinding::new("cmd-]", RotateRight, Some(CONTEXT)),
        KeyBinding::new("escape", ExitCrop, Some(CONTEXT)),
        KeyBinding::new("enter", ExitCrop, Some(CONTEXT)),
        KeyBinding::new("cmd-=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("cmd-+", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("cmd--", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("cmd-0", ZoomFit, Some(CONTEXT)),
        KeyBinding::new("cmd-1", ZoomActual, Some(CONTEXT)),
        KeyBinding::new("cmd-o", AddPhotos, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-o", AddFolder, Some(CONTEXT)),
        KeyBinding::new("cmd-e", ExportSelected, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-e", ExportAll, Some(CONTEXT)),
        KeyBinding::new("cmd-alt-s", ToggleExportSettings, Some(CONTEXT)),
        KeyBinding::new("cmd-k", ToggleCrop, Some(CONTEXT)),
        KeyBinding::new("cmd-b", ToggleBackground, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-b", ToggleOriginal, Some(CONTEXT)),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModeKind {
    Fit,
    LongEdge,
    Percent,
    Crop,
    Stretch,
    Original,
}

impl ModeKind {
    const ALL: [(Self, &'static str); 6] = [
        (Self::Fit, "Width & height"),
        (Self::LongEdge, "Long edge"),
        (Self::Percent, "Percentage"),
        (Self::Crop, "Exact size (crop)"),
        (Self::Stretch, "Exact size (stretch)"),
        (Self::Original, "Don't resize"),
    ];
}

/// Aspect ratio constraint for the crop tool.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Aspect {
    Free,
    Original,
    Square,
    R4x3,
    R3x2,
    R16x9,
    /// The exact export size ("Exact size (crop)"), so the frame shows what is kept.
    Output {
        width: u32,
        height: u32,
    },
}

impl Aspect {
    const ALL: [(Self, &'static str); 6] = [
        (Self::Free, "Free"),
        (Self::Original, "Original"),
        (Self::Square, "1:1"),
        (Self::R4x3, "4:3"),
        (Self::R3x2, "3:2"),
        (Self::R16x9, "16:9"),
    ];

    /// Width/height ratio in pixels for an image of `w`×`h`; landscape ratios
    /// turn portrait on portrait images.
    fn ratio(self, w: f32, h: f32) -> Option<f32> {
        let r = match self {
            Self::Free => return None,
            Self::Original => return Some(w / h),
            // Pixel sizes are far below f32's exact-integer limit.
            #[allow(clippy::cast_precision_loss)]
            Self::Output { width, height } => return Some(width as f32 / height as f32),
            Self::Square => 1.0,
            Self::R4x3 => 4.0 / 3.0,
            Self::R3x2 => 3.0 / 2.0,
            Self::R16x9 => 16.0 / 9.0,
        };
        Some(if h > w { 1.0 / r } else { r })
    }
}

/// Which part of the crop frame is being dragged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    Move,
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

impl Handle {
    fn is_corner(self) -> bool {
        matches!(self, Self::NE | Self::NW | Self::SE | Self::SW)
    }

    fn cursor(self) -> CursorStyle {
        match self {
            Self::Move => CursorStyle::OpenHand,
            Self::N | Self::S => CursorStyle::ResizeUpDown,
            Self::E | Self::W => CursorStyle::ResizeLeftRight,
            Self::NW | Self::SE => CursorStyle::ResizeUpLeftDownRight,
            Self::NE | Self::SW => CursorStyle::ResizeUpRightDownLeft,
        }
    }

    /// Position on the frame, as fractions of its width and height.
    fn anchor(self) -> (f32, f32) {
        match self {
            Self::Move => (0.5, 0.5),
            Self::N => (0.5, 0.0),
            Self::S => (0.5, 1.0),
            Self::E => (1.0, 0.5),
            Self::W => (0.0, 0.5),
            Self::NE => (1.0, 0.0),
            Self::NW => (0.0, 0.0),
            Self::SE => (1.0, 1.0),
            Self::SW => (0.0, 1.0),
        }
    }
}

#[derive(Clone, Copy)]
struct CropDrag {
    handle: Handle,
    start: Point<Pixels>,
    rect: Crop,
    /// On-screen size of the whole image, to convert mouse deltas to fractions.
    view: (f32, f32),
}

enum Status {
    Idle,
    Exporting,
    Done(resize::Outcome),
    Failed(String),
}

struct Meta {
    width: u32,
    height: u32,
    bytes: u64,
}

struct Photo {
    path: PathBuf,
    /// Small decoded copy, re-edited to refresh the thumbnail.
    thumb_src: Option<Arc<DynamicImage>>,
    thumb: Option<Arc<RenderImage>>,
    meta: Option<Meta>,
    load_error: Option<String>,
    edits: Edits,
    /// The thumbnail source with its background removed, and how.
    thumb_cutout: Option<(Background, Arc<DynamicImage>)>,
    status: Status,
}

struct PreviewInfo {
    width: u32,
    height: u32,
    bytes: u64,
    format: ImageFormat,
    over_limit: bool,
    /// The file will be copied as-is.
    copied: bool,
}

/// The decoded original of the selected photo, reused while settings change.
#[derive(Clone)]
struct Source {
    path: PathBuf,
    image: Arc<DynamicImage>,
    /// Screen-sized copy of the original.
    display: Arc<DynamicImage>,
    format: ImageFormat,
    before: Arc<RenderImage>,
    /// The original with its background removed, kept while other settings change.
    cutout: Option<Cutout>,
}

#[derive(Clone)]
struct Cutout {
    method: Background,
    image: Arc<DynamicImage>,
    /// Screen-sized copy.
    display: Arc<DynamicImage>,
}

struct Rendered {
    source: Source,
    /// The export result; skipped in crop mode, where only `oriented` is shown.
    after: Option<Arc<RenderImage>>,
    /// Rotated/flipped but uncropped, for the crop tool.
    oriented: Arc<RenderImage>,
    info: Option<PreviewInfo>,
    /// The export result at full resolution, for zooming in.
    after_src: Option<Arc<DynamicImage>>,
}

#[derive(Default)]
struct Preview {
    path: Option<PathBuf>,
    before: Option<Arc<RenderImage>>,
    after: Option<Arc<RenderImage>>,
    oriented: Option<Arc<RenderImage>>,
    info: Option<PreviewInfo>,
    error: Option<String>,
    busy: bool,
    generation: u64,
    /// The export result at full resolution, and the same as a texture once zoomed in.
    after_src: Option<Arc<DynamicImage>>,
    after_full: Option<Arc<RenderImage>>,
    /// The original as a full-resolution texture, once zoomed in.
    before_full: Option<Arc<RenderImage>>,
    /// Full-resolution textures being made: (before, after).
    full_pending: (bool, bool),
}

/// A zoomed-in view of the preview. Relative to "fit", so before and after
/// (which can have different resolutions) show the same area.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Zoom {
    /// Multiple of the fitting scale, above 1.
    factor: f32,
    /// The image point at the center of the view, 0..1 on each axis.
    cx: f32,
    cy: f32,
}

/// Where the shown image is laid out in the preview area, in pixels.
struct ViewLayout {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    /// Screen pixels per image pixel at "fit".
    fit: f32,
}

pub struct Zipix {
    focus: FocusHandle,
    photos: Vec<Photo>,
    selected: Option<usize>,
    show_before: bool,
    source: Option<Source>,
    preview: Preview,
    /// Images no longer shown; their GPU textures are freed on the next frame.
    garbage: Vec<Arc<RenderImage>>,

    crop_mode: bool,
    aspect: Aspect,
    drag: Option<CropDrag>,
    /// Bounds of the crop canvas from the last frame.
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,

    mode: ModeKind,
    use_width: bool,
    use_height: bool,
    no_upscale: bool,
    limit_size: bool,
    format: OutputFormat,
    width: Entity<InputState>,
    height: Entity<InputState>,
    edge: Entity<InputState>,
    max_kb: Entity<InputState>,
    suffix: Entity<InputState>,
    percent: Entity<SliderState>,
    quality: Entity<SliderState>,
    /// Straightening angle, shown in crop mode.
    straighten: Entity<SliderState>,

    /// Show the background removal bar.
    bg_bar: bool,
    /// Tolerance of the plain-color background removal.
    bg_tolerance: Entity<SliderState>,
    /// remove.bg API key.
    api_key: Entity<InputState>,
    /// Bytes received and total, while the AI model downloads.
    model_download: Option<(u64, u64)>,
    /// The AI quality used when choosing AI.
    ai_model: AiModel,
    /// The preview being rendered includes removing the background (the slow part).
    removing_bg: bool,
    bg_notice: Option<String>,

    /// Built-in presets first, then the user's.
    presets: Vec<Preset>,
    /// Show every export setting, not just the preset list.
    show_custom: bool,
    preset_name: Entity<InputState>,
    preset_error: Option<String>,

    exporting: usize,
    /// Show the export settings panel on the right.
    show_sidebar: bool,

    /// `None` fits the photo in the window.
    zoom: Option<Zoom>,
    /// A drag moving the zoomed view: where it started, and the view then.
    pan: Option<(Point<Pixels>, Zoom)>,
    /// Device pixels per screen pixel, from the last frame.
    scale_factor: f32,

    _subscriptions: Vec<Subscription>,
}

impl Zipix {
    pub fn new(initial: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut number = |value: &'static str, max: f64| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .step(1.0)
                    .min(1.0)
                    .max(max)
            })
        };
        let width = number("1920", 20_000.0);
        let height = number("1080", 20_000.0);
        let edge = number("2048", 20_000.0);
        let max_kb = number("500", 1_000_000.0);
        let suffix = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. _web"));
        let percent = cx.new(|_| {
            SliderState::new()
                .min(1.0)
                .max(200.0)
                .step(1.0)
                .default_value(50.0)
        });
        let quality = cx.new(|_| {
            SliderState::new()
                .min(1.0)
                .max(100.0)
                .step(1.0)
                .default_value(95.0)
        });
        let preset_name = cx.new(|cx| InputState::new(window, cx).placeholder("Preset name"));

        let straighten = cx.new(|_| {
            SliderState::new()
                .min(-MAX_ANGLE)
                .max(MAX_ANGLE)
                .step(0.1)
                .default_value(0.0)
        });

        let bg_tolerance = cx.new(|_| {
            SliderState::new()
                .min(1.0)
                .max(150.0)
                .step(1.0)
                .default_value(f32::from(Background::DEFAULT_TOLERANCE))
        });
        let api_key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("remove.bg API key")
                .default_value(background::stored_api_key().unwrap_or_default())
        });

        let mut subs = Vec::new();
        subs.push(
            cx.subscribe(&bg_tolerance, |this, _, ev: &SliderEvent, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
                let Some(i) = this.selected else { return };
                // The slider's range is 1..=150, well within u8.
                let tolerance = v.end().round().clamp(1.0, 150.0) as u8;
                if let Some(Background::Color { tolerance: t, .. }) =
                    &mut this.photos[i].edits.background
                    && *t != tolerance
                {
                    *t = tolerance;
                    this.refresh_preview(true, cx);
                }
                cx.notify();
            }),
        );
        subs.push(cx.subscribe(&straighten, |this, _, ev: &SliderEvent, cx| {
            let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
            let Some(i) = this.selected.filter(|_| this.crop_mode) else {
                return;
            };
            let angle = v.end().clamp(-MAX_ANGLE, MAX_ANGLE);
            if (this.photos[i].edits.angle - angle).abs() > f32::EPSILON {
                this.photos[i].edits.angle = angle;
                this.refresh_preview(true, cx);
            }
            if matches!(ev, SliderEvent::Release(_)) {
                this.update_thumb(i);
            }
            cx.notify();
        }));
        for input in [&width, &height, &edge, &max_kb] {
            subs.push(cx.subscribe(input, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.settings_changed(cx);
                }
            }));
        }
        // The suffix is part of a preset; re-render to update which one is active.
        subs.push(cx.subscribe(&suffix, |_, _, _: &InputEvent, cx| cx.notify()));
        for slider in [&percent, &quality] {
            subs.push(cx.subscribe(slider, |this, _, _: &SliderEvent, cx| {
                this.settings_changed(cx)
            }));
        }

        let focus = cx.focus_handle();
        focus.focus(window, cx);

        let mut this = Self {
            focus,
            photos: Vec::new(),
            selected: None,
            show_before: false,
            source: None,
            preview: Preview::default(),
            garbage: Vec::new(),
            crop_mode: false,
            aspect: Aspect::Free,
            drag: None,
            canvas_bounds: Rc::default(),
            // The "Original" preset: keep every photo as it is.
            mode: ModeKind::Original,
            use_width: true,
            use_height: false,
            no_upscale: true,
            limit_size: false,
            format: OutputFormat::SameAsInput,
            width,
            height,
            edge,
            max_kb,
            suffix,
            percent,
            quality,
            straighten,
            bg_bar: false,
            bg_tolerance,
            api_key,
            show_sidebar: true,
            model_download: None,
            ai_model: AiModel::default(),
            removing_bg: false,
            bg_notice: None,
            presets: preset::all(),
            show_custom: false,
            preset_name,
            preset_error: None,
            exporting: 0,
            zoom: None,
            pan: None,
            scale_factor: 2.0,
            _subscriptions: subs,
        };
        this.add_paths(initial, cx);
        #[cfg(feature = "screenshots")]
        this.screenshot_state(window, cx);
        this
    }

    /// Puts the window in the state of one README screenshot, named by the
    /// `ZIPIX_SCREENSHOT` variable. Used by `scripts/screenshots.sh` with the
    /// photos from `examples/demo_photos.rs`.
    #[cfg(feature = "screenshots")]
    fn screenshot_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let web = self.presets.iter().position(|p| p.name == "Web");
        let state = std::env::var("ZIPIX_SCREENSHOT").unwrap_or_default();
        if self.photos.len() < 5 {
            return;
        }
        match state.as_str() {
            "main" => {
                if let Some(web) = web {
                    self.apply_preset(web, window, cx);
                }
            }
            "crop" => {
                self.select(2, cx);
                self.photos[2].edits.angle = 4.0;
                self.photos[2].edits.crop = Some(Crop {
                    x: 0.15,
                    y: 0.14,
                    w: 0.68,
                    h: 0.68,
                });
                self.aspect = Aspect::R3x2;
                self.crop_mode = true;
                self.straighten
                    .update(cx, |s, cx| s.set_value(4.0, window, cx));
                self.update_thumb(2);
                self.refresh_preview(false, cx);
            }
            "settings" => cx.defer(crate::settings_window::open),
            "background" => {
                // A photo named like "mug…" if there is one, with the AI method.
                let i = self
                    .photos
                    .iter()
                    .position(|p| {
                        p.path
                            .file_name()
                            .is_some_and(|n| n.to_string_lossy().starts_with("mug"))
                    })
                    .unwrap_or(0);
                self.select(i, cx);
                self.bg_bar = true;
                self.photos[i].edits.background = Some(Background::Ai(self.ai_model));
                self.refresh_preview(false, cx);
            }
            "zoom" => {
                self.select(3, cx);
                self.zoom = Some(Zoom {
                    factor: 3.0,
                    cx: 0.62,
                    cy: 0.45,
                });
            }
            "export" => {
                if let Some(web) = web {
                    self.apply_preset(web, window, cx);
                }
                self.select(4, cx);
                let dir = self.photos[0].path.with_file_name("resized");
                self.export((0..self.photos.len()).collect(), dir, cx);
            }
            _ => {}
        }
    }

    fn busy(&self) -> bool {
        self.exporting > 0
    }

    fn current(&self) -> Option<&Photo> {
        self.selected.and_then(|i| self.photos.get(i))
    }

    // ---- photos --------------------------------------------------------------

    fn add_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        let mut files = Vec::new();
        for p in paths {
            if p.is_dir() {
                files.extend(resize::images_in_dir(&p).unwrap_or_default());
            } else if resize::is_supported(&p) {
                files.push(p);
            }
        }
        for path in files {
            if self.photos.iter().any(|ph| ph.path == path) {
                continue;
            }
            self.photos.push(Photo {
                path: path.clone(),
                thumb_src: None,
                thumb: None,
                meta: None,
                load_error: None,
                edits: Edits::default(),
                thumb_cutout: None,
                status: Status::Idle,
            });
            self.load_thumbnail(path, cx);
        }
        if self.selected.is_none() && !self.photos.is_empty() {
            self.select(0, cx);
        }
        cx.notify();
    }

    /// Add files opened from Finder ("Open With") and show the first one.
    pub fn open_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let first = paths.first().cloned();
        self.add_paths(paths, cx);
        if let Some(i) = first.and_then(|p| self.photos.iter().position(|ph| ph.path == p)) {
            self.select(i, cx);
        }
    }

    fn load_thumbnail(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let result = cx
                .background_spawn(async move {
                    let bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                    let (img, _) = resize::decode(&p).map_err(|e| e.to_string())?;
                    let meta = Meta {
                        width: img.width(),
                        height: img.height(),
                        bytes,
                    };
                    let small = img.thumbnail(THUMB_MAX, THUMB_MAX);
                    Ok::<_, String>((to_render_image(&small), Arc::new(small), meta))
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(i) = this.photos.iter().position(|ph| ph.path == path) else {
                    return;
                };
                match result {
                    Ok((thumb, small, meta)) => {
                        let photo = &mut this.photos[i];
                        photo.thumb_src = Some(small);
                        photo.meta = Some(meta);
                        photo.thumb = Some(thumb);
                        if !photo.edits.is_identity() {
                            this.update_thumb(i);
                        }
                        if this.crop_mode && this.selected == Some(i) {
                            this.match_output_crop(cx);
                        }
                    }
                    Err(e) => this.photos[i].load_error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Re-derive a thumbnail from its small source with the photo's edits.
    fn update_thumb(&mut self, i: usize) {
        let Some(photo) = self.photos.get_mut(i) else {
            return;
        };
        // The background shows as removed once the preview has computed it.
        let src = match (&photo.thumb_cutout, photo.edits.background) {
            (Some((method, cut)), Some(want)) if *method == want => Some(cut),
            _ => photo.thumb_src.as_ref(),
        };
        if let Some(src) = src {
            let new = to_render_image(&photo.edits.apply(src));
            self.garbage.extend(photo.thumb.replace(new));
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.photos.len() || self.selected == Some(index) {
            return;
        }
        self.finish_crop(cx);
        self.selected = Some(index);
        self.refresh_preview(false, cx);
    }

    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.busy() || index >= self.photos.len() {
            return;
        }
        self.crop_mode = false;
        let photo = self.photos.remove(index);
        self.garbage.extend(photo.thumb);
        self.selected = match self.selected {
            _ if self.photos.is_empty() => None,
            Some(s) if s > index => Some(s - 1),
            Some(s) => Some(s.min(self.photos.len() - 1)),
            None => None,
        };
        self.refresh_preview(false, cx);
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.crop_mode = false;
        self.garbage
            .extend(self.photos.drain(..).filter_map(|p| p.thumb));
        self.selected = None;
        self.refresh_preview(false, cx);
    }

    fn on_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.selected.and_then(|i| i.checked_sub(1)) {
            self.select(i, cx);
        }
    }

    fn on_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.selected {
            self.select(i + 1, cx);
        }
    }

    fn on_remove(&mut self, _: &RemoveSelected, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.selected {
            self.remove(i, cx);
        }
    }

    /// Open a native picker; `apply` receives the chosen paths.
    fn prompt(
        &mut self,
        directories: bool,
        multiple: bool,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Context<Self>) + 'static,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update(cx, |this, cx| {
                    apply(this, paths, cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    // ---- edits ---------------------------------------------------------------

    /// Change the selected photo's edits, then refresh its thumbnail and preview.
    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Edits)) {
        if self.busy() {
            return;
        }
        let Some(i) = self.selected else { return };
        change(&mut self.photos[i].edits);
        self.update_thumb(i);
        self.refresh_preview(false, cx);
    }

    fn on_rotate_left(&mut self, _: &RotateLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, Edits::rotate_ccw);
    }

    fn on_rotate_right(&mut self, _: &RotateRight, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(cx, Edits::rotate_cw);
    }

    fn on_exit_crop(&mut self, _: &ExitCrop, _: &mut Window, cx: &mut Context<Self>) {
        self.finish_crop(cx);
    }

    /// Full-resolution size of the selected photo after rotation.
    fn oriented_dims(&self) -> Option<(f32, f32)> {
        let photo = self.current()?;
        let m = photo.meta.as_ref()?;
        let (w, h) = photo.edits.oriented_dims(m.width, m.height);
        // Image sides are far below f32's exact-integer limit.
        #[allow(clippy::cast_precision_loss)]
        Some((w as f32, h as f32))
    }

    /// The exact export size when it crops, e.g. 1080×1350 for "Instagram 4:5".
    fn output_aspect(&self, cx: &App) -> Option<Aspect> {
        match self.settings(cx).size {
            SizeMode::Crop { width, height } => Some(Aspect::Output { width, height }),
            _ => None,
        }
    }

    /// Aspect choices for the crop tool, the export size first when it crops.
    fn aspect_options(&self, cx: &App) -> Vec<(Aspect, SharedString)> {
        let output = self.output_aspect(cx).map(|a| {
            let Aspect::Output { width, height } = a else {
                unreachable!()
            };
            (a, SharedString::from(format!("Export {width}×{height}")))
        });
        output
            .into_iter()
            .chain(
                Aspect::ALL
                    .iter()
                    .map(|(a, l)| (*a, SharedString::from(*l))),
            )
            .collect()
    }

    /// When exporting to an exact size, lock the crop frame to its shape and
    /// center it, unless the crop already has that shape (the user framed it).
    fn match_output_crop(&mut self, cx: &mut Context<Self>) {
        let Some(Aspect::Output { width, height }) = self.output_aspect(cx) else {
            if matches!(self.aspect, Aspect::Output { .. }) {
                self.aspect = Aspect::Free;
            }
            return;
        };
        self.aspect = Aspect::Output { width, height };
        let Some((w, h)) = self.oriented_dims() else {
            // Size not known yet; called again once the photo is loaded.
            return;
        };
        // Pixel sizes are far below f32's exact-integer limit.
        #[allow(clippy::cast_precision_loss)]
        let ratio = width as f32 / height as f32;
        let current = self
            .current()
            .and_then(|p| p.edits.crop)
            .map(|c| c.w * w / (c.h * h));
        if current.is_none_or(|r| (r / ratio - 1.0).abs() > 0.005) {
            self.set_aspect(self.aspect, cx);
        }
    }

    fn toggle_crop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.crop_mode {
            self.finish_crop(cx);
        } else if let Some(angle) = self.current().map(|p| p.edits.angle)
            && !self.busy()
        {
            self.match_output_crop(cx);
            self.crop_mode = true;
            self.show_before = false;
            self.zoom = None;
            self.pan = None;
            self.set_straighten_slider(angle, window, cx);
            self.refresh_preview(false, cx);
        }
    }

    fn set_straighten_slider(&self, angle: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.straighten
            .update(cx, |s, cx| s.set_value(angle, window, cx));
    }

    fn finish_crop(&mut self, cx: &mut Context<Self>) {
        if !self.crop_mode {
            return;
        }
        self.crop_mode = false;
        self.drag = None;
        if let Some(i) = self.selected {
            let edits = &mut self.photos[i].edits;
            if edits.crop.is_some_and(Crop::is_full) {
                edits.crop = None;
            }
        }
        self.refresh_preview(false, cx);
    }

    fn set_aspect(&mut self, aspect: Aspect, cx: &mut Context<Self>) {
        self.aspect = aspect;
        let Some((w, h)) = self.oriented_dims() else {
            return;
        };
        if let Some(ratio) = aspect.ratio(w, h) {
            // Largest centered crop with this ratio, in normalized units.
            let k = ratio * h / w;
            let (cw, ch) = if k >= 1.0 { (1.0, 1.0 / k) } else { (k, 1.0) };
            let crop = Crop {
                x: (1.0 - cw) / 2.0,
                y: (1.0 - ch) / 2.0,
                w: cw,
                h: ch,
            };
            self.edit(cx, |e| e.crop = Some(crop));
        }
        cx.notify();
    }

    fn start_drag(&mut self, handle: Handle, start: Point<Pixels>, view: (f32, f32)) {
        let rect = self
            .current()
            .and_then(|p| p.edits.crop)
            .unwrap_or(Crop::FULL);
        self.drag = Some(CropDrag {
            handle,
            start,
            rect,
            view,
        });
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((start, zoom)) = self.pan
            && let Some(layout) = self.view_layout()
        {
            let (dx, dy) = (
                (event.position.x - start.x).as_f32(),
                (event.position.y - start.y).as_f32(),
            );
            self.zoom = Some(self.clamp_zoom(Zoom {
                cx: zoom.cx - dx / layout.width,
                cy: zoom.cy - dy / layout.height,
                ..zoom
            }));
            cx.notify();
            return;
        }
        let Some(drag) = self.drag else { return };
        let Some(i) = self.selected else { return };
        let dx = (event.position.x - drag.start.x).as_f32() / drag.view.0;
        let dy = (event.position.y - drag.start.y).as_f32() / drag.view.1;
        // Normalized width/height ratio that keeps the pixel aspect.
        let k = self
            .oriented_dims()
            .and_then(|(w, h)| self.aspect.ratio(w, h).map(|r| r * h / w));
        self.photos[i].edits.crop = Some(drag_crop(drag.rect, drag.handle, dx, dy, k));
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.pan.take().is_some() {
            cx.notify();
        }
        if self.drag.take().is_some()
            && let Some(i) = self.selected
        {
            self.update_thumb(i);
            self.refresh_preview(true, cx);
        }
    }

    // ---- preview -------------------------------------------------------------

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        if self.crop_mode {
            self.match_output_crop(cx);
        }
        self.refresh_preview(true, cx);
        cx.notify();
    }

    /// Re-render the selected photo with the current settings and edits, in the
    /// background. Stale results (older selection, settings or edits) are discarded.
    fn refresh_preview(&mut self, debounce: bool, cx: &mut Context<Self>) {
        self.preview.generation += 1;
        let generation = self.preview.generation;

        let Some((path, edits)) = self.current().map(|p| (p.path.clone(), p.edits)) else {
            self.garbage.extend(self.preview.after.take());
            self.garbage.extend(self.preview.oriented.take());
            self.garbage.extend(self.source.take().map(|s| s.before));
            self.garbage.extend(self.preview.after_full.take());
            self.garbage.extend(self.preview.before_full.take());
            self.zoom = None;
            self.preview = Preview {
                generation,
                ..Preview::default()
            };
            cx.notify();
            return;
        };

        if self.preview.path.as_ref() != Some(&path) {
            // New photo: drop the old preview so the thumbnail shows while loading.
            self.garbage.extend(self.preview.after.take());
            self.garbage.extend(self.preview.oriented.take());
            self.garbage.extend(self.preview.after_full.take());
            self.garbage.extend(self.preview.before_full.take());
            self.preview.after_src = None;
            self.zoom = None;
            self.pan = None;
            self.preview.before = None;
            self.preview.info = None;
            self.preview.path = Some(path.clone());
        }
        self.preview.error = None;
        self.preview.busy = true;
        cx.notify();
        if let Some(Background::Ai(model)) = edits.background
            && !background::model_ready(model)
        {
            // The preview is refreshed once the model is there.
            self.download_model(model, cx);
            return;
        }

        let cached = self.source.clone().filter(|s| s.path == path);
        // Only a new method (or photo) recomputes the cutout; other changes reuse it.
        self.removing_bg = edits.background.is_some_and(|method| {
            cached
                .as_ref()
                .and_then(|s| s.cutout.as_ref())
                .is_none_or(|c| c.method != method)
        });
        let mut settings = self.settings(cx);
        // remove.bg previews are free; only exports use credits.
        settings.background.api_preview = true;
        let oriented_only = self.crop_mode;
        let wait = if oriented_only {
            CROP_DEBOUNCE
        } else {
            PREVIEW_DEBOUNCE
        };
        cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor().timer(wait).await;
                let stale = this
                    .read_with(cx, |this, _| this.preview.generation != generation)
                    .unwrap_or(true);
                if stale {
                    return;
                }
            }
            let result = cx
                .background_spawn(async move {
                    render_preview(path, cached, &settings, &edits, oriented_only)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.preview.generation != generation {
                    if let Ok(r) = result {
                        this.garbage.extend(r.after.into_iter().chain([r.oriented]));
                    }
                    return;
                }
                this.preview.busy = false;
                this.removing_bg = false;
                match result {
                    Ok(r) => {
                        if this
                            .source
                            .as_ref()
                            .is_none_or(|s| !Arc::ptr_eq(&s.before, &r.source.before))
                        {
                            this.garbage.extend(this.source.take().map(|s| s.before));
                        }
                        this.preview.before = Some(r.source.before.clone());
                        if let Some(after) = r.after {
                            this.garbage.extend(this.preview.after.replace(after));
                            // The zoomed-in texture showed the previous result.
                            this.garbage.extend(this.preview.after_full.take());
                            this.preview.after_src = r.after_src;
                        }
                        this.garbage
                            .extend(this.preview.oriented.replace(r.oriented));
                        if let Some(info) = r.info {
                            this.preview.info = Some(info);
                        }
                        if let Some(c) = &r.source.cutout
                            && let Some(i) =
                                this.photos.iter().position(|p| p.path == r.source.path)
                        {
                            let stale = this.photos[i]
                                .thumb_cutout
                                .as_ref()
                                .is_none_or(|(m, _)| *m != c.method);
                            if stale {
                                let small = c.display.thumbnail(THUMB_MAX, THUMB_MAX);
                                this.photos[i].thumb_cutout = Some((c.method, Arc::new(small)));
                                this.update_thumb(i);
                            }
                        }
                        this.source = Some(r.source);
                        this.ensure_full(cx);
                    }
                    Err(e) => this.preview.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- zoom ----------------------------------------------------------------

    /// Full-resolution size of the image shown (the original, or the export result).
    fn shown_dims(&self) -> Option<(f32, f32)> {
        let img = if self.show_before {
            self.source.as_ref().map(|s| &s.image)?
        } else {
            self.preview.after_src.as_ref()?
        };
        // Image sides are far below f32's exact-integer limit.
        #[allow(clippy::cast_precision_loss)]
        Some((img.width() as f32, img.height() as f32))
    }

    /// Where the shown image goes in the preview area, at the current zoom.
    fn view_layout(&self) -> Option<ViewLayout> {
        let bounds = self.canvas_bounds.get()?;
        let (w, h) = self.shown_dims()?;
        let (bw, bh) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
        let fit = ((bw - 2.0 * VIEW_PAD).max(10.0) / w).min((bh - 2.0 * VIEW_PAD).max(10.0) / h);
        let zoom = self.zoom.unwrap_or(Zoom {
            factor: 1.0,
            cx: 0.5,
            cy: 0.5,
        });
        let (width, height) = (w * fit * zoom.factor, h * fit * zoom.factor);
        Some(ViewLayout {
            left: bw / 2.0 - zoom.cx * width,
            top: bh / 2.0 - zoom.cy * height,
            width,
            height,
            fit,
        })
    }

    /// Keep the view on the image: centered when smaller than the area, else no empty edge.
    fn clamp_zoom(&self, mut zoom: Zoom) -> Zoom {
        let (Some(bounds), Some((w, h))) = (self.canvas_bounds.get(), self.shown_dims()) else {
            return zoom;
        };
        let (bw, bh) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
        let fit = ((bw - 2.0 * VIEW_PAD).max(10.0) / w).min((bh - 2.0 * VIEW_PAD).max(10.0) / h);
        let (iw, ih) = (w * fit * zoom.factor, h * fit * zoom.factor);
        let clamp = |c: f32, view: f32, size: f32| {
            let half = view / 2.0 / size;
            if half >= 0.5 {
                0.5
            } else {
                c.clamp(half, 1.0 - half)
            }
        };
        zoom.cx = clamp(zoom.cx, bw, iw);
        zoom.cy = clamp(zoom.cy, bh, ih);
        zoom
    }

    /// Current zoom as image pixels per device pixel (1 = 100%).
    fn zoom_percent(&self) -> Option<f32> {
        let layout = self.view_layout()?;
        Some(layout.fit * self.zoom.map_or(1.0, |z| z.factor) * self.scale_factor)
    }

    /// Zoom to `factor` × fit, keeping the image point under `anchor` (a window
    /// position; the view center when `None`) in place.
    fn zoom_to(&mut self, factor: f32, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let (Some(bounds), Some(layout)) = (self.canvas_bounds.get(), self.view_layout()) else {
            return;
        };
        let max = (MAX_ZOOM / (layout.fit * self.scale_factor)).max(2.0);
        let factor = factor.min(max);
        if factor <= 1.001 {
            self.zoom = None;
            cx.notify();
            return;
        }
        let (ax, ay) = anchor.map_or(
            (
                bounds.size.width.as_f32() / 2.0,
                bounds.size.height.as_f32() / 2.0,
            ),
            |p| {
                (
                    (p.x - bounds.origin.x).as_f32(),
                    (p.y - bounds.origin.y).as_f32(),
                )
            },
        );
        // The image point under the anchor, before and after.
        let (u, v) = (
            (ax - layout.left) / layout.width,
            (ay - layout.top) / layout.height,
        );
        let old = self.zoom.map_or(1.0, |z| z.factor);
        let (width, height) = (layout.width / old * factor, layout.height / old * factor);
        let zoom = Zoom {
            factor,
            cx: (bounds.size.width.as_f32() / 2.0 - (ax - u * width)) / width,
            cy: (bounds.size.height.as_f32() / 2.0 - (ay - v * height)) / height,
        };
        self.zoom = Some(self.clamp_zoom(zoom));
        self.ensure_full(cx);
        cx.notify();
    }

    fn zoom_by(&mut self, step: f32, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let factor = self.zoom.map_or(1.0, |z| z.factor) * step;
        self.zoom_to(factor, anchor, cx);
    }

    /// 100%: one image pixel per screen pixel (or twice the fit for small images).
    fn zoom_actual(&mut self, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(layout) = self.view_layout() else {
            return;
        };
        let factor = (1.0 / (layout.fit * self.scale_factor)).max(2.0);
        self.zoom_to(factor, anchor, cx);
    }

    /// Move the zoomed view by a screen distance.
    fn pan_by(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        let (Some(zoom), Some(layout)) = (self.zoom, self.view_layout()) else {
            return;
        };
        self.zoom = Some(self.clamp_zoom(Zoom {
            cx: zoom.cx - dx / layout.width,
            cy: zoom.cy - dy / layout.height,
            ..zoom
        }));
        cx.notify();
    }

    fn on_zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom_by(ZOOM_STEP, None, cx);
    }

    fn on_zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom_by(1.0 / ZOOM_STEP, None, cx);
    }

    fn on_zoom_fit(&mut self, _: &ZoomFit, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom = None;
        cx.notify();
    }

    fn on_zoom_actual(&mut self, _: &ZoomActual, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom_actual(None, cx);
    }

    /// Mouse wheel: zoom. Trackpad: two fingers move the view, ⌘ or Ctrl zooms.
    fn on_preview_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.crop_mode {
            return;
        }
        match e.delta {
            ScrollDelta::Lines(d) => {
                self.zoom_by(ZOOM_STEP.powf(d.y.clamp(-3.0, 3.0)), Some(e.position), cx);
            }
            ScrollDelta::Pixels(d) if e.modifiers.platform || e.modifiers.control => {
                self.zoom_by((d.y.as_f32() * 0.01).exp(), Some(e.position), cx);
            }
            ScrollDelta::Pixels(d) => self.pan_by(d.x.as_f32(), d.y.as_f32(), cx),
        }
    }

    fn on_preview_pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.crop_mode {
            self.zoom_by(1.0 + e.delta, Some(e.position), cx);
        }
    }

    fn on_preview_mouse_down(
        &mut self,
        e: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if e.click_count == 2 {
            if self.zoom.is_some() {
                self.zoom = None;
                cx.notify();
            } else {
                self.zoom_actual(Some(e.position), cx);
            }
        } else if let Some(zoom) = self.zoom {
            self.pan = Some((e.position, zoom));
        }
    }

    /// Make the full-resolution texture of the shown image once the zoom shows
    /// more detail than the screen-sized preview has.
    fn ensure_full(&mut self, cx: &mut Context<Self>) {
        let (Some(layout), Some((w, h))) = (self.view_layout(), self.shown_dims()) else {
            return;
        };
        let shown_px = layout.width.max(layout.height) * self.scale_factor;
        // Precision is irrelevant for this comparison.
        #[allow(clippy::cast_precision_loss)]
        let preview_px = w.max(h).min(PREVIEW_MAX as f32);
        if self.zoom.is_none() || shown_px <= preview_px * 1.05 {
            return;
        }
        let before = self.show_before;
        let (has, pending) = if before {
            (
                self.preview.before_full.is_some(),
                self.preview.full_pending.0,
            )
        } else {
            (
                self.preview.after_full.is_some(),
                self.preview.full_pending.1,
            )
        };
        let src = if before {
            self.source.as_ref().map(|s| s.image.clone())
        } else {
            self.preview.after_src.clone()
        };
        let Some(src) = src.filter(|_| !has && !pending) else {
            return;
        };
        // Larger textures than the GPU takes stay at preview resolution.
        if src.width().max(src.height()) > 16_384 {
            return;
        }
        if before {
            self.preview.full_pending.0 = true;
        } else {
            self.preview.full_pending.1 = true;
        }
        let generation = self.preview.generation;
        let path = self.preview.path.clone();
        cx.spawn(async move |this, cx| {
            let texture = cx
                .background_spawn(async move { to_render_image(&src) })
                .await;
            this.update(cx, |this, cx| {
                let current = if before {
                    this.preview.path == path
                } else {
                    this.preview.generation == generation
                };
                if before {
                    this.preview.full_pending.0 = false;
                } else {
                    this.preview.full_pending.1 = false;
                }
                if !current {
                    this.garbage.push(texture);
                    return;
                }
                let slot = if before {
                    &mut this.preview.before_full
                } else {
                    &mut this.preview.after_full
                };
                this.garbage.extend(slot.replace(texture));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- background removal ------------------------------------------------------

    /// Download the AI model in the background, showing progress, then refresh the preview.
    fn download_model(&mut self, model: AiModel, cx: &mut Context<Self>) {
        if self.model_download.is_some() {
            return;
        }
        self.model_download = Some((0, model.bytes()));
        self.bg_notice = None;
        let (tx, rx) = async_channel::unbounded::<(u64, u64)>();
        cx.spawn(async move |this, cx| {
            let task = cx.background_spawn(async move {
                let mut last = u64::MAX;
                background::download_model(model, &mut |done, total| {
                    let pct = done * 100 / total.max(1);
                    if pct != last {
                        last = pct;
                        // Only fails once the window is gone.
                        let _ = tx.try_send((done, total));
                    }
                })
                .map_err(|e| e.to_string())
            });
            // The channel closes when the download ends.
            while let Ok(progress) = rx.recv().await {
                this.update(cx, |this, cx| {
                    this.model_download = Some(progress);
                    cx.notify();
                })
                .ok();
            }
            let result = task.await;
            this.update(cx, |this, cx| {
                this.model_download = None;
                crate::settings_window::refresh(cx);
                match result {
                    Ok(_) => this.refresh_preview(false, cx),
                    Err(e) => {
                        this.preview.busy = false;
                        this.removing_bg = false;
                        this.preview.error = Some(e);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_background(&mut self, index: usize, cx: &mut Context<Self>) {
        // The slider's range is 1..=150, well within u8.
        let tolerance = self
            .bg_tolerance
            .read(cx)
            .value()
            .end()
            .round()
            .clamp(1.0, 150.0) as u8;
        let method = match index {
            1 => Some(Background::Color {
                color: None,
                tolerance,
            }),
            2 => Some(Background::Ai(self.ai_model)),
            3 => Some(Background::Api),
            _ => None,
        };
        self.bg_notice = None;
        self.edit(cx, |e| e.background = method);
    }

    fn set_ai_model(&mut self, index: usize, cx: &mut Context<Self>) {
        let model = AiModel::ALL.get(index).copied().unwrap_or_default();
        self.ai_model = model;
        self.edit(cx, |e| {
            if let Some(Background::Ai(m)) = &mut e.background {
                *m = model;
            }
        });
    }

    /// The saved key changed in the settings window: show it here too.
    pub fn reload_api_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = background::stored_api_key().unwrap_or_default();
        self.api_key
            .update(cx, |s, cx| s.set_value(key, window, cx));
        self.bg_notice = None;
        if self
            .current()
            .is_some_and(|p| p.edits.background == Some(Background::Api))
        {
            self.refresh_preview(false, cx);
        }
        cx.notify();
    }

    fn save_api_key(&mut self, cx: &mut Context<Self>) {
        let key = self.api_key.read(cx).value().trim().to_owned();
        self.bg_notice = Some(match background::store_api_key(&key) {
            Ok(()) if key.is_empty() => "Key removed".to_owned(),
            Ok(()) => "Key saved".to_owned(),
            Err(e) => format!("Couldn't save the key: {e}"),
        });
        crate::settings_window::refresh(cx);
        if self
            .current()
            .is_some_and(|p| p.edits.background == Some(Background::Api))
        {
            self.refresh_preview(false, cx);
        }
        cx.notify();
    }

    // ---- settings & export -----------------------------------------------------

    fn read_u32(state: &Entity<InputState>, cx: &App) -> u32 {
        state
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(1)
            .max(1)
    }

    fn slider_u32(state: &Entity<SliderState>, cx: &App) -> u32 {
        // Slider values are whole numbers within 1..=200, so the cast is exact.
        state.read(cx).value().end().round() as u32
    }

    fn settings(&self, cx: &App) -> Settings {
        let (w, h) = (
            Self::read_u32(&self.width, cx),
            Self::read_u32(&self.height, cx),
        );
        let size = match self.mode {
            ModeKind::Original => SizeMode::Original,
            ModeKind::LongEdge => SizeMode::LongEdge(Self::read_u32(&self.edge, cx)),
            ModeKind::Percent => SizeMode::Percent(Self::slider_u32(&self.percent, cx)),
            ModeKind::Fit => SizeMode::Fit {
                width: self.use_width.then_some(w),
                height: self.use_height.then_some(h),
            },
            ModeKind::Crop => SizeMode::Crop {
                width: w,
                height: h,
            },
            ModeKind::Stretch => SizeMode::Stretch {
                width: w,
                height: h,
            },
        };
        Settings {
            size,
            no_upscale: self.no_upscale,
            format: self.format,
            quality: u8::try_from(Self::slider_u32(&self.quality, cx).clamp(1, 100)).unwrap_or(85),
            max_bytes: self
                .limit_size
                .then(|| u64::from(Self::read_u32(&self.max_kb, cx)) * 1024),
            // Chosen when exporting.
            out_dir: None,
            suffix: self.suffix.read(cx).value().trim().to_owned(),
            background: background::Options {
                api_key: Some(self.api_key.read(cx).value().trim().to_owned())
                    .filter(|k| !k.is_empty()),
                api_preview: false,
            },
        }
    }

    /// The preset matching the current settings, if any.
    fn active_preset(&self, cx: &App) -> Option<usize> {
        let settings = self.settings(cx);
        let values = Values::of(&settings);
        self.presets
            .iter()
            .position(|p| p.values == values && p.suffix == settings.suffix)
    }

    fn apply_preset(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.presets.get(index).cloned() else {
            return;
        };
        let set_input = |state: &Entity<InputState>,
                         value: String,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            state.update(cx, |s, cx| s.set_value(value, window, cx));
        };
        let v = p.values;
        match v.size {
            SizeMode::Original => self.mode = ModeKind::Original,
            SizeMode::Fit { width, height } => {
                self.mode = ModeKind::Fit;
                self.use_width = width.is_some();
                self.use_height = height.is_some();
                if let Some(w) = width {
                    set_input(&self.width, w.to_string(), window, cx);
                }
                if let Some(h) = height {
                    set_input(&self.height, h.to_string(), window, cx);
                }
            }
            SizeMode::LongEdge(e) => {
                self.mode = ModeKind::LongEdge;
                set_input(&self.edge, e.to_string(), window, cx);
            }
            SizeMode::Percent(pct) => {
                self.mode = ModeKind::Percent;
                self.percent
                    .update(cx, |s, cx| s.set_value(pct as f32, window, cx));
            }
            SizeMode::Crop { width, height } | SizeMode::Stretch { width, height } => {
                self.mode = if matches!(v.size, SizeMode::Crop { .. }) {
                    ModeKind::Crop
                } else {
                    ModeKind::Stretch
                };
                set_input(&self.width, width.to_string(), window, cx);
                set_input(&self.height, height.to_string(), window, cx);
            }
        }
        self.no_upscale = v.no_upscale;
        self.format = v.format;
        self.quality
            .update(cx, |s, cx| s.set_value(f32::from(v.quality), window, cx));
        self.limit_size = v.max_kb.is_some();
        if let Some(kb) = v.max_kb {
            set_input(&self.max_kb, kb.to_string(), window, cx);
        }
        set_input(&self.suffix, p.suffix, window, cx);
        self.preset_error = None;
        self.settings_changed(cx);
    }

    /// Save the current settings as a user preset (replacing one with the same name).
    fn save_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.preset_name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.preset_error = Some("Give the preset a name".into());
            cx.notify();
            return;
        }
        if self
            .presets
            .iter()
            .any(|p| p.builtin && p.name.eq_ignore_ascii_case(&name))
        {
            self.preset_error = Some("A built-in preset already has that name".into());
            cx.notify();
            return;
        }
        let settings = self.settings(cx);
        let new = Preset {
            name,
            suffix: settings.suffix.clone(),
            values: Values::of(&settings),
            builtin: false,
        };
        match self
            .presets
            .iter_mut()
            .find(|p| !p.builtin && p.name.eq_ignore_ascii_case(&new.name))
        {
            Some(existing) => *existing = new,
            None => self.presets.push(new),
        }
        self.persist_presets();
        if self.preset_error.is_none() {
            self.preset_name
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.show_custom = false;
        }
        cx.notify();
    }

    fn delete_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.presets.get(index).is_some_and(|p| !p.builtin) {
            self.presets.remove(index);
            self.persist_presets();
            cx.notify();
        }
    }

    fn persist_presets(&mut self) {
        self.preset_error = preset::save_user(&self.presets)
            .err()
            .map(|e| format!("Couldn't save presets: {e}"));
    }

    /// Ask where to export, starting in the selected photo's folder, then export there.
    fn ask_export(&mut self, indices: Vec<usize>, cx: &mut Context<Self>) {
        if self.busy() || indices.is_empty() {
            return;
        }
        let photo = self
            .selected
            .filter(|i| indices.contains(i))
            .unwrap_or(indices[0]);
        let start = self.photos.get(photo).and_then(|p| p.path.parent());
        let folder = picker::pick_folder(start, "Export Here", cx);
        cx.spawn(async move |this, cx| {
            if let Some(dir) = folder.await {
                this.update(cx, |this, cx| this.export(indices, dir, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn export(&mut self, indices: Vec<usize>, out_dir: PathBuf, cx: &mut Context<Self>) {
        if self.busy() || indices.is_empty() {
            return;
        }
        self.finish_crop(cx);
        let settings = Arc::new(Settings {
            out_dir: Some(out_dir),
            ..self.settings(cx)
        });
        self.exporting = indices.len();
        for i in indices {
            let Some(photo) = self.photos.get_mut(i) else {
                continue;
            };
            photo.status = Status::Exporting;
            let (path, edits) = (photo.path.clone(), photo.edits);
            let settings = Arc::clone(&settings);
            // Each photo is processed on GPUI's background thread pool.
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move {
                        resize::process(&path, &settings, &edits).map_err(|e| e.to_string())
                    })
                    .await;
                this.update(cx, |this, cx| {
                    if let Some(photo) = this.photos.get_mut(i) {
                        photo.status = match result {
                            Ok(o) => Status::Done(o),
                            Err(e) => Status::Failed(e),
                        };
                    }
                    this.exporting = this.exporting.saturating_sub(1);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    // ---- rendering -------------------------------------------------------------

    fn checkbox(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        cx: &mut Context<Self>,
        set: fn(&mut Self, bool),
    ) -> Checkbox {
        Checkbox::new(id)
            .label(label)
            .checked(checked)
            .disabled(self.busy())
            .on_click(cx.listener(move |this, v: &bool, _, cx| {
                set(this, *v);
                this.settings_changed(cx);
            }))
    }

    /// A segmented control whose active option is clearly highlighted.
    fn segmented(
        &self,
        id: &'static str,
        labels: &[SharedString],
        active: usize,
        disabled: bool,
        cx: &mut Context<Self>,
        on_select: fn(&mut Self, usize, &mut Context<Self>),
    ) -> Div {
        h_flex()
            .p(px(2.))
            .gap(px(2.))
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .children(labels.iter().enumerate().map(|(i, label)| {
                let button = Button::new((id, i))
                    .small()
                    .label(label.clone())
                    .disabled(disabled);
                let button = if i == active {
                    button.primary()
                } else {
                    button.ghost()
                };
                button.on_click(cx.listener(move |this, _, _, cx| on_select(this, i, cx)))
            }))
    }

    fn tool(
        &self,
        id: &'static str,
        label: &'static str,
        tooltip: &'static str,
        cx: &mut Context<Self>,
        on_click: fn(&mut Self, &mut Window, &mut Context<Self>),
    ) -> Button {
        Button::new(id)
            .small()
            .ghost()
            .label(label)
            .tooltip(tooltip)
            .disabled(self.busy())
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
    }

    fn render_toolbar(&self, photo: &Photo, cx: &mut Context<Self>) -> Div {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let bar = h_flex()
            .px_4()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(border);

        if self.crop_mode {
            let options = self.aspect_options(cx);
            let aspect_labels: Vec<SharedString> = options.iter().map(|(_, l)| l.clone()).collect();
            let aspect_index = options
                .iter()
                .position(|(a, _)| *a == self.aspect)
                .unwrap_or(0);
            return bar
                .child(div().text_sm().text_color(muted).child("Aspect"))
                .child(self.segmented(
                    "aspect",
                    &aspect_labels,
                    aspect_index,
                    false,
                    cx,
                    |this, i, cx| {
                        if let Some((a, _)) = this.aspect_options(cx).get(i) {
                            this.set_aspect(*a, cx);
                        }
                    },
                ))
                .child(div().w(px(12.)))
                .child(div().text_sm().text_color(muted).child("Straighten"))
                .child(
                    div()
                        .w(px(160.))
                        .h(px(20.))
                        .flex_none()
                        .child(Slider::new(&self.straighten)),
                )
                .child(
                    div()
                        .w(px(48.))
                        .text_sm()
                        .child(format!("{:+.1}°", photo.edits.angle)),
                )
                .child(div().flex_1())
                .child(self.tool(
                    "crop-reset",
                    "Reset",
                    "Undo crop and straightening",
                    cx,
                    |this, window, cx| {
                        this.aspect = Aspect::Free;
                        this.edit(cx, |e| {
                            e.crop = None;
                            e.angle = 0.0;
                        });
                        this.set_straighten_slider(0.0, window, cx);
                    },
                ))
                .child(
                    Button::new("crop-done")
                        .small()
                        .primary()
                        .label("Done")
                        .tooltip("Apply crop (Enter)")
                        .on_click(cx.listener(|this, _, _, cx| this.finish_crop(cx))),
                );
        }

        let name: SharedString = photo
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into();
        let original: SharedString = match &photo.meta {
            Some(m) => format!("{}×{} · {}", m.width, m.height, human_size(m.bytes)).into(),
            None => "".into(),
        };
        let edited = !photo.edits.is_identity();
        let before_after = self.segmented(
            "before-after",
            &["Before".into(), "After".into()],
            usize::from(!self.show_before),
            false,
            cx,
            |this, i, cx| {
                this.show_before = i == 0;
                this.ensure_full(cx);
                cx.notify();
            },
        );

        bar.child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(name),
        )
        .child(div().text_sm().text_color(muted).truncate().child(original))
        .child(div().flex_1())
        .when(self.preview.busy, |el| el.child(Spinner::new().small()))
        .child(
            self.tool("rot-l", "↺", "Rotate left (⌘[)", cx, |this, _, cx| {
                this.edit(cx, Edits::rotate_ccw)
            }),
        )
        .child(
            self.tool("rot-r", "↻", "Rotate right (⌘])", cx, |this, _, cx| {
                this.edit(cx, Edits::rotate_cw)
            }),
        )
        .child(
            self.tool("flip-h", "⇆", "Flip horizontally", cx, |this, _, cx| {
                this.edit(cx, Edits::flip_horizontal)
            }),
        )
        .child(
            self.tool("flip-v", "⇅", "Flip vertically", cx, |this, _, cx| {
                this.edit(cx, Edits::flip_vertical)
            }),
        )
        .child(self.tool(
            "crop",
            "Crop",
            "Crop by dragging the edges",
            cx,
            Self::toggle_crop,
        ))
        .child({
            let button = self.tool(
                "background",
                "Background",
                "Remove the background",
                cx,
                |this, _, cx| {
                    this.bg_bar = !this.bg_bar;
                    cx.notify();
                },
            );
            if self.bg_bar || photo.edits.background.is_some() {
                button.selected(true)
            } else {
                button
            }
        })
        .when(edited, |el| {
            el.child(self.tool(
                "reset",
                "Reset",
                "Undo all edits on this photo",
                cx,
                |this, _, cx| {
                    this.edit(cx, |e| *e = Edits::default());
                },
            ))
            .child(self.tool(
                "sync",
                "Apply to all",
                "Copy these edits to every photo",
                cx,
                |this, _, cx| {
                    let Some(edits) = this.current().map(|p| p.edits) else {
                        return;
                    };
                    for i in 0..this.photos.len() {
                        this.photos[i].edits = edits;
                        this.update_thumb(i);
                    }
                    cx.notify();
                },
            ))
        })
        .child(div().w(px(8.)))
        .child(before_after)
    }

    /// − 57% + Fit 100%
    fn render_zoom_controls(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let label = match (self.zoom, self.zoom_percent()) {
            (_, Some(p)) => format!("{:.0}%", p * 100.0),
            (None, None) => "Fit".to_owned(),
            (Some(_), None) => String::new(),
        };
        let button = |id: &'static str, text: &'static str, tooltip: &'static str| {
            Button::new(id)
                .xsmall()
                .ghost()
                .label(text)
                .tooltip(tooltip)
        };
        h_flex()
            .gap_1()
            .flex_none()
            .child(
                button("zoom-out", "−", "Zoom out (⌘−)")
                    .disabled(self.zoom.is_none())
                    .on_click(
                        cx.listener(|this, _, _, cx| this.zoom_by(1.0 / ZOOM_STEP, None, cx)),
                    ),
            )
            .child(
                div()
                    .w(px(44.))
                    .text_center()
                    .text_color(muted)
                    .child(label),
            )
            .child(
                button("zoom-in", "+", "Zoom in (⌘+, scroll or pinch)")
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_by(ZOOM_STEP, None, cx))),
            )
            .child(
                button("zoom-fit", "Fit", "Fit in the window (⌘0)")
                    .selected(self.zoom.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom = None;
                        cx.notify();
                    })),
            )
            .child(
                button("zoom-100", "100%", "Actual pixels (⌘1, or double-click)")
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_actual(None, cx))),
            )
    }

    /// What the background removal is busy with for this photo, if anything.
    fn background_status(&self, photo: &Photo) -> Option<String> {
        let method = photo.edits.background?;
        if let Some((done, total)) = self.model_download {
            return Some(format!(
                "Downloading the AI model (once)… {}%",
                done * 100 / total.max(1)
            ));
        }
        (self.removing_bg && self.preview.busy).then(|| match method {
            Background::Ai(AiModel::Fast) => "Removing the background with AI (fast)…".to_owned(),
            Background::Ai(AiModel::Best) => "Removing the background with AI…".to_owned(),
            Background::Api => "Removing the background with remove.bg…".to_owned(),
            Background::Color { .. } => "Removing the background…".to_owned(),
        })
    }

    /// Background removal: the method, and its setting or status.
    fn render_background_bar(&self, photo: &Photo, cx: &mut Context<Self>) -> Div {
        let (muted, border, danger) = (
            cx.theme().muted_foreground,
            cx.theme().border,
            cx.theme().danger,
        );
        let method = photo.edits.background;
        let active = match method {
            None => 0,
            Some(Background::Color { .. }) => 1,
            Some(Background::Ai(_)) => 2,
            Some(Background::Api) => 3,
        };
        let labels: Vec<SharedString> = ["Keep", "Color", "AI", "remove.bg"]
            .into_iter()
            .map(Into::into)
            .collect();
        let bar = h_flex()
            .px_4()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(border)
            .child(div().text_sm().text_color(muted).child("Background"))
            .child(self.segmented(
                "bg-method",
                &labels,
                active,
                self.busy(),
                cx,
                Self::set_background,
            ))
            .child(div().w(px(12.)));

        let hint = |text: String| div().text_sm().text_color(muted).truncate().child(text);
        let bar = match method {
            None => bar.child(hint(
                "Makes the background transparent; JPEG photos are saved as PNG".into(),
            )),
            Some(Background::Color { tolerance, .. }) => bar
                .child(div().text_sm().text_color(muted).child("Tolerance"))
                .child(
                    div()
                        .w(px(160.))
                        .h(px(20.))
                        .flex_none()
                        .child(Slider::new(&self.bg_tolerance)),
                )
                .child(div().w(px(32.)).text_sm().child(tolerance.to_string()))
                .child(hint("Clears the edges' color, for plain backdrops".into())),
            Some(Background::Ai(model)) => {
                let qualities: Vec<SharedString> =
                    AiModel::ALL.iter().map(|m| m.label().into()).collect();
                let active = AiModel::ALL.iter().position(|m| *m == model).unwrap_or(1);
                bar.child(div().text_sm().text_color(muted).child("Quality"))
                    .child(self.segmented(
                        "ai-model",
                        &qualities,
                        active,
                        self.busy(),
                        cx,
                        Self::set_ai_model,
                    ))
                    .child(hint(match (self.model_download, model) {
                        (Some((done, total)), _) => format!(
                            "Downloading the model (once): {}% of {}",
                            done * 100 / total.max(1),
                            human_size(total)
                        ),
                        (None, AiModel::Fast) => {
                            "Quick, softer around fine details; runs on this computer".into()
                        }
                        (None, AiModel::Best) => {
                            "Most precise edges; about a second per photo on this computer".into()
                        }
                    }))
            }
            Some(Background::Api) => bar
                .child(
                    div()
                        .w(px(260.))
                        .flex_none()
                        .child(Input::new(&self.api_key).small()),
                )
                .child(
                    Button::new("save-key")
                        .small()
                        .outline()
                        .label("Save key")
                        .on_click(cx.listener(|this, _, _, cx| this.save_api_key(cx))),
                )
                .child(hint(
                    "Uploads the photo; previews are free, each export uses a credit".into(),
                )),
        };
        let working = self.background_status(photo);
        bar.child(div().flex_1())
            .when_some(working, |el, text| {
                el.child(
                    h_flex()
                        .gap_2()
                        .flex_none()
                        .text_sm()
                        .child(Spinner::new().small())
                        .child(text),
                )
            })
            .when_some(self.bg_notice.clone(), |el, notice| {
                let color = if notice.starts_with("Couldn't") {
                    danger
                } else {
                    muted
                };
                el.child(div().text_sm().text_color(color).child(notice))
            })
    }

    /// The crop tool: the uncropped image with a draggable frame.
    fn render_crop_canvas(
        &self,
        photo: &Photo,
        canvas_bg: Hsla,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let cell = self.canvas_bounds.clone();
        let me = cx.entity_id();
        let measure = canvas(
            move |bounds, window, _| {
                if cell.get() != Some(bounds) {
                    cell.set(Some(bounds));
                    // Lay the image out again with the real size, in a new frame.
                    window.on_next_frame(move |window, cx| {
                        cx.notify(me);
                        window.refresh();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let root = div()
            .id("crop-canvas")
            .flex_1()
            .min_h_0()
            .relative()
            .bg(canvas_bg)
            .child(measure);

        let (Some(bounds), Some(image), Some((w, h))) = (
            self.canvas_bounds.get(),
            self.preview.oriented.clone(),
            self.oriented_dims(),
        ) else {
            return root
                .flex()
                .items_center()
                .justify_center()
                .child(Spinner::new());
        };

        // Fit the image in the canvas ("contain").
        let (aw, ah) = (
            (bounds.size.width.as_f32() - 2.0 * CROP_PAD).max(10.0),
            (bounds.size.height.as_f32() - 2.0 * CROP_PAD).max(10.0),
        );
        let scale = (aw / w).min(ah / h);
        let (iw, ih) = (w * scale, h * scale);
        let (left, top) = (CROP_PAD + (aw - iw) / 2.0, CROP_PAD + (ah - ih) / 2.0);

        let c = photo.edits.crop.unwrap_or(Crop::FULL);
        let (fx, fy, fw, fh) = (left + c.x * iw, top + c.y * ih, c.w * iw, c.h * ih);
        let shade = hsla(0., 0., 0., 0.6);
        let rect = |x: f32, y: f32, w: f32, h: f32| {
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w.max(0.)))
                .h(px(h.max(0.)))
        };
        let line = hsla(0., 0., 1., 0.35);

        let mut frame = rect(fx, fy, fw, fh)
            .id("crop-frame")
            .border_1()
            .border_color(white())
            .cursor(Handle::Move.cursor())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.start_drag(Handle::Move, e.position, (iw, ih));
                    cx.stop_propagation();
                }),
            );
        // Rule-of-thirds guides.
        for t in [1.0 / 3.0, 2.0 / 3.0] {
            frame = frame
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(t))
                        .w(px(1.))
                        .bg(line),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(relative(t))
                        .h(px(1.))
                        .bg(line),
                );
        }

        // With a fixed aspect ratio only the corners resize.
        let locked = self.aspect.ratio(w, h).is_some();
        let handles = [
            Handle::NW,
            Handle::N,
            Handle::NE,
            Handle::E,
            Handle::SE,
            Handle::S,
            Handle::SW,
            Handle::W,
        ]
        .into_iter()
        .filter(|h| !locked || h.is_corner())
        .map(|handle| {
            let (ax, ay) = handle.anchor();
            let size = 14.0;
            rect(
                fx + ax * fw - size / 2.0,
                fy + ay * fh - size / 2.0,
                size,
                size,
            )
            .id(("handle", handle as usize))
            .rounded_sm()
            .bg(white())
            .border_1()
            .border_color(black().opacity(0.5))
            .cursor(handle.cursor())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.start_drag(handle, e.position, (iw, ih));
                    cx.stop_propagation();
                }),
            )
        })
        .collect::<Vec<_>>();

        root.child(
            img(image)
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(iw))
                .h(px(ih)),
        )
        // Darken everything outside the crop.
        .child(rect(left, top, iw, fy - top).bg(shade))
        .child(rect(left, fy + fh, iw, top + ih - (fy + fh)).bg(shade))
        .child(rect(left, fy, fx - left, fh).bg(shade))
        .child(rect(fx + fw, fy, left + iw - (fx + fw), fh).bg(shade))
        .child(frame)
        .children(handles)
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let canvas_bg = hsla(0., 0., 0.08, 1.);
        let theme = cx.theme();
        let (muted, border, warn, ok, err) = (
            theme.muted_foreground,
            theme.border,
            theme.warning,
            theme.success,
            theme.danger,
        );

        let Some(photo) = self.current() else {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_4()
                .bg(canvas_bg)
                .child(
                    div()
                        .text_xl()
                        .text_color(muted)
                        .child("Drop photos or folders here"),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("empty-files")
                                .label("Add photos…")
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.prompt(false, true, cx, Self::add_paths)
                                })),
                        )
                        .child(
                            Button::new("empty-folder")
                                .label("Add folder…")
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.prompt(true, true, cx, Self::add_paths)
                                })),
                        ),
                )
                .into_any_element();
        };

        let toolbar = self.render_toolbar(photo, cx);

        let canvas: AnyElement = if self.crop_mode {
            self.render_crop_canvas(photo, canvas_bg, cx)
                .into_any_element()
        } else {
            // Before/after, falling back to the thumbnail while loading.
            let shown = if self.show_before {
                self.preview.before.clone()
            } else {
                self.preview.after.clone()
            }
            .or_else(|| photo.thumb.clone());
            // Zoomed in far enough, the full-resolution texture replaces the preview.
            let full = if self.show_before {
                self.preview.before_full.clone()
            } else {
                self.preview.after_full.clone()
            };
            let shown = self.zoom.and(full).or(shown);
            let working = self.background_status(photo).filter(|_| !self.show_before);
            let cell = self.canvas_bounds.clone();
            let me = cx.entity_id();
            let measure = canvas(
                move |bounds, window, _| {
                    if cell.get() != Some(bounds) {
                        cell.set(Some(bounds));
                        // Lay the image out again with the real size, in a new frame.
                        window.on_next_frame(move |window, cx| {
                            cx.notify(me);
                            window.refresh();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full();
            let layout = self.view_layout();
            let cursor = match (self.zoom, self.pan) {
                (Some(_), Some(_)) => CursorStyle::ClosedHand,
                (Some(_), None) => CursorStyle::OpenHand,
                _ => CursorStyle::Arrow,
            };
            div()
                .id("preview-canvas")
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .bg(canvas_bg)
                .cursor(cursor)
                .on_scroll(cx.listener(Self::on_preview_scroll))
                .on_pinch(cx.listener(Self::on_preview_pinch))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_preview_mouse_down))
                .child(measure)
                .map(|el| match (shown, layout) {
                    (Some(image), Some(l)) => el.child(
                        img(image)
                            .absolute()
                            .left(px(l.left))
                            .top(px(l.top))
                            .w(px(l.width))
                            .h(px(l.height))
                            .object_fit(ObjectFit::Fill),
                    ),
                    // Before the first layout or while the export result is unknown.
                    (Some(image), None) => el
                        .p_6()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(img(image).size_full().object_fit(ObjectFit::Contain)),
                    (None, _) => el
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Spinner::new()),
                })
                // While the model works, a badge over the image says so.
                .when_some(working, |el, text| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(hsla(0., 0., 0., 0.35))
                            .child(
                                h_flex()
                                    .gap_3()
                                    .px_5()
                                    .py_3()
                                    .rounded_lg()
                                    .bg(hsla(0., 0., 0.12, 0.92))
                                    .border_1()
                                    .border_color(border)
                                    .child(Spinner::new())
                                    .child(div().font_weight(FontWeight::MEDIUM).child(text)),
                            ),
                    )
                })
                .into_any_element()
        };

        let crop_size = self
            .oriented_dims()
            .filter(|_| self.crop_mode)
            .map(|(w, h)| {
                let c = photo.edits.crop.unwrap_or(Crop::FULL);
                // Rounded pixel counts of a crop, well within u32.
                ((w * c.w).round() as u32, (h * c.h).round() as u32)
            });
        let info: AnyElement = match (&self.preview.error, &self.preview.info) {
            // While cropping, show the live crop size instead of the export result.
            _ if crop_size.is_some() => {
                let (cw, ch) = crop_size.unwrap_or_default();
                h_flex()
                    .gap_2()
                    .child(div().text_color(muted).child("Crop →"))
                    .child(format!("{cw}×{ch} px"))
                    .into_any_element()
            }
            (Some(e), _) => div()
                .text_color(err)
                .child(format!("Can't preview: {e}"))
                .into_any_element(),
            (None, Some(info)) => {
                let saving = if info.copied {
                    Some(" · unchanged copy".to_owned())
                } else {
                    photo.meta.as_ref().filter(|m| m.bytes > 0).map(|m| {
                        // Precision loss is irrelevant for a percentage label.
                        #[allow(clippy::cast_precision_loss)]
                        let pct = 100.0 - info.bytes as f64 / m.bytes as f64 * 100.0;
                        if pct >= 0.0 {
                            format!(" · {pct:.0}% smaller")
                        } else {
                            format!(" · {:.0}% larger", -pct)
                        }
                    })
                };
                h_flex()
                    .gap_2()
                    .child(div().text_color(muted).child("Export →"))
                    .child(format!(
                        "{}×{} · {} · {}{}",
                        info.width,
                        info.height,
                        resize::format_name(info.format),
                        human_size(info.bytes),
                        saving.unwrap_or_default()
                    ))
                    .when(info.over_limit, |el| {
                        el.child(div().text_color(warn).child("(can't reach size limit)"))
                    })
                    .into_any_element()
            }
            (None, None) => div()
                .text_color(muted)
                .child("Rendering preview…")
                .into_any_element(),
        };

        let status: Option<AnyElement> = match &photo.status {
            Status::Done(o) => {
                let path = o.output.clone();
                Some(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_color(if o.over_limit { warn } else { ok })
                                .child(format!(
                                    "✓ Exported {}×{} · {}",
                                    o.width,
                                    o.height,
                                    human_size(o.bytes)
                                )),
                        )
                        .child(
                            Button::new("reveal")
                                .xsmall()
                                .ghost()
                                .label("Show in Finder")
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                        )
                        .into_any_element(),
                )
            }
            Status::Failed(e) => Some(
                div()
                    .text_color(err)
                    .child(format!("Export failed: {e}"))
                    .into_any_element(),
            ),
            _ => None,
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .when(self.bg_bar && !self.crop_mode, |el| {
                el.child(self.render_background_bar(photo, cx))
            })
            .child(canvas)
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_4()
                    .text_sm()
                    .border_t_1()
                    .border_color(border)
                    .child(info)
                    .child(div().flex_1())
                    .children(status)
                    .when(!self.crop_mode, |el| {
                        el.child(self.render_zoom_controls(cx))
                    }),
            )
            .into_any_element()
    }

    fn render_filmstrip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, ring, ok, err) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.success,
            theme.danger,
        );
        let busy = self.busy();
        let n = self.photos.len();

        let header = h_flex()
            .px_3()
            .py_1()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .text_color(muted)
                    .child(format!("{n} photo{}", if n == 1 { "" } else { "s" })),
            )
            .child(div().flex_1())
            .child(
                Button::new("add-files")
                    .xsmall()
                    .ghost()
                    .label("+ Photos")
                    .disabled(busy)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.prompt(false, true, cx, Self::add_paths)),
                    ),
            )
            .child(
                Button::new("add-folder")
                    .xsmall()
                    .ghost()
                    .label("+ Folder")
                    .disabled(busy)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.prompt(true, true, cx, Self::add_paths)),
                    ),
            )
            .child(
                Button::new("remove")
                    .xsmall()
                    .ghost()
                    .label("Remove")
                    .disabled(busy || self.selected.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(i) = this.selected {
                            this.remove(i, cx);
                        }
                    })),
            )
            .child(
                Button::new("clear")
                    .xsmall()
                    .ghost()
                    .label("Clear all")
                    .disabled(busy || n == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
            );

        let thumbs = self.photos.iter().enumerate().map(|(i, photo)| {
            let selected = self.selected == Some(i);
            let badge = match &photo.status {
                Status::Done(_) => Some(ok),
                Status::Failed(_) => Some(err),
                _ if photo.load_error.is_some() => Some(err),
                _ => None,
            };
            div()
                .id(("thumb", i))
                .relative()
                .flex_shrink_0()
                .size(px(92.))
                .p(px(3.))
                .rounded_md()
                .border_2()
                .border_color(if selected { ring } else { transparent_black() })
                .cursor_pointer()
                .child(
                    div()
                        .size_full()
                        .rounded_sm()
                        .overflow_hidden()
                        .bg(hsla(0., 0., 0.05, 1.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .map(|el| match &photo.thumb {
                            Some(t) => {
                                el.child(img(t.clone()).size_full().object_fit(ObjectFit::Contain))
                            }
                            None if photo.load_error.is_some() => {
                                el.child(div().text_xs().text_color(err).child("unreadable"))
                            }
                            None => el.child(Spinner::new().small()),
                        }),
                )
                .when(matches!(photo.status, Status::Exporting), |el| {
                    el.child(
                        div()
                            .absolute()
                            .top_1()
                            .right_1()
                            .child(Spinner::new().xsmall()),
                    )
                })
                .when_some(badge, |el, color| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(7.))
                            .right(px(7.))
                            .size(px(10.))
                            .rounded_full()
                            .bg(color),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.select(i, cx);
                    cx.notify();
                }))
        });

        v_flex()
            .flex_shrink_0()
            .border_t_1()
            .border_color(border)
            .child(header)
            .child(
                h_flex()
                    .id("filmstrip")
                    .px_2()
                    .pb_2()
                    .gap_1()
                    .overflow_x_scroll()
                    .children(thumbs),
            )
    }

    fn render_presets(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy();
        let active = self.active_preset(cx);
        let theme = cx.theme();
        let (muted, border, primary, hover, err) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.secondary,
            theme.danger,
        );
        let row = |id: ElementId, name: SharedString, detail: SharedString, selected: bool| {
            h_flex()
                .id(id)
                .px_3()
                .py_2()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(if selected { primary } else { border })
                .when(selected, |el| el.bg(primary.opacity(0.1)))
                .when(!busy && !selected, |el| {
                    el.cursor_pointer().hover(move |s| s.bg(hover))
                })
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(name))
                        .child(div().text_xs().text_color(muted).child(detail)),
                )
        };

        let mut list = v_flex().gap_1p5();
        for (i, p) in self.presets.iter().enumerate() {
            let el = row(
                ("preset", i).into(),
                p.name.clone().into(),
                p.describe().into(),
                active == Some(i),
            )
            .when(!busy, |el| {
                el.on_click(
                    cx.listener(move |this, _, window, cx| this.apply_preset(i, window, cx)),
                )
            })
            .when(!p.builtin, |el| {
                el.child(
                    Button::new(("delete-preset", i))
                        .xsmall()
                        .ghost()
                        .label("✕")
                        .tooltip("Delete this preset")
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.delete_preset(i, cx);
                        })),
                )
            });
            list = list.child(el);
        }
        if active.is_none() {
            list = list.child(row(
                "preset-custom".into(),
                "Custom".into(),
                "Your own settings, below".into(),
                true,
            ));
        }

        let save = active.is_none().then(|| {
            v_flex().gap_1().child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.preset_name).small().disabled(busy)),
                    )
                    .child(
                        Button::new("save-preset")
                            .small()
                            .outline()
                            .label("Save preset")
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_preset(window, cx)),
                            ),
                    ),
            )
        });
        let toggle = active.is_some().then(|| {
            Button::new("customize")
                .small()
                .ghost()
                .label(if self.show_custom {
                    "Hide settings"
                } else {
                    "Customize…"
                })
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_custom = !this.show_custom;
                    cx.notify();
                }))
        });

        v_flex()
            .gap_2()
            .child(list)
            .children(save)
            .children(
                self.preset_error
                    .clone()
                    .map(|e| div().text_xs().text_color(err).child(e)),
            )
            .children(toggle.map(|t| h_flex().child(t)))
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy();
        let show_details = self.show_custom || self.active_preset(cx).is_none();
        let presets = self.render_presets(cx);
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let section = |title: &'static str| {
            div()
                .pt_2()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(title.to_uppercase())
        };
        let caption = |text: SharedString| div().text_xs().text_color(muted).child(text);
        let num = |state: &Entity<InputState>, unit: &'static str, enabled: bool| {
            div().w(px(130.)).child(
                NumberInput::new(state)
                    .small()
                    .suffix(unit)
                    .disabled(busy || !enabled),
            )
        };
        let slider = |state: &Entity<SliderState>| {
            div()
                .h(px(20.))
                .flex_none()
                .child(Slider::new(state).disabled(busy))
        };

        let mode_index = ModeKind::ALL.iter().position(|(m, _)| *m == self.mode);
        let modes = RadioGroup::vertical("mode")
            .children(
                ModeKind::ALL
                    .iter()
                    .map(|(_, label)| Radio::new(*label).label(*label)),
            )
            .selected_index(mode_index)
            .disabled(busy)
            .on_click(cx.listener(|this, i: &usize, _, cx| {
                if let Some((m, _)) = ModeKind::ALL.get(*i) {
                    this.mode = *m;
                    this.settings_changed(cx);
                }
            }));

        let size_controls = match self.mode {
            ModeKind::Fit => v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .justify_between()
                        .child(
                            self.checkbox("use-w", "Max width", self.use_width, cx, |s, v| {
                                s.use_width = v
                            }),
                        )
                        .child(num(&self.width, "px", self.use_width)),
                )
                .child(
                    h_flex()
                        .justify_between()
                        .child(
                            self.checkbox("use-h", "Max height", self.use_height, cx, |s, v| {
                                s.use_height = v
                            }),
                        )
                        .child(num(&self.height, "px", self.use_height)),
                ),
            ModeKind::LongEdge => h_flex()
                .justify_between()
                .child(div().text_sm().child("Long edge"))
                .child(num(&self.edge, "px", true)),
            ModeKind::Percent => v_flex()
                .gap_2()
                .child(caption(
                    format!("Scale to {}%", Self::slider_u32(&self.percent, cx)).into(),
                ))
                .child(slider(&self.percent)),
            ModeKind::Crop | ModeKind::Stretch => h_flex()
                .gap_2()
                .child(num(&self.width, "px", true))
                .child("×")
                .child(num(&self.height, "px", true)),
            ModeKind::Original => v_flex(),
        };

        let format_labels: Vec<SharedString> = OutputFormat::ALL
            .iter()
            .map(|f| f.short_label().into())
            .collect();
        let format_index = OutputFormat::ALL
            .iter()
            .position(|f| *f == self.format)
            .unwrap_or(0);
        let formats = self.segmented(
            "format",
            &format_labels,
            format_index,
            busy,
            cx,
            |this, i, cx| {
                this.format = OutputFormat::ALL[i];
                this.settings_changed(cx);
            },
        );

        let details = v_flex()
            .gap_3()
            .child(div().h(px(1.)).bg(border))
            .child(section("Image sizing"))
            .child(modes)
            .child(size_controls)
            .when(self.mode != ModeKind::Original, |el| {
                el.child(
                    self.checkbox("no-up", "Don't enlarge", self.no_upscale, cx, |s, v| {
                        s.no_upscale = v
                    }),
                )
            })
            .child(div().h(px(1.)).bg(border))
            .child(section("File settings"))
            .child(formats)
            .child(caption(
                format!("JPEG quality: {}", Self::slider_u32(&self.quality, cx)).into(),
            ))
            .child(slider(&self.quality))
            .when(self.format == OutputFormat::WebP, |el| {
                el.child(caption("WebP is saved lossless".into()))
            })
            .child(
                h_flex()
                    .justify_between()
                    .child(self.checkbox(
                        "limit",
                        "Limit file size",
                        self.limit_size,
                        cx,
                        |s, v| s.limit_size = v,
                    ))
                    .child(num(&self.max_kb, "KB", self.limit_size)),
            )
            .child(div().h(px(1.)).bg(border))
            .child(section("File naming"))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child("Suffix"))
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.suffix).small().disabled(busy)),
                    ),
            );

        let body = v_flex()
            .id("settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Export settings"),
                    )
                    .child(
                        Button::new("app-settings")
                            .ghost()
                            .small()
                            .label("Settings…")
                            .tooltip("Models, API key and files (⌘,)")
                            .on_click(|_, _, cx| crate::settings_window::open(cx)),
                    ),
            )
            .child(section("Presets"))
            .child(presets)
            .when(show_details, |el| el.child(details));

        let n = self.photos.len();
        let done = self
            .photos
            .iter()
            .filter(|p| matches!(p.status, Status::Done(_)))
            .count();
        let failed = self
            .photos
            .iter()
            .filter(|p| matches!(p.status, Status::Failed(_)))
            .count();
        let summary: SharedString = if busy {
            format!("Exporting… {} left", self.exporting).into()
        } else if done + failed > 0 {
            format!(
                "{done} exported{}",
                if failed > 0 {
                    format!(", {failed} failed")
                } else {
                    String::new()
                }
            )
            .into()
        } else {
            "".into()
        };

        let footer = v_flex()
            .p_4()
            .gap_2()
            .border_t_1()
            .border_color(border)
            .when(!summary.is_empty(), |el| el.child(caption(summary)))
            .child(
                Button::new("export-one")
                    .outline()
                    .label("Export selected")
                    .disabled(busy || self.selected.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(i) = this.selected {
                            this.ask_export(vec![i], cx);
                        }
                    })),
            )
            .child(
                Button::new("export-all")
                    .primary()
                    .label(format!("Export all ({n})"))
                    .loading(busy)
                    .disabled(busy || n == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let all = (0..this.photos.len()).collect();
                        this.ask_export(all, cx);
                    })),
            );

        v_flex()
            .w(px(340.))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(border)
            .child(body)
            .child(footer)
    }
}

impl Render for Zipix {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scale_factor = window.scale_factor();
        let garbage = std::mem::take(&mut self.garbage);
        let live = [
            self.preview.before.as_ref(),
            self.preview.after.as_ref(),
            self.preview.oriented.as_ref(),
            self.preview.before_full.as_ref(),
            self.preview.after_full.as_ref(),
            self.source.as_ref().map(|s| &s.before),
        ];
        for image in garbage {
            // An unchanged copy shows the original as "after": keep images still on screen.
            if live.iter().flatten().any(|l| Arc::ptr_eq(l, &image)) {
                continue;
            }
            // Freeing a texture that was never uploaded is harmless.
            window.drop_image(image).ok();
        }
        let theme = cx.theme();
        let (bg, fg, drop_bg) = (
            theme.background,
            theme.foreground,
            theme.primary.opacity(0.08),
        );
        h_flex()
            .id("root")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_prev))
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_remove))
            .on_action(cx.listener(Self::on_rotate_left))
            .on_action(cx.listener(Self::on_rotate_right))
            .on_action(cx.listener(Self::on_exit_crop))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_fit))
            .on_action(cx.listener(Self::on_zoom_actual))
            .on_action(cx.listener(|this, _: &AddPhotos, _, cx| {
                if !this.busy() {
                    this.prompt(false, true, cx, Self::add_paths);
                }
            }))
            .on_action(cx.listener(|this, _: &AddFolder, _, cx| {
                if !this.busy() {
                    this.prompt(true, true, cx, Self::add_paths);
                }
            }))
            .on_action(cx.listener(|this, _: &ExportSelected, _, cx| {
                if let Some(i) = this.selected {
                    this.ask_export(vec![i], cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ExportAll, _, cx| {
                let all = (0..this.photos.len()).collect();
                this.ask_export(all, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleExportSettings, _, cx| {
                this.show_sidebar = !this.show_sidebar;
                crate::menu::set_menus(this.show_sidebar, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleCrop, window, cx| {
                if this.current().is_some() {
                    this.toggle_crop(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleBackground, _, cx| {
                this.bg_bar = !this.bg_bar;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleOriginal, _, cx| {
                this.show_before = !this.show_before;
                this.ensure_full(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ResetEdits, _, cx| {
                this.edit(cx, |e| *e = Edits::default());
            }))
            .on_action(cx.listener(|this, _: &ClearAll, _, cx| this.clear(cx)))
            // Crop drags are tracked on the whole window so they continue off the image.
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .size_full()
            .bg(bg)
            .text_color(fg)
            .child(
                v_flex()
                    .id("main")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_bg))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        if !this.busy() {
                            this.add_paths(paths.paths().iter().cloned(), cx);
                        }
                    }))
                    .child(self.render_preview(cx))
                    .when(!self.photos.is_empty(), |el| {
                        el.child(self.render_filmstrip(cx))
                    }),
            )
            .when(self.show_sidebar, |el| el.child(self.render_settings(cx)))
    }
}

/// Move or resize a crop by a mouse delta (`dx`, `dy` as fractions of the image).
/// `k` is the locked width/height ratio in normalized units, if any.
fn drag_crop(r: Crop, handle: Handle, dx: f32, dy: f32, k: Option<f32>) -> Crop {
    if handle == Handle::Move {
        return Crop {
            x: (r.x + dx).clamp(0.0, 1.0 - r.w),
            y: (r.y + dy).clamp(0.0, 1.0 - r.h),
            ..r
        };
    }
    let (mut l, mut t, mut rt, mut b) = (r.x, r.y, r.x + r.w, r.y + r.h);
    let (west, east) = (
        matches!(handle, Handle::W | Handle::NW | Handle::SW),
        matches!(handle, Handle::E | Handle::NE | Handle::SE),
    );
    let (north, south) = (
        matches!(handle, Handle::N | Handle::NW | Handle::NE),
        matches!(handle, Handle::S | Handle::SW | Handle::SE),
    );
    if west {
        l = (l + dx).clamp(0.0, rt - MIN_CROP);
    }
    if east {
        rt = (rt + dx).clamp(l + MIN_CROP, 1.0);
    }
    if north {
        t = (t + dy).clamp(0.0, b - MIN_CROP);
    }
    if south {
        b = (b + dy).clamp(t + MIN_CROP, 1.0);
    }
    if let Some(k) = k.filter(|_| handle.is_corner()) {
        // Height follows width; the opposite corner stays put.
        let max_h = if north { b } else { 1.0 - t };
        let mut h = (rt - l) / k;
        if h > max_h {
            h = max_h;
            let w = h * k;
            if west { l = rt - w } else { rt = l + w }
        }
        if north { t = b - h } else { b = t + h }
    }
    Crop {
        x: l,
        y: t,
        w: rt - l,
        h: b - t,
    }
}

/// Decode (or reuse) the source and render the export preview at screen size.
fn render_preview(
    path: PathBuf,
    cached: Option<Source>,
    settings: &Settings,
    edits: &Edits,
    oriented_only: bool,
) -> Result<Rendered, String> {
    let mut source = match cached {
        Some(s) => s,
        None => {
            let (image, format) = resize::decode(&path).map_err(|e| e.to_string())?;
            let display = fit(&image, PREVIEW_MAX);
            let before = to_render_image(&display);
            Source {
                path,
                image: Arc::new(image),
                display: Arc::new(display),
                format,
                before,
                cutout: None,
            }
        }
    };
    // Removing a background is slow (AI, remove.bg): reuse it while nothing else about it changes.
    source.cutout = match edits.background {
        None => None,
        Some(method) => match source.cutout.take().filter(|c| c.method == method) {
            Some(c) => Some(c),
            None => {
                let image = background::remove(&source.image, method, &settings.background)
                    .map_err(|e| e.to_string())?;
                let display = fit(&image, PREVIEW_MAX);
                Some(Cutout {
                    method,
                    image: Arc::new(image),
                    display: Arc::new(display),
                })
            }
        },
    };
    let (image, display) = match &source.cutout {
        Some(c) => (c.image.clone(), c.display.clone()),
        None => (source.image.clone(), source.display.clone()),
    };
    let oriented = to_render_image(&edits.orient(&display));
    if oriented_only {
        return Ok(Rendered {
            source,
            after: None,
            oriented,
            info: None,
            after_src: None,
        });
    }
    if settings.keeps_file() && edits.is_identity() {
        // Exported byte for byte: the preview is the original.
        let bytes = std::fs::metadata(&source.path).map_or(0, |m| m.len());
        let info = PreviewInfo {
            width: source.image.width(),
            height: source.image.height(),
            bytes,
            format: source.format,
            over_limit: false,
            copied: true,
        };
        let after = Some(source.before.clone());
        let after_src = Some(source.image.clone());
        return Ok(Rendered {
            source,
            after,
            oriented,
            info: Some(info),
            after_src,
        });
    }
    let rendered =
        resize::render_cutout(&image, source.format, settings, edits).map_err(|e| e.to_string())?;
    // For lossy output, show the re-decoded file so compression artifacts are visible.
    let shown = if rendered.format == ImageFormat::Jpeg {
        image::load_from_memory(&rendered.data).map_err(|e| e.to_string())?
    } else {
        rendered.image.clone()
    };
    let info = PreviewInfo {
        width: rendered.image.width(),
        height: rendered.image.height(),
        bytes: rendered.data.len() as u64,
        format: rendered.format,
        over_limit: rendered.over_limit,
        copied: false,
    };
    let after = Some(to_render_image(&fit(&shown, PREVIEW_MAX)));
    Ok(Rendered {
        source,
        after,
        oriented,
        info: Some(info),
        after_src: Some(Arc::new(shown)),
    })
}

/// Downscale to fit in `max`×`max`, never upscaling.
fn fit(img: &DynamicImage, max: u32) -> DynamicImage {
    if img.width().max(img.height()) <= max {
        img.clone()
    } else {
        img.resize(max, max, image::imageops::FilterType::Triangle)
    }
}

fn to_render_image(img: &DynamicImage) -> Arc<RenderImage> {
    let mut buf = img.to_rgba8();
    for px in buf.pixels_mut() {
        px.0.swap(0, 2); // GPUI textures are BGRA.
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))
}

#[cfg(test)]
mod tests {
    use super::{Crop, Handle, MIN_CROP, drag_crop};

    const R: Crop = Crop {
        x: 0.2,
        y: 0.2,
        w: 0.4,
        h: 0.4,
    };

    #[test]
    fn move_stays_inside_image() {
        let c = drag_crop(R, Handle::Move, 0.9, -0.9, None);
        assert!((c.x - 0.6).abs() < 1e-6 && c.y.abs() < 1e-6 && (c.w - 0.4).abs() < 1e-6);
    }

    #[test]
    fn edge_drag_resizes_one_side_with_minimum() {
        let c = drag_crop(R, Handle::E, 0.1, 0.5, None);
        assert!((c.w - 0.5).abs() < 1e-6 && (c.h - 0.4).abs() < 1e-6);
        let c = drag_crop(R, Handle::W, 0.9, 0.0, None);
        assert!((c.w - MIN_CROP).abs() < 1e-6);
    }

    #[test]
    fn locked_corner_keeps_ratio_and_opposite_corner() {
        let c = drag_crop(R, Handle::NW, -0.1, 0.0, Some(2.0));
        assert!((c.w / c.h - 2.0).abs() < 1e-5);
        assert!((c.x + c.w - 0.6).abs() < 1e-6 && (c.y + c.h - 0.6).abs() < 1e-6);
        // Growing past the top edge is capped and the width follows.
        let c = drag_crop(R, Handle::NE, 0.4, 0.0, Some(0.5));
        assert!(c.y >= 0.0 && (c.w / c.h - 0.5).abs() < 1e-5);
    }
}
