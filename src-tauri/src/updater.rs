use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use semver::Version;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_updater::{Config, Update, UpdaterBuilder, UpdaterExt};

const STABLE_FEED: &str =
    "https://github.com/mellowforge/porthole/releases/latest/download/latest.json";
const TARGET: &str = "macos-universal";
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, thiserror::Error)]
pub(crate) enum UpdateError {
    #[error("Automatic updates are unavailable in this build.")]
    Unavailable,
    #[error("An update is already in progress.")]
    Busy,
    #[error("Install Porthole from the latest DMG to enable automatic updates.")]
    Unbundled,
    #[error("Could not check for updates. Try again.")]
    Check(#[source] tauri_plugin_updater::Error),
    #[error("The update feed did not provide a universal macOS package.")]
    MissingUniversalArchive,
    #[error("Could not download or verify the update. Try again or install the latest DMG.")]
    Download(#[source] tauri_plugin_updater::Error),
    #[error("Could not install the update. Try again or install the latest DMG.")]
    Install(#[source] tauri_plugin_updater::Error),
}

pub(crate) fn register<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let Some(loopback) = configured_loopback(app) else {
        return Ok(());
    };
    app.plugin(
        tauri_plugin_updater::Builder::new()
            .target(TARGET)
            .default_version_comparator(|current, release| {
                is_newer_stable(&current, &release.version)
            })
            .build(),
    )?;
    app.manage(UpdateService {
        busy: Arc::default(),
        loopback,
    });
    Ok(())
}

/// The menu is built before setup registers the plugin.
pub(crate) fn is_configured<R: Runtime>(app: &AppHandle<R>) -> bool {
    configured_loopback(app).is_some()
}

fn configured_loopback<R: Runtime>(app: &AppHandle<R>) -> Option<bool> {
    let config = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|config| serde_json::from_value::<Config>(config.clone()).ok())?;
    let [endpoint] = config.endpoints.as_slice() else {
        return None;
    };
    // A packaged debug build may opt into a local, signed release fixture.
    let loopback = cfg!(debug_assertions)
        && endpoint.scheme() == "http"
        && matches!(endpoint.host_str(), Some("127.0.0.1" | "[::1]"))
        && endpoint.username().is_empty()
        && endpoint.password().is_none();
    if !(endpoint.as_str() == STABLE_FEED || loopback)
        || !config.require_signed_version
        || config.allow_downgrades
        || config.dangerous_accept_invalid_certs
        || config.dangerous_accept_invalid_hostnames
        || config.dangerous_insecure_transport_protocol != loopback
        || !valid_public_key(&config.pubkey)
    {
        return None;
    }
    Some(loopback)
}

fn valid_public_key(encoded_key: &str) -> bool {
    STANDARD
        .decode(encoded_key)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|key| minisign_verify::PublicKey::decode(&key).is_ok())
}

fn is_newer_stable(current: &Version, candidate: &Version) -> bool {
    candidate.pre.is_empty() && candidate.cmp_precedence(current).is_gt()
}

pub(crate) fn is_enabled<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<UpdateService>().is_some()
}

pub(crate) async fn check<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<Option<AvailableUpdate>, UpdateError> {
    let executable = tauri::utils::platform::current_exe().ok();
    check_at(app, executable.as_deref()).await
}

async fn check_at<R: Runtime>(
    app: &AppHandle<R>,
    executable: Option<&Path>,
) -> Result<Option<AvailableUpdate>, UpdateError> {
    let service = app
        .try_state::<UpdateService>()
        .ok_or(UpdateError::Unavailable)?;
    // The updater falls back to replacing the parent directory of an unbundled executable.
    let executable = executable
        .filter(|path| bundled_executable(path))
        .ok_or(UpdateError::Unbundled)?;
    service
        .check(app.updater_builder().executable_path(executable))
        .await
}

fn bundled_executable(executable: &Path) -> bool {
    executable
        .parent()
        .filter(|directory| directory.ends_with("Contents/MacOS"))
        .and_then(|directory| directory.parent()?.parent())
        .and_then(Path::extension)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
}

struct UpdateService {
    busy: Arc<AtomicBool>,
    loopback: bool,
}

impl UpdateService {
    async fn check(&self, updater: UpdaterBuilder) -> Result<Option<AvailableUpdate>, UpdateError> {
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| UpdateError::Busy)?;
        let flight = UpdateFlight(Arc::clone(&self.busy));
        let loopback = self.loopback;
        let updater = updater
            .timeout(CHECK_TIMEOUT)
            .configure_client(move |client| {
                if loopback {
                    client.no_proxy()
                } else {
                    client.https_only(true)
                }
            })
            .build()
            .map_err(UpdateError::Check)?;
        let update = updater.check().await.map_err(UpdateError::Check)?;
        let Some(update) = update else {
            return Ok(None);
        };
        if update.raw_json["platforms"][TARGET].is_null() {
            return Err(UpdateError::MissingUniversalArchive);
        }
        Ok(Some(AvailableUpdate { update, flight }))
    }
}

// Each phase owns the only lease. Error returns and cancelled futures release it automatically.
struct UpdateFlight(Arc<AtomicBool>);

impl Drop for UpdateFlight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(crate) struct AvailableUpdate {
    update: Update,
    flight: UpdateFlight,
}

impl AvailableUpdate {
    pub(crate) fn version(&self) -> &str {
        &self.update.version
    }

    pub(crate) async fn download(
        self,
        on_chunk: impl FnMut(usize, Option<u64>) + Send,
    ) -> Result<VerifiedUpdate, UpdateError> {
        let Self { mut update, flight } = self;
        // The plugin sets the artifact timeout separately from the manifest timeout.
        update.timeout = Some(DOWNLOAD_TIMEOUT);
        let bytes = update
            .download(on_chunk, || {})
            .await
            .map_err(UpdateError::Download)?;
        Ok(VerifiedUpdate {
            update,
            bytes,
            flight,
        })
    }
}

pub(crate) struct VerifiedUpdate {
    update: Update,
    bytes: Vec<u8>,
    flight: UpdateFlight,
}

impl VerifiedUpdate {
    /// Call from a blocking worker after all windows approve the restart.
    pub(crate) fn install(self) -> Result<InstalledUpdate, UpdateError> {
        self.update
            .install(self.bytes)
            .map_err(UpdateError::Install)?;
        Ok(InstalledUpdate {
            _flight: self.flight,
        })
    }
}

/// Keep this lease through the request to restart the application.
#[must_use = "hold the update lease through the restart request"]
pub(crate) struct InstalledUpdate {
    _flight: UpdateFlight,
}

#[cfg(test)]
mod tests;
