#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod resize;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

fn main() {
    // Files or folders given on the command line (or via "Open with") are loaded at start.
    let initial: Vec<std::path::PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        app::bind_keys(cx);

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
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| app::Zipix::new(initial.clone(), window, cx))
        })
        .expect("failed to open window");
        cx.activate(true);
    });
}
