//! Export presets: a few built in, plus the user's own, saved as JSON.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::resize::{OutputFormat, Settings, SizeMode};

/// Everything a preset sets. The output folder is not part of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Values {
    pub size: SizeMode,
    pub no_upscale: bool,
    pub format: OutputFormat,
    pub quality: u8,
    /// Maximum file size in KB.
    pub max_kb: Option<u32>,
}

impl Values {
    /// The preset values of some export settings, normalized so settings that
    /// behave the same compare equal.
    pub fn of(settings: &Settings) -> Self {
        Self {
            size: settings.size,
            // Without resizing, "don't enlarge" has no effect.
            no_upscale: settings.no_upscale || settings.size == SizeMode::Original,
            format: settings.format,
            quality: settings.quality,
            max_kb: settings
                .max_bytes
                .map(|b| u32::try_from(b / 1024).unwrap_or(u32::MAX)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(default)]
    pub suffix: String,
    pub values: Values,
    /// Built-in presets can't be deleted and aren't saved.
    #[serde(skip)]
    pub builtin: bool,
}

impl Preset {
    fn builtin(name: &str, suffix: &str, values: Values) -> Self {
        Self {
            name: name.to_owned(),
            suffix: suffix.to_owned(),
            values,
            builtin: true,
        }
    }

    /// Export settings that do what this preset does. The output folder is
    /// left unset: a `resized` folder next to each photo.
    pub fn settings(&self) -> Settings {
        let v = self.values;
        Settings {
            size: v.size,
            no_upscale: v.no_upscale,
            format: v.format,
            quality: v.quality,
            max_bytes: v.max_kb.map(|kb| u64::from(kb) * 1024),
            out_dir: None,
            suffix: self.suffix.clone(),
            background: crate::background::Options::default(),
        }
    }

    /// One line describing what the preset does, e.g. "Long edge 2048 px · JPEG 82".
    pub fn describe(&self) -> String {
        let v = &self.values;
        if v.size == SizeMode::Original
            && v.format == OutputFormat::SameAsInput
            && v.max_kb.is_none()
        {
            return "Same size and format, copied untouched".to_owned();
        }
        let size = match v.size {
            SizeMode::Original => "Original size".to_owned(),
            SizeMode::Fit { width, height } => match (width, height) {
                (Some(w), Some(h)) => format!("Fit {w}×{h} px"),
                (Some(w), None) => format!("Width {w} px"),
                (None, Some(h)) => format!("Height {h} px"),
                (None, None) => "Original size".to_owned(),
            },
            SizeMode::LongEdge(e) => format!("Long edge {e} px"),
            SizeMode::Percent(p) => format!("{p}%"),
            SizeMode::Crop { width, height } => format!("{width}×{height} px, cropped"),
            SizeMode::Stretch { width, height } => format!("{width}×{height} px, stretched"),
        };
        let format = match v.format {
            OutputFormat::Jpeg => format!("JPEG {}", v.quality),
            f => f.short_label().replace("Same", "Same format"),
        };
        let limit = v
            .max_kb
            .map(|kb| format!(" · ≤ {kb} KB"))
            .unwrap_or_default();
        format!("{size} · {format}{limit}")
    }
}

/// The presets that ship with zipix. The first one is the default.
pub fn builtins() -> Vec<Preset> {
    let jpeg = |size, quality, max_kb| Values {
        size,
        no_upscale: true,
        format: OutputFormat::Jpeg,
        quality,
        max_kb,
    };
    vec![
        Preset::builtin(
            "Original",
            "",
            Values {
                size: SizeMode::Original,
                no_upscale: true,
                format: OutputFormat::SameAsInput,
                quality: 95,
                max_kb: None,
            },
        ),
        Preset::builtin("Web", "_web", jpeg(SizeMode::LongEdge(2048), 82, None)),
        Preset::builtin(
            "Email",
            "_email",
            jpeg(SizeMode::LongEdge(1280), 75, Some(500)),
        ),
        Preset::builtin(
            "Instagram 4:5",
            "_insta",
            jpeg(
                SizeMode::Crop {
                    width: 1080,
                    height: 1350,
                },
                90,
                None,
            ),
        ),
        Preset::builtin("4K", "_4k", jpeg(SizeMode::LongEdge(3840), 92, None)),
        Preset::builtin(
            "Thumbnail",
            "_thumb",
            jpeg(
                SizeMode::Crop {
                    width: 400,
                    height: 400,
                },
                80,
                None,
            ),
        ),
    ]
}

/// Built-in and saved presets, built-in first.
pub fn all() -> Vec<Preset> {
    builtins().into_iter().chain(load_user()).collect()
}

/// The built-in or saved preset with this name, ignoring case.
pub fn find(name: &str) -> Option<Preset> {
    all()
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
}

/// Where the user's presets are saved.
pub fn user_presets_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("zipix").join("presets.json"))
}

fn file() -> Option<PathBuf> {
    user_presets_path()
}

/// The user's saved presets (in the zipix config folder, e.g.
/// `~/Library/Application Support/zipix/presets.json`). A missing or unreadable file means none.
pub fn load_user() -> Vec<Preset> {
    file()
        .and_then(|f| fs::read(f).ok())
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

pub fn save_user(presets: &[Preset]) -> std::io::Result<()> {
    let Some(path) = file() else {
        return Err(std::io::Error::other("no config folder on this system"));
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let user: Vec<&Preset> = presets.iter().filter(|p| !p.builtin).collect();
    let json = serde_json::to_vec_pretty(&user).map_err(std::io::Error::other)?;
    fs::write(path, json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preset_keeps_files() {
        let original = &builtins()[0];
        let settings = original.settings();
        assert!(settings.keeps_file());
        assert_eq!(Values::of(&settings), original.values);
    }

    #[test]
    fn presets_round_trip_through_json() {
        let mut p = builtins()[2].clone();
        p.builtin = false;
        let json = serde_json::to_string(&[&p]).unwrap();
        let back: Vec<Preset> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, vec![p]);
    }
}
