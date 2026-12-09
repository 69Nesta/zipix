//! The image engine of [zipix](https://github.com/69Nesta/zipix), without its UI:
//! decode a photo, apply edits (rotate, flip, straighten, crop), resize it and
//! encode it, optionally under a maximum file size.
//!
//! ```no_run
//! use zipix_core::{Edits, OutputFormat, Settings, SizeMode, process};
//!
//! let settings = Settings {
//!     size: SizeMode::LongEdge(2048),
//!     format: OutputFormat::Jpeg,
//!     quality: 82,
//!     max_bytes: Some(500 * 1024),
//!     out_dir: Some("out".into()),
//!     suffix: "_web".into(),
//!     ..Settings::default()
//! };
//! let mut edits = Edits::default();
//! edits.rotate_cw();
//! let done = process("photo.jpg".as_ref(), &settings, &edits)?;
//! println!("{} ({}×{}, {} bytes)", done.output.display(), done.width, done.height, done.bytes);
//! # Ok::<(), zipix_core::Error>(())
//! ```
//!
//! The same presets as the app:
//!
//! ```
//! let web = zipix_core::preset::find("web").unwrap();
//! let settings = web.settings();
//! assert_eq!(settings.suffix, "_web");
//! ```
//!
//! Backgrounds can be removed too, by color, with a local AI model (`ai` feature)
//! or with remove.bg (`api` feature):
//!
//! ```no_run
//! use zipix_core::{Background, Edits, Settings, process};
//!
//! let edits = Edits { background: Some(Background::AUTO_COLOR), ..Edits::default() };
//! // Saved as PNG (or WebP), with a transparent background.
//! process("product.jpg".as_ref(), &Settings::default(), &edits)?;
//! # Ok::<(), zipix_core::Error>(())
//! ```
//!
//! [`mask`] works on black-and-white masks: connected regions with their bounding
//! boxes, hole filling, and dilation, erosion and closing with a square.
//!
//! ```
//! use image::{GrayImage, Luma};
//! use zipix_core::mask::{self, Connectivity};
//!
//! // A ring, filled into a solid square, then found as one region.
//! let ring = GrayImage::from_fn(9, 9, |x, y| {
//!     let edge = x == 2 || x == 6 || y == 2 || y == 6;
//!     Luma([if (2..7).contains(&x) && (2..7).contains(&y) && edge { 255 } else { 0 }])
//! });
//! let solid = mask::fill_holes(&ring, Connectivity::Four);
//! let (_labels, regions) = mask::connected_components(&solid, Connectivity::Eight);
//! assert_eq!((regions[0].x, regions[0].width, regions[0].area), (2, 5, 25));
//! ```
//!
//! To work in memory instead of on files, use [`decode`] and [`render`].
//! [`process`] handles one photo at a time; run it on many threads (e.g. with
//! `rayon`) for a batch.

pub mod background;
pub mod mask;
pub mod preset;
pub mod resize;

pub use background::Background;
pub use preset::Preset;
pub use resize::{
    Crop, Edits, Error, Outcome, OutputFormat, Rendered, Settings, SizeMode, decode, process,
    render,
};
