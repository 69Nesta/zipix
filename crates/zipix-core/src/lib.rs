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
//! To work in memory instead of on files, use [`decode`] and [`render`].
//! [`process`] handles one photo at a time; run it on many threads (e.g. with
//! `rayon`) for a batch.

pub mod preset;
pub mod resize;

pub use preset::Preset;
pub use resize::{
    Crop, Edits, Error, Outcome, OutputFormat, Rendered, Settings, SizeMode, decode, process,
    render,
};
