//! A folder picker that opens in a chosen folder. GPUI's own picker can't be
//! given a starting folder, so on macOS this drives `NSOpenPanel` directly.

use std::path::{Path, PathBuf};
use std::pin::Pin;

use gpui_kit::{App, PathPromptOptions, SharedString};

type Picked = Pin<Box<dyn Future<Output = Option<PathBuf>>>>;

/// Ask for a folder, starting in `start`, with `button` as the confirm button's
/// label. Resolves to `None` when cancelled.
pub fn pick_folder(start: Option<&Path>, button: &str, cx: &App) -> Picked {
    #[cfg(target_os = "macos")]
    if let Some(rx) = macos::pick_folder(start, button) {
        return Box::pin(async move { rx.recv().await.ok().flatten() });
    }
    let _ = start; // Elsewhere the system picks the starting folder.
    let rx = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(SharedString::from(button.to_owned())),
    });
    Box::pin(async move { rx.await.ok()?.ok()??.pop() })
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::Cell;
    use std::path::{Path, PathBuf};

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, class, msg_send};
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSString, NSURL};

    /// Shows the panel; `None` if it couldn't be shown (then use GPUI's).
    pub fn pick_folder(
        start: Option<&Path>,
        button: &str,
    ) -> Option<async_channel::Receiver<Option<PathBuf>>> {
        // AppKit panels only work on the main thread, where GPUI runs the UI.
        MainThreadMarker::new()?;
        // Like GPUI, call it by message: openPanel can return nil despite its annotation.
        let panel: Option<Retained<NSOpenPanel>> =
            unsafe { msg_send![class!(NSOpenPanel), openPanel] };
        let panel = panel?;
        panel.setCanChooseFiles(false);
        panel.setCanChooseDirectories(true);
        panel.setAllowsMultipleSelection(false);
        panel.setCanCreateDirectories(true);
        panel.setPrompt(Some(&NSString::from_str(button)));
        let start = start.and_then(|p| p.canonicalize().ok());
        if let Some(url) = start.and_then(NSURL::from_directory_path) {
            panel.setDirectoryURL(Some(&url));
        }

        let (tx, rx) = async_channel::bounded(1);
        let tx = Cell::new(Some(tx));
        let handler = RcBlock::new({
            let panel = panel.clone();
            move |response: NSModalResponse| {
                let Some(tx) = tx.take() else { return };
                let folder = (response == NSModalResponseOK)
                    .then(|| panel.URL())
                    .flatten()
                    .and_then(|url| url.to_file_path());
                let _ = tx.try_send(folder);
            }
        });
        panel.beginWithCompletionHandler(&handler);
        Some(rx)
    }
}
