//! Command-line mode: `zipix export ...` resizes and converts photos without
//! opening a window, with the same presets and settings as the app.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;

use crate::preset;
use crate::resize::{self, Edits, OutputFormat, Settings, SizeMode, human_size};
use zipix_core::background::{self, AiModel, Background};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "\
zipix: resize, crop and convert photos in batch.

Usage:
  zipix [PHOTOS OR FOLDERS...]           Open the app (with these photos)
  zipix export [OPTIONS] <PHOTOS OR FOLDERS...>
                                         Export without opening a window
  zipix presets                          List the presets
  zipix models [download|remove <fast|best|all>]
                                         List, download or delete the background models
  zipix api-key [set <KEY>|remove]       Show, save or delete the remove.bg API key
  zipix settings                         Show where zipix keeps its models, key and presets
  zipix help | --help                    Show this help
  zipix --version                        Show the version

Export options (start from a preset, then override any setting):
  -p, --preset <NAME>     Preset to start from (default: Original)
  -o, --out <DIR>         Output folder (default: a `resized` folder next to each photo)
  -s, --suffix <TEXT>     Added to file names, e.g. _web (default: the preset's)

  Size (pick one):
      --original-size     Keep the original size
      --width <PX>        Fit to this width (combine with --height to fit in a box)
      --height <PX>       Fit to this height
      --long-edge <PX>    Scale so the longer side is this long
      --percent <N>       Scale by a percentage
      --crop <WxH>        Exact size, scaled to cover then center-cropped
      --stretch <WxH>     Exact size, stretched
      --upscale           Allow making photos larger than the original

  Format:
  -f, --format <FMT>      jpeg, png, webp, gif, bmp or same
  -q, --quality <1-100>   JPEG quality
      --max-kb <KB>       Maximum file size: lower quality, then size, until it fits
      --no-max-kb         Remove the preset's file size limit

  Edits (applied to every photo, before resizing):
      --rotate <DEG>      90, 180 or 270 (clockwise), or -90
      --flip-h            Mirror horizontally
      --flip-v            Mirror vertically

  Background removal (the photo is saved as PNG unless the format is PNG or WebP):
      --remove-bg <HOW>   ai: a local model (downloaded once)
                          color: a plain backdrop, cleared from the edges
                          api: the remove.bg service (uploads each photo, uses credits)
      --bg-quality <Q>    For ai: best (default, 170 MB model, about 1 s a photo)
                          or fast (4.5 MB model, about 5 times faster, softer edges)
      --bg-color <RRGGBB> Backdrop color for `color` (default: the edges' color)
      --bg-tolerance <N>  How far from that color still counts, 0-255 (default 40)
      --remove-bg-key <KEY>
                          remove.bg API key (default: $REMOVE_BG_API_KEY, or the
                          key saved in the app)

  Other:
  -j, --jobs <N>          Photos processed at once (default: all CPU cores)

Folders are scanned for images (not their subfolders). Supported inputs:
jpg, jpeg, png, webp, gif, bmp.

Examples:
  zipix export -p Web ~/Pictures/trip
  zipix export --long-edge 1600 -f webp -o out *.jpg
  zipix export -p Email --max-kb 300 photo.png
  zipix export --remove-bg ai --long-edge 1200 product.jpg
";

/// Whether the arguments ask for the command-line mode rather than the app.
pub fn wants_cli(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        // A photo or folder called "export" still opens in the app.
        Some(cmd @ ("export" | "presets" | "models" | "api-key" | "settings" | "help")) => {
            !Path::new(cmd).exists()
        }
        Some("-h" | "--help" | "-V" | "--version") => true,
        _ => false,
    }
}

pub fn run(args: Vec<String>) -> ExitCode {
    attach_console();
    let mut args = args.into_iter();
    match args.next().as_deref() {
        Some("export") => match parse_export(args) {
            Ok(Command::Export(job)) => export(&job),
            Ok(Command::Help) => {
                print!("{HELP}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("zipix: {e}\nRun `zipix --help` for the options.");
                ExitCode::from(2)
            }
        },
        Some("presets") => {
            for p in preset::all() {
                let name = if p.builtin {
                    p.name.clone()
                } else {
                    format!("{} (saved)", p.name)
                };
                println!("{name:<20} {}", p.describe());
            }
            ExitCode::SUCCESS
        }
        Some("models") => usage(models(&args.collect::<Vec<_>>())),
        Some("api-key") => usage(api_key(&args.collect::<Vec<_>>())),
        Some("settings") => {
            settings();
            ExitCode::SUCCESS
        }
        Some("-V" | "--version") => {
            println!("zipix {VERSION}");
            ExitCode::SUCCESS
        }
        _ => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
    }
}

/// A usage error exits with 2, after the message.
fn usage(result: Result<ExitCode, String>) -> ExitCode {
    result.unwrap_or_else(|e| {
        eprintln!("zipix: {e}\nRun `zipix --help` for the options.");
        ExitCode::from(2)
    })
}

/// `zipix models [download|remove <fast|best|all>]`
fn models(args: &[String]) -> Result<ExitCode, String> {
    let which = |name: Option<&String>| -> Result<Vec<AiModel>, String> {
        match name.map(String::as_str) {
            Some("all") => Ok(AiModel::ALL.to_vec()),
            Some(n) => AiModel::from_name(n)
                .map(|m| vec![m])
                .ok_or_else(|| format!("unknown model `{n}`: use fast, best or all")),
            None => Err("say which model: fast, best or all".into()),
        }
    };
    match args.first().map(String::as_str) {
        None | Some("list") => {
            for m in AiModel::ALL {
                let state = if background::model_ready(m) {
                    "downloaded"
                } else {
                    "not downloaded"
                };
                println!(
                    "{:<5} {:<13} {:>8}  {state}",
                    m.name(),
                    m.network(),
                    human_size(m.bytes())
                );
            }
            if let Some(dir) = background::models_dir() {
                println!("\nFolder: {}", dir.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Some("download") => {
            let mut code = ExitCode::SUCCESS;
            for m in which(args.get(1))? {
                if background::model_ready(m) {
                    println!("{}: already downloaded", m.name());
                    continue;
                }
                if !download(m) {
                    code = ExitCode::FAILURE;
                }
            }
            Ok(code)
        }
        Some("remove" | "rm" | "delete") => {
            let mut code = ExitCode::SUCCESS;
            for m in which(args.get(1))? {
                match background::remove_model(m) {
                    Ok(true) => println!("{}: removed ({})", m.name(), human_size(m.bytes())),
                    Ok(false) => println!("{}: not downloaded", m.name()),
                    Err(e) => {
                        eprintln!("zipix: couldn't remove the {} model: {e}", m.name());
                        code = ExitCode::FAILURE;
                    }
                }
            }
            Ok(code)
        }
        Some(other) => Err(format!(
            "unknown `models` command `{other}`: use list, download or remove"
        )),
    }
}

/// Download a model, showing progress. Returns whether it worked.
fn download(model: AiModel) -> bool {
    eprintln!(
        "Downloading the {} background model ({})…",
        model.name(),
        human_size(model.bytes())
    );
    let mut last = u64::MAX;
    let result = background::download_model(model, &mut |done, total| {
        let pct = done * 100 / total.max(1);
        if pct != last {
            last = pct;
            eprint!("\r  {pct}% of {}", human_size(total));
        }
    });
    eprintln!();
    match result {
        Ok(_) => true,
        Err(e) => {
            eprintln!("zipix: {e}");
            false
        }
    }
}

/// `zipix api-key [set <KEY>|remove]`
fn api_key(args: &[String]) -> Result<ExitCode, String> {
    let saved = |result: std::io::Result<()>, done: &str| match result {
        Ok(()) => {
            println!("{done}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("zipix: couldn't change the saved key: {e}");
            ExitCode::FAILURE
        }
    };
    match args.first().map(String::as_str) {
        None | Some("show" | "status") => {
            println!("{}", key_status());
            Ok(ExitCode::SUCCESS)
        }
        Some("set") => match args.get(1).map(|k| k.trim()) {
            Some(key) if !key.is_empty() => Ok(saved(
                background::store_api_key(key),
                "remove.bg API key saved",
            )),
            _ => Err("give the key: zipix api-key set <KEY>".into()),
        },
        Some("remove" | "rm" | "delete") => Ok(saved(
            background::store_api_key(""),
            "remove.bg API key removed",
        )),
        Some(other) => Err(format!(
            "unknown `api-key` command `{other}`: use set or remove"
        )),
    }
}

/// Where the remove.bg key comes from, with the key itself masked.
fn key_status() -> String {
    use background::KeySource;
    match background::api_key_source() {
        Some(KeySource::Env) => "remove.bg API key: from $REMOVE_BG_API_KEY".into(),
        Some(KeySource::Saved) => format!(
            "remove.bg API key: saved ({})",
            mask_key(&background::stored_api_key().unwrap_or_default())
        ),
        None => "remove.bg API key: none (zipix api-key set <KEY>)".into(),
    }
}

/// `abcd…wxyz`: enough to recognize a key without showing it.
fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "•".repeat(chars.len());
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

/// `zipix settings`
fn settings() {
    println!("zipix {VERSION}\n");
    println!("Background models:");
    for m in AiModel::ALL {
        let state = if background::model_ready(m) {
            "downloaded"
        } else {
            "not downloaded"
        };
        println!(
            "  {:<5} {:<13} {:>8}  {state}",
            m.name(),
            m.network(),
            human_size(m.bytes())
        );
    }
    println!("\n{}", key_status());
    let saved = preset::all().iter().filter(|p| !p.builtin).count();
    println!("Saved presets: {saved}\n");
    let path = |p: Option<PathBuf>| p.map_or("-".into(), |p| p.display().to_string());
    println!("Models folder:  {}", path(background::models_dir()));
    println!("API key file:   {}", path(background::api_key_path()));
    println!("Presets file:   {}", path(preset::user_presets_path()));
}

#[derive(Debug)]
enum Command {
    Export(Job),
    Help,
}

#[derive(Debug)]
struct Job {
    inputs: Vec<PathBuf>,
    settings: Settings,
    edits: Edits,
    jobs: Option<usize>,
}

fn parse_export(args: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut args = args.peekable();
    let mut inputs = Vec::new();
    let mut preset_name = None;
    let mut out_dir = None;
    let mut suffix = None;
    let mut size = None;
    let (mut width, mut height) = (None, None);
    let mut upscale = false;
    let mut format = None;
    let mut quality = None;
    let mut max_kb: Option<Option<u32>> = None;
    let mut edits = Edits::default();
    let mut jobs = None;
    let mut remove_bg = None;
    let mut bg_color = None;
    let mut bg_tolerance = None;
    let mut bg_quality = None;
    let mut api_key = None;

    while let Some(arg) = args.next() {
        // Accept both `--opt value` and `--opt=value`.
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_owned(), Some(v.to_owned())),
            _ => (arg.clone(), None),
        };
        let mut value = || -> Result<String, String> {
            inline
                .clone()
                .or_else(|| args.next())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "-p" | "--preset" => preset_name = Some(value()?),
            "-o" | "--out" => out_dir = Some(PathBuf::from(value()?)),
            "-s" | "--suffix" => suffix = Some(value()?),
            "--original-size" => size = Some(SizeMode::Original),
            "--width" => width = Some(number(&flag, &value()?)?),
            "--height" => height = Some(number(&flag, &value()?)?),
            "--long-edge" => size = Some(SizeMode::LongEdge(number(&flag, &value()?)?)),
            "--percent" => size = Some(SizeMode::Percent(number(&flag, &value()?)?)),
            "--crop" => {
                let (width, height) = dims(&flag, &value()?)?;
                size = Some(SizeMode::Crop { width, height });
            }
            "--stretch" => {
                let (width, height) = dims(&flag, &value()?)?;
                size = Some(SizeMode::Stretch { width, height });
            }
            "--upscale" => upscale = true,
            "-f" | "--format" => format = Some(parse_format(&value()?)?),
            "-q" | "--quality" => {
                let q: u8 = number(&flag, &value()?)?;
                if !(1..=100).contains(&q) {
                    return Err(format!("{flag} must be between 1 and 100"));
                }
                quality = Some(q);
            }
            "--max-kb" => max_kb = Some(Some(number(&flag, &value()?)?)),
            "--no-max-kb" => max_kb = Some(None),
            "--rotate" => match value()?.as_str() {
                "0" => {}
                "90" => edits.rotate_cw(),
                "180" => {
                    edits.rotate_cw();
                    edits.rotate_cw();
                }
                "270" | "-90" => edits.rotate_ccw(),
                v => return Err(format!("{flag} takes 90, 180, 270 or -90, not {v}")),
            },
            "--flip-h" => edits.flip_horizontal(),
            "--flip-v" => edits.flip_vertical(),
            "--remove-bg" => {
                remove_bg = Some(match value()?.to_ascii_lowercase().as_str() {
                    "ai" => Background::Ai(AiModel::Best),
                    "api" | "remove.bg" | "removebg" => Background::Api,
                    "color" | "colour" => Background::AUTO_COLOR,
                    v => return Err(format!("{flag} takes ai, color or api, not {v:?}")),
                });
            }
            "--bg-quality" => {
                bg_quality = Some(match value()?.to_ascii_lowercase().as_str() {
                    "fast" => AiModel::Fast,
                    "best" => AiModel::Best,
                    v => return Err(format!("{flag} takes fast or best, not {v:?}")),
                });
            }
            "--bg-color" => bg_color = Some(parse_color(&flag, &value()?)?),
            "--bg-tolerance" => bg_tolerance = Some(number::<u8>(&flag, &value()?)?),
            "--remove-bg-key" => api_key = Some(value()?),
            "-j" | "--jobs" => jobs = Some(number::<usize>(&flag, &value()?)?.max(1)),
            "--" => inputs.extend(args.by_ref().map(PathBuf::from)),
            f if f.starts_with('-') && f.len() > 1 => return Err(format!("unknown option {f}")),
            _ => inputs.push(PathBuf::from(arg)),
        }
    }

    if width.is_some() || height.is_some() {
        if size.is_some() {
            return Err("--width/--height can't be combined with another size option".into());
        }
        size = Some(SizeMode::Fit { width, height });
    }

    if bg_color.is_some() || bg_tolerance.is_some() {
        match remove_bg {
            None | Some(Background::Color { .. }) => {
                remove_bg = Some(Background::Color {
                    color: bg_color,
                    tolerance: bg_tolerance.unwrap_or(Background::DEFAULT_TOLERANCE),
                });
            }
            Some(_) => {
                return Err("--bg-color and --bg-tolerance only apply to --remove-bg color".into());
            }
        }
    }
    if let Some(quality) = bg_quality {
        match remove_bg {
            Some(Background::Ai(_)) => remove_bg = Some(Background::Ai(quality)),
            _ => return Err("--bg-quality only applies to --remove-bg ai".into()),
        }
    }
    edits.background = remove_bg;

    let presets = preset::all();
    let preset = match &preset_name {
        None => &presets[0],
        Some(name) => presets
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| {
                let names: Vec<&str> = presets.iter().map(|p| p.name.as_str()).collect();
                format!("no preset named {name:?}; try one of: {}", names.join(", "))
            })?,
    };
    let v = preset.values;
    let settings = Settings {
        size: size.unwrap_or(v.size),
        no_upscale: if upscale { false } else { v.no_upscale },
        format: format.unwrap_or(v.format),
        quality: quality.unwrap_or(v.quality),
        max_bytes: max_kb.unwrap_or(v.max_kb).map(|kb| u64::from(kb) * 1024),
        out_dir,
        suffix: suffix.unwrap_or_else(|| preset.suffix.clone()),
        background: background::Options {
            api_key,
            api_preview: false,
        },
    };

    if inputs.is_empty() {
        return Err("no photos or folders given".into());
    }
    Ok(Command::Export(Job {
        inputs,
        settings,
        edits,
        jobs,
    }))
}

fn number<T: std::str::FromStr>(flag: &str, v: &str) -> Result<T, String> {
    v.trim()
        .parse()
        .map_err(|_| format!("{flag} expects a whole number, not {v:?}"))
}

/// `1080x1350` (also `1080X1350` or `1080×1350`).
fn dims(flag: &str, v: &str) -> Result<(u32, u32), String> {
    let (w, h) = v
        .split_once(['x', 'X', '×'])
        .ok_or_else(|| format!("{flag} expects WIDTHxHEIGHT, e.g. 1080x1350"))?;
    let (w, h): (u32, u32) = (number(flag, w)?, number(flag, h)?);
    if w == 0 || h == 0 {
        return Err(format!("{flag} sizes must be above 0"));
    }
    Ok((w, h))
}

/// `RRGGBB` or `#RRGGBB`.
fn parse_color(flag: &str, v: &str) -> Result<[u8; 3], String> {
    let hex = v.trim().trim_start_matches('#');
    let bad = || format!("{flag} expects a hex color like ffffff, not {v:?}");
    if hex.len() != 6 || !hex.is_ascii() {
        return Err(bad());
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| bad());
    Ok([channel(0)?, channel(2)?, channel(4)?])
}

fn parse_format(v: &str) -> Result<OutputFormat, String> {
    Ok(match v.to_ascii_lowercase().as_str() {
        "jpeg" | "jpg" => OutputFormat::Jpeg,
        "png" => OutputFormat::Png,
        "webp" => OutputFormat::WebP,
        "gif" => OutputFormat::Gif,
        "bmp" => OutputFormat::Bmp,
        "same" | "original" => OutputFormat::SameAsInput,
        _ => {
            return Err(format!(
                "unknown format {v:?}; use jpeg, png, webp, gif, bmp or same"
            ));
        }
    })
}

/// Expands folders into the images they contain; files are kept as given.
fn collect_inputs(inputs: &[PathBuf]) -> (Vec<PathBuf>, Vec<String>) {
    let mut files = Vec::new();
    let mut problems = Vec::new();
    for input in inputs {
        if input.is_dir() {
            match resize::images_in_dir(input) {
                Ok(found) if found.is_empty() => {
                    problems.push(format!("{}: no images in this folder", input.display()));
                }
                Ok(found) => files.extend(found),
                Err(e) => problems.push(format!("{}: {e}", input.display())),
            }
        } else if input.is_file() {
            files.push(input.clone());
        } else {
            problems.push(format!("{}: no such file or folder", input.display()));
        }
    }
    (files, problems)
}

fn export(job: &Job) -> ExitCode {
    let (files, problems) = collect_inputs(&job.inputs);
    for p in &problems {
        eprintln!("zipix: {p}");
    }
    if files.is_empty() {
        eprintln!("zipix: nothing to export");
        return ExitCode::FAILURE;
    }
    if let Some(Background::Ai(model)) = job.edits.background
        && !background::model_ready(model)
        && !download(model)
    {
        return ExitCode::FAILURE;
    }

    let failed = AtomicUsize::new(0);
    let (saved_from, saved_to) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let work = || {
        files.par_iter().for_each(
            |path| match resize::process(path, &job.settings, &job.edits) {
                Ok(o) => {
                    let before = std::fs::metadata(path).map_or(0, |m| m.len());
                    saved_from.fetch_add(usize::try_from(before).unwrap_or(0), Ordering::Relaxed);
                    saved_to.fetch_add(usize::try_from(o.bytes).unwrap_or(0), Ordering::Relaxed);
                    let mut line = format!(
                        "{} → {}  {}×{} · {}",
                        path.display(),
                        o.output.display(),
                        o.width,
                        o.height,
                        human_size(o.bytes)
                    );
                    if o.over_limit {
                        let _ = write!(line, " (still over the size limit)");
                    }
                    println!("{line}");
                }
                Err(e) => {
                    failed.fetch_add(1, Ordering::Relaxed);
                    eprintln!("zipix: {}: {e}", path.display());
                }
            },
        );
    };
    match job.jobs {
        Some(n) => match rayon::ThreadPoolBuilder::new().num_threads(n).build() {
            Ok(pool) => pool.install(work),
            Err(_) => work(),
        },
        None => work(),
    }

    let failed = failed.into_inner();
    let (from, to) = (saved_from.into_inner(), saved_to.into_inner());
    let mut summary = format!(
        "Exported {} of {} photos",
        files.len() - failed,
        files.len()
    );
    if from > 0 {
        let _ = write!(
            summary,
            ": {} → {}",
            human_size(from as u64),
            human_size(to as u64)
        );
    }
    eprintln!("{summary}");
    if failed == 0 && problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Release builds on Windows are GUI programs with no console of their own:
/// borrow the terminal zipix was started from so output shows up there.
#[cfg(windows)]
fn attach_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: plain Win32 call with no pointers; failing just means no console.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_console() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Job, String> {
        match parse_export(args.iter().map(|s| (*s).to_owned()))? {
            Command::Export(job) => Ok(job),
            Command::Help => Err("help".into()),
        }
    }

    #[test]
    fn defaults_to_the_original_preset() {
        let job = parse(&["a.jpg"]).unwrap();
        assert!(job.settings.keeps_file());
        assert!(job.edits.is_identity());
        assert_eq!(job.inputs, vec![PathBuf::from("a.jpg")]);
    }

    #[test]
    fn options_override_the_preset() {
        let job = parse(&[
            "-p",
            "web",
            "--width=800",
            "--height",
            "600",
            "-f",
            "png",
            "-o",
            "out",
            "a.jpg",
            "b.png",
        ])
        .unwrap();
        let s = &job.settings;
        assert_eq!(
            s.size,
            SizeMode::Fit {
                width: Some(800),
                height: Some(600)
            }
        );
        assert_eq!(s.format, OutputFormat::Png);
        assert_eq!(s.suffix, "_web");
        assert_eq!(s.out_dir.as_deref(), Some(Path::new("out")));
        assert_eq!(job.inputs.len(), 2);
    }

    #[test]
    fn parses_sizes_and_edits() {
        let job = parse(&[
            "--crop",
            "1080x1350",
            "--rotate",
            "-90",
            "--flip-h",
            "a.jpg",
        ])
        .unwrap();
        assert_eq!(
            job.settings.size,
            SizeMode::Crop {
                width: 1080,
                height: 1350
            }
        );
        assert_eq!(job.edits.quarter_turns, 3);
        let job = parse(&["-p", "email", "--no-max-kb", "a.jpg"]).unwrap();
        assert_eq!(job.settings.max_bytes, None);
    }

    #[test]
    fn parses_background_removal() {
        let job = parse(&["--remove-bg", "ai", "a.jpg"]).unwrap();
        assert_eq!(job.edits.background, Some(Background::Ai(AiModel::Best)));
        let job = parse(&["--remove-bg", "ai", "--bg-quality", "fast", "a.jpg"]).unwrap();
        assert_eq!(job.edits.background, Some(Background::Ai(AiModel::Fast)));
        assert!(parse(&["--bg-quality", "fast", "a.jpg"]).is_err());
        let job = parse(&["--bg-color", "#00FF00", "--bg-tolerance", "60", "a.jpg"]).unwrap();
        assert_eq!(
            job.edits.background,
            Some(Background::Color {
                color: Some([0, 255, 0]),
                tolerance: 60
            })
        );
        assert!(parse(&["--remove-bg", "api", "--bg-color", "fff", "a.jpg"]).is_err());
        assert!(parse(&["--remove-bg", "magic", "a.jpg"]).is_err());
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["--nope", "a.jpg"]).is_err());
        assert!(parse(&["-q", "0", "a.jpg"]).is_err());
        assert!(parse(&["--crop", "100", "a.jpg"]).is_err());
        assert!(parse(&["-p", "missing", "a.jpg"]).is_err());
        assert!(parse(&["--long-edge", "10", "--width", "5", "a.jpg"]).is_err());
    }

    #[test]
    fn masks_keys() {
        assert_eq!(mask_key("abcdefghijkl"), "abcd…ijkl");
        assert_eq!(mask_key("short"), "•••••");
    }

    #[test]
    fn rejects_unknown_models() {
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(models(&args(&["remove", "huge"])).is_err());
        assert!(models(&args(&["download"])).is_err());
        assert!(models(&args(&["frobnicate"])).is_err());
        assert!(api_key(&args(&["set"])).is_err());
    }

    #[test]
    fn only_commands_start_the_cli() {
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(wants_cli(&args(&["export", "a.jpg"])));
        assert!(wants_cli(&args(&["--version"])));
        assert!(wants_cli(&args(&["models"])));
        assert!(wants_cli(&args(&["api-key", "remove"])));
        assert!(!wants_cli(&args(&["a.jpg"])));
        assert!(!wants_cli(&args(&[])));
    }
}
