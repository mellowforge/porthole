use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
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

pub(crate) mod workflow;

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
    #[error(
        "The Porthole app bundle changed. Reopen Porthole and check again, or install the latest DMG."
    )]
    BundleChanged,
    #[error("Could not check for updates. Try again.")]
    Check(#[source] tauri_plugin_updater::Error),
    #[error("The update feed did not provide a universal macOS package.")]
    MissingUniversalArchive,
    #[error("Could not download or verify the update. Try again or install the latest DMG.")]
    Download(#[source] tauri_plugin_updater::Error),
    #[error("Could not install the update. Try again or install the latest DMG.")]
    Install(#[source] tauri_plugin_updater::Error),
    #[error(
        "Could not install the update or restore the previous app. Move the saved app from {backup} back to {destination}, or install the latest DMG."
    )]
    PreviousAppNotRestored {
        backup: PathBuf,
        destination: PathBuf,
    },
}

impl UpdateError {
    fn installation_failure(error: tauri_plugin_updater::Error, destination: PathBuf) -> Self {
        match error {
            tauri_plugin_updater::Error::PreviousAppNotRestored(backup) => {
                Self::PreviousAppNotRestored {
                    backup,
                    destination,
                }
            }
            error => Self::Install(error),
        }
    }
}

pub(crate) fn register<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let executable = tauri::utils::platform::current_exe().ok();
    register_at(app, executable.as_deref())
}

fn register_at<R: Runtime>(app: &AppHandle<R>, executable: Option<&Path>) -> tauri::Result<()> {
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
        bundle: executable.and_then(BundleTarget::capture),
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
    let service = app
        .try_state::<UpdateService>()
        .ok_or(UpdateError::Unavailable)?;
    service.check(app.updater_builder()).await
}

fn bundled_executable(executable: &Path) -> bool {
    executable
        .parent()
        .filter(|directory| directory.ends_with("Contents/MacOS"))
        .and_then(|directory| directory.parent()?.parent())
        .and_then(Path::extension)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
}

#[derive(Clone)]
struct BundleTarget {
    path: PathBuf,
    executable: PathBuf,
    identity: (u64, u64),
}

impl BundleTarget {
    fn capture(executable: &Path) -> Option<Self> {
        // The updater falls back to replacing the parent directory of an unbundled executable.
        if !bundled_executable(executable) {
            return None;
        }
        let path = tauri_plugin_updater::extract_path_from_executable(executable)
            .ok()?
            .canonicalize()
            .ok()?;
        let executable = path.join("Contents/MacOS").join(executable.file_name()?);
        if !bundled_executable(&executable) {
            return None;
        }
        let identity = bundle_identity(&path)?;
        Some(Self {
            path,
            executable,
            identity,
        })
    }

    fn ensure_current(&self) -> Result<(), UpdateError> {
        if bundle_identity(&self.path) == Some(self.identity) {
            Ok(())
        } else {
            Err(UpdateError::BundleChanged)
        }
    }
}

fn bundle_identity(path: &Path) -> Option<(u64, u64)> {
    // The installer renames this directory entry, so reject symlinks at the final path.
    let metadata = std::fs::symlink_metadata(path).ok()?;
    metadata.is_dir().then(|| (metadata.dev(), metadata.ino()))
}

struct UpdateService {
    busy: Arc<AtomicBool>,
    loopback: bool,
    bundle: Option<BundleTarget>,
}

impl UpdateService {
    async fn check(&self, updater: UpdaterBuilder) -> Result<Option<AvailableUpdate>, UpdateError> {
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| UpdateError::Busy)?;
        let flight = UpdateFlight(Arc::clone(&self.busy));
        let bundle = self.bundle.as_ref().ok_or(UpdateError::Unbundled)?;
        bundle.ensure_current()?;
        let loopback = self.loopback;
        let updater = updater
            .executable_path(&bundle.executable)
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
        let update = updater.check().await.map_err(|error| match error {
            tauri_plugin_updater::Error::TargetNotFound(_) => UpdateError::MissingUniversalArchive,
            error => UpdateError::Check(error),
        })?;
        let Some(update) = update else {
            return Ok(None);
        };
        if update.raw_json["platforms"][TARGET].is_null() {
            return Err(UpdateError::MissingUniversalArchive);
        }
        Ok(Some(AvailableUpdate {
            update,
            bundle: bundle.clone(),
            flight,
        }))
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
    bundle: BundleTarget,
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
        let Self {
            mut update,
            bundle,
            flight,
        } = self;
        // The plugin sets the artifact timeout separately from the manifest timeout.
        update.timeout = Some(DOWNLOAD_TIMEOUT);
        let bytes = update
            .download(on_chunk, || {})
            .await
            .map_err(UpdateError::Download)?;
        Ok(VerifiedUpdate {
            update,
            bundle,
            bytes,
            flight,
        })
    }
}

pub(crate) struct VerifiedUpdate {
    update: Update,
    bundle: BundleTarget,
    bytes: Vec<u8>,
    flight: UpdateFlight,
}

impl VerifiedUpdate {
    /// Call from a blocking worker after all windows approve the restart.
    pub(crate) fn install(self) -> Result<InstalledUpdate, UpdateError> {
        self.bundle.ensure_current()?;
        self.update
            .install(self.bytes)
            .map_err(|error| UpdateError::installation_failure(error, self.bundle.path))?;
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
