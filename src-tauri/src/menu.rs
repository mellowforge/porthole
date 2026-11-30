use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
#[cfg(target_os = "macos")]
use tauri::menu::PredefinedMenuItem;

#[cfg(target_os = "macos")]
pub const UPDATE_ID: &str = "check-for-updates";
/// Id of the custom quit item; `lib.rs` starts the quit sequence (`windows::start_quit`).
pub const QUIT_ID: &str = "quit";
/// Id of File ▸ New Window; `lib.rs` opens a window (`windows::open`).
pub const NEW_WINDOW_ID: &str = "new-window";
/// The native app menu. Quit is a custom item so the UI can ask about open
/// transactions first, and there is no Close Window item, so ⌘W stays with the page.
pub fn build<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> tauri::Result<Menu<R>> {
    let quit = MenuItemBuilder::with_id(QUIT_ID, "Quit Porthole")
        .accelerator("CmdOrCtrl+Q")
        .build(app)?;
    #[cfg(target_os = "macos")]
    let app_menu = SubmenuBuilder::new(app, "Porthole").about(None);
    #[cfg(target_os = "macos")]
    let app_menu = if crate::updater::is_configured(app) {
        app_menu.text(UPDATE_ID, "Check for Updates…")
    } else {
        app_menu
    };
    #[cfg(target_os = "macos")]
    let app_menu = app_menu
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .item(&quit)
        .build()?;
    let new_window = MenuItemBuilder::with_id(NEW_WINDOW_ID, "New Window")
        .accelerator("CmdOrCtrl+Shift+N")
        .build(app)?;
    let file = SubmenuBuilder::new(app, "File").item(&new_window);
    #[cfg(not(target_os = "macos"))]
    let file = file.separator().item(&quit).build()?;
    #[cfg(target_os = "macos")]
    let file = file.build()?;
    #[cfg(not(target_os = "macos"))]
    return MenuBuilder::new(app).item(&file).build();

    #[cfg(target_os = "macos")]
    {
        let edit = SubmenuBuilder::new(app, "Edit")
            .undo()
            .redo()
            .separator()
            .cut()
            .copy()
            .paste()
            .select_all()
            .build()?;
        // Tauri makes the submenu with this id the macOS Window menu, which then lists the open
        // windows by title (`{connection} · {database}`).
        let window = SubmenuBuilder::with_id(app, tauri::menu::WINDOW_SUBMENU_ID, "Window")
            .item(&PredefinedMenuItem::minimize(app, None)?)
            .item(&PredefinedMenuItem::maximize(app, Some("Zoom"))?)
            .build()?;
        MenuBuilder::new(app).items(&[&app_menu, &file, &edit, &window]).build()
    }
}
