//! Native menu/startup entry points. Only a verified download can reach the restart coordinator.
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogBuilder, MessageDialogButtons};
use tokio::sync::oneshot;

use crate::{restart::Restart, windows};

#[derive(Clone, Copy, Serialize)]
struct RestartEvent {
    attempt: u64,
    action: &'static str,
}

pub(crate) fn start(app: &AppHandle, manual: bool) {
    if !super::is_enabled(app) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let update = match super::check(&app).await {
            Ok(Some(update)) => update,
            Ok(None) => {
                if manual {
                    inform(&app, "You’re using the latest version of Porthole.");
                }
                return;
            }
            Err(e) => {
                if manual {
                    inform(&app, e.to_string());
                }
                return;
            }
        };
        let (send, answer) = oneshot::channel();
        update_dialog(
            &app,
            format!(
                "Porthole {} is available. Download it and restart when your windows are ready?",
                update.version()
            ),
        )
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Download and Restart".into(),
            "Later".into(),
        ))
        .show(move |yes| {
            let _ = send.send(yes);
        });
        if answer.await != Ok(true) {
            return;
        }

        let mut received = 0u64;
        let mut previous = None;
        let _ = app.emit("update-download", "Downloading update…");
        let download = update
            .download(|length, total| {
                received += length as u64;
                let pct = total
                    .and_then(|total| received.saturating_mul(100).checked_div(total))
                    .map(|p| p.min(100));
                if pct != previous {
                    previous = pct;
                    if let Some(p) = pct {
                        let _ = app.emit("update-download", format!("Downloading update… {p}%"));
                    }
                }
            })
            .await;
        let _ = app.emit("update-download", "");
        let verified = match download {
            Ok(update) => update,
            Err(e) => return inform(&app, e.to_string()),
        };

        if let Err(reason) = coordinate(&app, verified).await {
            inform(&app, reason);
        }
    });
}

fn inform(app: &AppHandle, message: impl Into<String>) {
    update_dialog(app, message).show(|_| {});
}

fn update_dialog(app: &AppHandle, message: impl Into<String>) -> MessageDialogBuilder<tauri::Wry> {
    let dialog = app
        .dialog()
        .message(message.into())
        .title("Porthole Update");
    let windows = app.webview_windows();
    let parent = windows
        .values()
        .find(|w| w.is_focused().unwrap_or(false))
        .or_else(|| windows.get(windows::MAIN_LABEL))
        .or_else(|| windows.values().next());
    match parent {
        Some(window) => dialog.parent(window),
        None => dialog,
    }
}

async fn coordinate(app: &AppHandle, verified: super::VerifiedUpdate) -> Result<(), String> {
    let worker = app.clone();
    let id = tauri::async_runtime::spawn_blocking(move || {
        // Window construction may wait on the main thread. Never take this lock there.
        let _opening = windows::opening();
        let (send, answer) = std::sync::mpsc::sync_channel(1);
        let app = worker.clone();
        worker
            .run_on_main_thread(move || {
                let result = if app.state::<windows::QuitSequence>().head().is_some() {
                    Err("Finish quitting before checking for updates again.".into())
                } else {
                    let windows = app.webview_windows();
                    let focused = windows
                        .values()
                        .find(|w| w.is_focused().unwrap_or(false))
                        .map(|w| w.label().to_string());
                    let labels =
                        windows::quit_order(focused.as_deref(), windows.into_keys().collect());
                    app.state::<Restart>().begin(labels)
                };
                let _ = send.send(result);
            })
            .map_err(|e| e.to_string())?;
        answer.recv().map_err(|e| e.to_string())?
    })
    .await
    .map_err(|e| e.to_string())??;

    let result = approve_and_install(app, id, verified).await;
    if result.is_err() {
        let windows = app.state::<Restart>().clear(id);
        for label in windows {
            let _ = app.emit_to(
                &label,
                "update-restart",
                RestartEvent {
                    attempt: id,
                    action: "end",
                },
            );
        }
    }
    result
}

async fn approve_and_install(
    app: &AppHandle,
    id: u64,
    verified: super::VerifiedUpdate,
) -> Result<(), String> {
    let state = app.state::<Restart>();
    let mut asked = None;
    while let Some(label) = state.head(id)? {
        if asked.as_ref() != Some(&label) {
            let window = app
                .get_webview_window(&label)
                .ok_or_else(|| format!("{label} closed. Check for updates again."))?;
            let _ = window.unminimize();
            let _ = window.set_focus();
            app.emit_to(
                &label,
                "update-restart",
                RestartEvent {
                    attempt: id,
                    action: "begin",
                },
            )
            .map_err(|_| format!("Could not reach {label}. Check for updates again."))?;
            asked = Some(label);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Restart>().commit(id)?;
        for label in app.webview_windows().keys() {
            let _ = app.emit_to(
                label,
                "update-restart",
                RestartEvent {
                    attempt: id,
                    action: "install",
                },
            );
        }
        let installed = verified.install().map_err(|e| e.to_string())?;
        // Keep both the coordinator and the service lease closed to new work until exit.
        app.manage(installed);
        app.request_restart();
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}
