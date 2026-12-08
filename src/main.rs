#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
mod menu;
mod picker;
mod settings_window;

// The image engine lives in its own crate, usable without the UI.
use zipix_core::{preset, resize};

use std::path::PathBuf;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if cli::wants_cli(&args) {
        return cli::run(args);
    }

    // Files or folders given on the command line are loaded at start.
    let initial: Vec<PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();

    let application = gpui_kit::application();
    // Finder's "Open With" (or dropping files on the Dock icon) delivers file
    // URLs here, both at launch and while running.
    let (opened_tx, opened_rx) = async_channel::unbounded::<Vec<PathBuf>>();
    application.on_open_urls(move |urls| {
        let paths: Vec<PathBuf> = urls.iter().filter_map(|u| file_url_to_path(u)).collect();
        if !paths.is_empty() {
            // Only fails once the app is shutting down.
            let _ = opened_tx.try_send(paths);
        }
    });

    application.run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        app::bind_keys(cx);
        menu::init(cx);

        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(900.), px(600.))),
            titlebar: Some(TitlebarOptions {
                title: Some("zipix".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (main_window, view) = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| app::Zipix::new(initial.clone(), window, cx))
        })
        .expect("failed to open window");
        cx.set_global(settings_window::Main(main_window, view.downgrade()));
        cx.activate(true);

        // Closing the main window quits instead of leaving the app in the Dock.
        let main_id = main_window.window_id();
        cx.on_window_closed(move |cx, _| {
            if !cx.windows().iter().any(|w| w.window_id() == main_id) {
                cx.quit();
            }
        })
        .detach();

        cx.spawn(async move |cx| {
            while let Ok(paths) = opened_rx.recv().await {
                view.update(cx, |view, cx| view.open_paths(paths, cx));
                cx.update(|cx| cx.activate(true));
            }
        })
        .detach();
    });
    std::process::ExitCode::SUCCESS
}

/// `file:///Users/me/My%20Photo.jpg` → `/Users/me/My Photo.jpg`.
fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            // Two hex digits always fit in a byte.
            out.push(u8::try_from(hi * 16 + lo).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
    }
    #[cfg(not(unix))]
    {
        // Windows file URLs look like file:///C:/dir/file.jpg.
        let s = String::from_utf8(out).ok()?;
        Some(PathBuf::from(s.strip_prefix('/').unwrap_or(&s)))
    }
}

#[cfg(test)]
mod tests {
    use super::file_url_to_path;
    use std::path::Path;

    #[test]
    fn decodes_file_urls() {
        assert_eq!(
            file_url_to_path("file:///Users/me/My%20Photo%C3%A9.jpg").as_deref(),
            Some(Path::new("/Users/me/My Photoé.jpg"))
        );
        assert_eq!(
            file_url_to_path("file://localhost/tmp/a.png").as_deref(),
            Some(Path::new("/tmp/a.png"))
        );
        assert_eq!(file_url_to_path("https://example.com/a.png"), None);
        // A stray % is kept as-is.
        assert_eq!(
            file_url_to_path("file:///tmp/100%.jpg").as_deref(),
            Some(Path::new("/tmp/100%.jpg"))
        );
    }
}
