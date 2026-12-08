//! The menu bar (on macOS) and the app-wide actions behind it.

use gpui_kit::*;

use crate::app::{
    AddFolder, AddPhotos, ClearAll, ExportAll, ExportSelected, RemoveSelected, ResetEdits,
    RotateLeft, RotateRight, SelectNext, SelectPrev, ToggleBackground, ToggleCrop,
    ToggleExportSettings, ToggleOriginal, ZoomActual, ZoomFit, ZoomIn, ZoomOut,
};
use gpui_kit::base::input;

actions!(
    zipix_app,
    [
        About,
        OpenSettings,
        Quit,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        CloseWindow
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-h", Hide, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &OpenSettings, cx| crate::settings_window::open(cx));
    cx.on_action(|_: &About, cx| crate::settings_window::open(cx));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| with_active_window(cx, |w| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| with_active_window(cx, |w| w.zoom_window()));
    cx.on_action(|_: &CloseWindow, cx| with_active_window(cx, Window::remove_window));
    set_menus(true, cx);
}

fn with_active_window(cx: &mut App, f: impl FnOnce(&mut Window)) {
    if let Some(window) = cx.active_window() {
        window.update(cx, |_, window, _| f(window)).ok();
    }
}

/// Build the menu bar. `sidebar` checks "Export Settings" in the View menu.
pub fn set_menus(sidebar: bool, cx: &App) {
    cx.set_menus([
        Menu::new("zipix").items([
            MenuItem::action("About zipix", About),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide zipix", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit zipix", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Add Photos…", AddPhotos),
            MenuItem::action("Add Folder…", AddFolder),
            MenuItem::separator(),
            MenuItem::action("Export Selected…", ExportSelected),
            MenuItem::action("Export All…", ExportAll),
            MenuItem::separator(),
            MenuItem::action("Remove Photo", RemoveSelected),
            MenuItem::action("Remove All Photos", ClearAll),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Image").items([
            MenuItem::action("Crop", ToggleCrop),
            MenuItem::action("Remove Background", ToggleBackground),
            MenuItem::separator(),
            MenuItem::action("Rotate Left", RotateLeft),
            MenuItem::action("Rotate Right", RotateRight),
            MenuItem::separator(),
            MenuItem::action("Reset Edits", ResetEdits),
        ]),
        Menu::new("View").items([
            MenuItem::action("Export Settings", ToggleExportSettings).checked(sidebar),
            MenuItem::action("Show Original", ToggleOriginal),
            MenuItem::separator(),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::action("Zoom to Fit", ZoomFit),
            MenuItem::action("Actual Size", ZoomActual),
            MenuItem::separator(),
            MenuItem::action("Previous Photo", SelectPrev),
            MenuItem::action("Next Photo", SelectNext),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ]),
    ]);
}
