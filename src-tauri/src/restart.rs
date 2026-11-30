//! Coordinates a verified update independently of ordinary quit. All state transitions
//! and admission of work share a lock; no UI, IPC, storage or install runs under it.
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use serde::Deserialize;
use tauri::{AppHandle, Manager};

use crate::error::{AppError, AppResult};

#[derive(Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Reply {
    Received,
    Heartbeat,
    Approved,
    Ready,
    Cancelled,
    Blocked { message: String },
}

// Only bounds delivery and liveness. A responsive leave dialog can stay up indefinitely.
const RECEIPT_LIMIT: Duration = Duration::from_secs(10);
const LIVENESS_LIMIT: Duration = Duration::from_secs(45);

struct Attempt {
    id: u64,
    windows: Vec<String>,
    next: usize,
    requested: Instant,
    seen: HashMap<String, Instant>,
    preparing: Option<(Instant, HashSet<String>)>,
    failure: Option<String>,
    installing: bool,
}

#[derive(Default)]
struct Inner {
    sequence: u64,
    attempt: Option<Attempt>,
    active: HashMap<String, usize>,
}

#[derive(Clone, Default)]
pub(crate) struct Restart(Arc<Mutex<Inner>>);

impl Restart {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn begin(&self, windows: Vec<String>) -> Result<u64, String> {
        let mut state = self.lock();
        if state.attempt.is_some() {
            return Err("An update restart is already in progress.".into());
        }
        state.sequence += 1;
        let id = state.sequence;
        state.attempt = Some(Attempt {
            id,
            windows,
            next: 0,
            requested: Instant::now(),
            seen: HashMap::new(),
            preparing: None,
            failure: None,
            installing: false,
        });
        Ok(id)
    }

    fn activity(&self, label: &str) -> AppResult<Activity> {
        let mut state = self.lock();
        if state
            .attempt
            .as_ref()
            .is_some_and(|a| a.installing || a.windows[..a.next].iter().any(|w| w == label))
        {
            return Err(AppError::Query("Porthole is preparing to restart.".into()));
        }
        *state.active.entry(label.to_owned()).or_default() += 1;
        Ok(Activity {
            restart: self.clone(),
            label: label.into(),
        })
    }

    pub(super) fn reply(&self, label: &str, id: u64, reply: Reply) -> bool {
        let mut state = self.lock();
        let busy = state.active.contains_key(label);
        let Some(a) = state
            .attempt
            .as_mut()
            .filter(|a| a.id == id && a.failure.is_none())
        else {
            return false;
        };
        let now = Instant::now();
        if !a.installing
            && let Err(reason) = Self::check(a, now)
        {
            a.failure = Some(reason);
            return false;
        }
        if matches!(reply, Reply::Heartbeat) {
            let Some(seen) = a.seen.get_mut(label) else {
                return false;
            };
            *seen = now;
            return true;
        }
        let received = a.seen.contains_key(label);
        let head = a.windows.get(a.next).map(String::as_str) == Some(label);
        match reply {
            Reply::Cancelled | Reply::Blocked { .. } if received || head => {
                if !a.installing {
                    a.failure = Some(match reply {
                        Reply::Blocked { message } => format!("{label}: {message}"),
                        _ => "The update was cancelled. Porthole will stay open.".into(),
                    });
                }
            }
            Reply::Ready if received && let Some((_, ready)) = &mut a.preparing => {
                ready.insert(label.into());
            }
            Reply::Received if received => {}
            // A repeated final reply can follow a lost IPC response.
            Reply::Approved if a.windows[..a.next].iter().any(|w| w == label) => {}
            _ if a.installing || !head => {
                return false;
            }
            Reply::Received => {
                a.seen.insert(label.into(), now);
            }
            Reply::Approved if received && busy => {
                a.failure = Some(format!(
                    "{label} still has an operation running. Wait for it to finish, then check again."
                ));
            }
            Reply::Approved if received => {
                a.next += 1;
                a.requested = now;
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn window_gone(&self, label: &str) {
        if let Some(a) = self.lock().attempt.as_mut()
            && !a.installing
            && a.windows.iter().any(|w| w == label)
        {
            a.failure = Some(format!(
                "{label} closed or reloaded. Check for updates again."
            ));
        }
    }

    fn check(a: &Attempt, now: Instant) -> Result<(), String> {
        if let Some(message) = &a.failure {
            return Err(message.clone());
        }
        let missing = a.windows.get(a.next).filter(|w| {
            !a.seen.contains_key(*w) && now.duration_since(a.requested) >= RECEIPT_LIMIT
        });
        let silent = a
            .seen
            .iter()
            .find(|(_, seen)| now.duration_since(**seen) >= LIVENESS_LIMIT)
            .map(|(w, _)| w);
        let unprepared = a
            .preparing
            .as_ref()
            .filter(|(started, _)| now.duration_since(*started) >= RECEIPT_LIMIT)
            .and_then(|(_, ready)| a.windows.iter().find(|w| !ready.contains(*w)));
        if let Some(w) = missing.or(silent).or(unprepared) {
            return Err(format!(
                "{w} did not acknowledge the restart. Reopen that window and check again."
            ));
        }
        Ok(())
    }

    pub(super) fn head(&self, id: u64) -> Result<Option<String>, String> {
        let state = self.lock();
        let a = state
            .attempt
            .as_ref()
            .filter(|a| a.id == id)
            .ok_or("The restart was cancelled.")?;
        Self::check(a, Instant::now())?;
        Ok(a.windows.get(a.next).cloned())
    }

    /// Checked under the tab-write lock, before writing a snapshot requested by this window.
    pub(super) fn require_snapshot(&self, label: &str, id: u64) -> AppResult<()> {
        let state = self.lock();
        if state.attempt.as_ref().is_some_and(|a| {
            a.id == id
                && a.windows.get(a.next).is_some_and(|w| w == label)
                && a.seen.contains_key(label)
                && Self::check(a, Instant::now()).is_ok()
        }) {
            return Ok(());
        }
        Err(AppError::Storage(
            "The update is no longer waiting for this window’s tabs.".into(),
        ))
    }

    /// After every window durably approves, ask each to close its Cancel control before installation.
    pub(super) fn prepare(&self, id: u64) -> Result<Vec<String>, String> {
        let mut state = self.lock();
        let a = state
            .attempt
            .as_mut()
            .filter(|a| a.id == id)
            .ok_or("The restart was cancelled.")?;
        Self::check(a, Instant::now())?;
        if a.next != a.windows.len() {
            return Err("Some windows are still deciding.".into());
        }
        a.preparing
            .get_or_insert_with(|| (Instant::now(), HashSet::new()));
        Ok(a.windows.clone())
    }

    pub(super) fn ready(&self, id: u64) -> Result<bool, String> {
        let state = self.lock();
        let a = state
            .attempt
            .as_ref()
            .filter(|a| a.id == id)
            .ok_or("The restart was cancelled.")?;
        Self::check(a, Instant::now())?;
        Ok(Self::all_ready(a))
    }

    fn all_ready(a: &Attempt) -> bool {
        a.preparing
            .as_ref()
            .is_some_and(|(_, ready)| ready.len() == a.windows.len())
    }

    /// Blocks guarded work until restart or installation failure cleanup.
    pub(super) fn commit(&self, id: u64) -> Result<(), String> {
        let mut state = self.lock();
        let busy = !state.active.is_empty();
        let a = state
            .attempt
            .as_mut()
            .filter(|a| a.id == id)
            .ok_or("The restart was cancelled.")?;
        Self::check(a, Instant::now())?;
        if busy || a.installing || !Self::all_ready(a) {
            return Err(
                "Porthole is still busy. Wait for outstanding work, then check again.".into(),
            );
        }
        a.installing = true;
        Ok(())
    }

    pub(super) fn clear(&self, id: u64) -> Vec<String> {
        let mut state = self.lock();
        if !state.attempt.as_ref().is_some_and(|a| a.id == id) {
            return vec![];
        }
        state.attempt.take().unwrap().windows
    }
}

pub(crate) struct Activity {
    restart: Restart,
    label: String,
}

impl Drop for Activity {
    fn drop(&mut self) {
        let mut state = self.restart.lock();
        if let Some(count) = state.active.get_mut(&self.label) {
            *count -= 1;
            if *count == 0 {
                state.active.remove(&self.label);
            }
        }
    }
}

pub(crate) fn activity(window: &tauri::Window) -> AppResult<Option<Activity>> {
    window
        .try_state::<Restart>()
        .map(|state| state.activity(window.label()))
        .transpose()
}

pub(crate) fn pending(app: &AppHandle) -> bool {
    app.try_state::<Restart>()
        .is_some_and(|s| s.lock().attempt.is_some())
}

#[tauri::command]
pub(crate) fn update_reply(window: tauri::Window, attempt: u64, reply: Reply) -> bool {
    window
        .try_state::<Restart>()
        .is_some_and(|s| s.reply(window.label(), attempt, reply))
}

#[cfg(test)]
mod tests;

#[tauri::command]
pub(crate) fn update_window_idle(window: tauri::Window, attempt: u64) -> bool {
    window.try_state::<Restart>().is_some_and(|s| {
        let state = s.lock();
        state
            .attempt
            .as_ref()
            .is_some_and(|a| a.id == attempt && a.seen.contains_key(window.label()))
            && !state.active.contains_key(window.label())
    })
}
