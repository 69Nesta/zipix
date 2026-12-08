//! The settings window: background models (download, delete), the remove.bg
//! API key, and where zipix keeps its files.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::preset;
use crate::resize::human_size;
use zipix_core::background::{self, AiModel, KeySource};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The open settings window, if any.
#[derive(Default)]
struct Open(Option<(AnyWindowHandle, WeakEntity<SettingsWindow>)>);

impl Global for Open {}

/// The main window, told when the saved API key changes.
pub struct Main(pub AnyWindowHandle, pub WeakEntity<crate::app::Zipix>);

impl Global for Main {}

/// Show the settings window, opening it if needed.
pub fn open(cx: &mut App) {
    if let Some(Open(Some((handle, _)))) = cx.try_global::<Open>()
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let bounds = Bounds::centered(None, size(px(600.), px(640.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(480.), px(420.))),
        titlebar: Some(TitlebarOptions {
            title: Some("zipix Settings".into()),
            ..Default::default()
        }),
        is_minimizable: false,
        ..Default::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| SettingsWindow::new(window, cx))
    }) {
        Ok((handle, view)) => cx.set_global(Open(Some((handle, view.downgrade())))),
        Err(e) => eprintln!("zipix: couldn't open the settings window: {e}"),
    }
}

/// Something the window shows changed elsewhere (a model or the saved key).
pub fn refresh(cx: &mut App) {
    let Some(Open(Some((handle, view)))) = cx.try_global::<Open>() else {
        return;
    };
    let (handle, view) = (*handle, view.clone());
    handle
        .update(cx, |_, window, cx| {
            view.update(cx, |this, cx| this.reload_key(window, cx)).ok();
        })
        .ok();
}

/// Tell the main window the saved key changed.
fn key_changed(cx: &mut App) {
    let Some(Main(handle, view)) = cx.try_global::<Main>() else {
        return;
    };
    let (handle, view) = (*handle, view.clone());
    handle
        .update(cx, |_, window, cx| {
            view.update(cx, |this, cx| this.reload_api_key(window, cx))
                .ok();
        })
        .ok();
}

pub struct SettingsWindow {
    api_key: Entity<InputState>,
    /// The model downloading from here, with bytes received and total.
    download: Option<(AiModel, u64, u64)>,
    notice: Option<(String, bool)>,
    _activation: Subscription,
}

impl SettingsWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let api_key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste your remove.bg API key")
                .masked(true)
                .default_value(background::stored_api_key().unwrap_or_default())
        });
        // Models or the key may have changed meanwhile (from a terminal, say).
        let _activation = cx.observe_window_activation(window, |_, _, cx| cx.notify());
        Self {
            api_key,
            download: None,
            notice: None,
            _activation,
        }
    }

    fn reload_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = background::stored_api_key().unwrap_or_default();
        self.api_key
            .update(cx, |s, cx| s.set_value(key, window, cx));
        cx.notify();
    }

    fn notify_result(&mut self, result: Result<String, String>) {
        self.notice = Some(match result {
            Ok(text) => (text, false),
            Err(text) => (text, true),
        });
    }

    fn download(&mut self, model: AiModel, cx: &mut Context<Self>) {
        if self.download.is_some() {
            return;
        }
        self.download = Some((model, 0, model.bytes()));
        self.notice = None;
        let (tx, rx) = async_channel::unbounded::<(u64, u64)>();
        cx.spawn(async move |this, cx| {
            let task = cx.background_spawn(async move {
                let mut last = u64::MAX;
                background::download_model(model, &mut |done, total| {
                    let pct = done * 100 / total.max(1);
                    if pct != last {
                        last = pct;
                        let _ = tx.try_send((done, total));
                    }
                })
                .map_err(|e| e.to_string())
            });
            while let Ok((done, total)) = rx.recv().await {
                this.update(cx, |this, cx| {
                    this.download = Some((model, done, total));
                    cx.notify();
                })
                .ok();
            }
            let result = task.await;
            this.update(cx, |this, cx| {
                this.download = None;
                this.notify_result(result.map(|_| format!("The {} model is ready", model.label())));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove(&mut self, model: AiModel, cx: &mut Context<Self>) {
        let result = match background::remove_model(model) {
            Ok(_) => Ok(format!(
                "Removed the {} model: {} freed",
                model.label(),
                human_size(model.bytes())
            )),
            Err(e) => Err(format!("Couldn't remove the model: {e}")),
        };
        self.notify_result(result);
        cx.notify();
    }

    fn save_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let key = key.trim().to_owned();
        let result = match background::store_api_key(&key) {
            Ok(()) if key.is_empty() => Ok("API key removed".to_owned()),
            Ok(()) => Ok("API key saved".to_owned()),
            Err(e) => Err(format!("Couldn't save the key: {e}")),
        };
        self.notify_result(result);
        key_changed(cx);
        cx.notify();
    }

    fn render_model(&self, model: AiModel, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let ready = background::model_ready(model);
        let busy = self.download.is_some();
        let state: SharedString = match self.download {
            Some((m, done, total)) if m == model => {
                format!("Downloading… {}%", done * 100 / total.max(1)).into()
            }
            _ if ready => "Downloaded".into(),
            _ => "Not downloaded".into(),
        };
        let about = match model {
            AiModel::Fast => "Quick, softer around fine details",
            AiModel::Best => "Most precise edges, about a second a photo",
        };
        let id = model.name();
        h_flex()
            .gap_3()
            .p_3()
            .border_1()
            .border_color(border)
            .rounded_md()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(model.label()))
                            .child(div().text_sm().text_color(muted).child(format!(
                                "{} · {}",
                                model.network(),
                                human_size(model.bytes())
                            ))),
                    )
                    .child(div().text_sm().text_color(muted).child(about)),
            )
            .child(div().text_sm().flex_none().child(state))
            .child(if ready {
                Button::new(SharedString::from(format!("remove-{id}")))
                    .small()
                    .outline()
                    .label("Remove")
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.remove(model, cx)))
            } else {
                Button::new(SharedString::from(format!("download-{id}")))
                    .small()
                    .primary()
                    .label("Download")
                    .loading(matches!(self.download, Some((m, ..)) if m == model))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.download(model, cx)))
            })
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, fg, muted, border, danger) = (
            theme.background,
            theme.foreground,
            theme.muted_foreground,
            theme.border,
            theme.danger,
        );
        let section = |title: &'static str| {
            div()
                .pt_3()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(title.to_uppercase())
        };
        let caption = |text: String| div().text_sm().text_color(muted).child(text);
        let folder_row = |id: &'static str, label: &'static str, path: Option<PathBuf>| {
            let shown = path
                .as_ref()
                .map_or_else(|| "-".to_owned(), |p| p.display().to_string());
            h_flex()
                .gap_2()
                .child(div().w(px(110.)).flex_none().text_sm().child(label))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(muted)
                        .truncate()
                        .child(shown),
                )
                .child(
                    Button::new(id)
                        .small()
                        .ghost()
                        .label(if cfg!(target_os = "macos") {
                            "Show in Finder"
                        } else {
                            "Show"
                        })
                        .disabled(path.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(p) = &path {
                                // Reveal the file, or the folder if the file isn't there yet.
                                match p.ancestors().find(|a| a.exists()) {
                                    Some(existing) if existing == p => cx.reveal_path(p),
                                    Some(existing) => cx.open_with_system(existing),
                                    None => {}
                                }
                            }
                        }),
                )
        };

        let used: u64 = AiModel::ALL
            .into_iter()
            .filter(|m| background::model_ready(*m))
            .map(AiModel::bytes)
            .sum();
        let key_state = match background::api_key_source() {
            Some(KeySource::Env) => {
                "Using the REMOVE_BG_API_KEY environment variable (it wins over a saved key)"
            }
            Some(KeySource::Saved) => "A key is saved",
            None => "No key saved: get one at remove.bg/api",
        };
        let has_saved = background::stored_api_key().is_some();
        let presets = preset::load_user().len();

        v_flex()
            .id("settings-window")
            .size_full()
            .overflow_y_scroll()
            .bg(bg)
            .text_color(fg)
            .p_5()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Settings"),
                    )
                    .child(caption(format!("zipix {VERSION}"))),
            )
            .when_some(self.notice.clone(), |el, (text, error)| {
                el.child(
                    div()
                        .mt_1()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(border)
                        .text_sm()
                        .when(error, |el| el.text_color(danger))
                        .child(text),
                )
            })
            .child(section("Background removal models"))
            .child(caption(format!(
                "Downloaded the first time you remove a background with AI. {} used.",
                human_size(used)
            )))
            .children(AiModel::ALL.map(|m| self.render_model(m, cx)))
            .child(section("remove.bg"))
            .child(caption(key_state.to_owned()))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.api_key).small()))
                    .child(
                        Button::new("save-key")
                            .small()
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let key = this.api_key.read(cx).value().to_string();
                                this.save_key(&key, cx);
                            })),
                    )
                    .child(
                        Button::new("remove-key")
                            .small()
                            .outline()
                            .label("Remove")
                            .disabled(!has_saved)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_key("", cx);
                                this.reload_key(window, cx);
                            })),
                    ),
            )
            .child(section("Files"))
            .child(caption(format!(
                "{presets} saved preset{}",
                if presets == 1 { "" } else { "s" }
            )))
            .child(folder_row(
                "show-models",
                "Models",
                background::models_dir(),
            ))
            .child(folder_row(
                "show-presets",
                "Presets",
                preset::user_presets_path(),
            ))
            .child(folder_row(
                "show-key",
                "API key",
                background::api_key_path(),
            ))
            .child(caption(
                "The same settings from a terminal: zipix settings, zipix models, zipix api-key"
                    .into(),
            ))
    }
}
