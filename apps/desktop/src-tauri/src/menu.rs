//! The app's menu bar menus (UI-SPEC: About, Settings… ⌘,, standard Edit items so ⌘C/⌘V work in the web fields,
//! View → Toggle Sidebar ⌥⌘S, Window, Help → Keyboard Shortcuts ⌘/). Shown whenever the app is frontmost; `windows::sync_dock_presence` decides
//! when it is a regular app at all.

use tauri::menu::{
    AboutMetadataBuilder, Menu, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder,
};
use tauri::{AppHandle, Runtime};

const APP_NAME: &str = "Meetings Tracker";
const ITEM_SETTINGS: &str = "menu.settings";
const ITEM_TOGGLE_SIDEBAR: &str = "menu.toggle_sidebar";
const ITEM_OPEN_MAIN: &str = "menu.open_main";
const ITEM_SHORTCUTS: &str = "menu.shortcuts";

/// Builds the menu bar.
pub fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let about = AboutMetadataBuilder::new()
        .name(Some(APP_NAME))
        .version(Some(env!("CARGO_PKG_VERSION")))
        .build();
    let app_menu = SubmenuBuilder::new(app, APP_NAME)
        .item(&PredefinedMenuItem::about(
            app,
            Some(&format!("About {APP_NAME}")),
            Some(about),
        )?)
        .separator()
        .item(
            &MenuItemBuilder::with_id(ITEM_SETTINGS, "Settings…")
                .accelerator("CmdOrCtrl+,")
                .build(app)?,
        )
        .separator()
        .item(&PredefinedMenuItem::services(app, None)?)
        .separator()
        .item(&PredefinedMenuItem::hide(
            app,
            Some(&format!("Hide {APP_NAME}")),
        )?)
        .item(&PredefinedMenuItem::hide_others(app, None)?)
        .item(&PredefinedMenuItem::show_all(app, None)?)
        .separator()
        .item(&PredefinedMenuItem::quit(
            app,
            Some(&format!("Quit {APP_NAME}")),
        )?)
        .build()?;
    let file = SubmenuBuilder::new(app, "File")
        .item(
            &MenuItemBuilder::with_id(ITEM_OPEN_MAIN, "Open Meetings Tracker")
                .accelerator("Ctrl+Alt+Cmd+M")
                .build(app)?,
        )
        .separator()
        .item(&PredefinedMenuItem::close_window(app, None)?)
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let view = SubmenuBuilder::new(app, "View")
        .item(
            &MenuItemBuilder::with_id(ITEM_TOGGLE_SIDEBAR, "Toggle Sidebar")
                .accelerator("Alt+Cmd+S")
                .build(app)?,
        )
        .separator()
        .fullscreen()
        .build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize()
        .separator()
        .close_window()
        .build()?;
    let help = SubmenuBuilder::new(app, "Help")
        .item(
            &MenuItemBuilder::with_id(ITEM_SHORTCUTS, "Keyboard Shortcuts")
                .accelerator("Cmd+/")
                .build(app)?,
        )
        .build()?;
    Menu::with_items(app, &[&app_menu, &file, &edit, &view, &window, &help])
}

/// Menu item clicks (and their key equivalents when the page did not take the key first).
pub fn on_menu_event(app: &AppHandle, id: &str) {
    tracing::debug!(item = id, "app menu");
    let result = match id {
        ITEM_SETTINGS => crate::windows::show_settings(app, None),
        ITEM_OPEN_MAIN => crate::windows::show_main(app),
        ITEM_TOGGLE_SIDEBAR => {
            crate::events::emit_ui_toggle_sidebar(app);
            Ok(())
        }
        // The sheet belongs to the main window, so bring that forward first.
        ITEM_SHORTCUTS => crate::windows::show_main(app).map(|()| {
            crate::events::emit_ui_show_shortcuts(app);
        }),
        _ => Ok(()),
    };
    if let Err(e) = result {
        tracing::warn!(item = id, error = %e, "app menu action failed");
    }
}
