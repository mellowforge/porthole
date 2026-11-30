use super::*;
use serde_json::json;
use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};
#[cfg(debug_assertions)]
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

const FIXTURE_KEY: &str = include_str!("fixtures/fixture.pub");
#[cfg(debug_assertions)]
const SIGNATURE: &str = include_str!("fixtures/fixture.app.tar.gz.sig");
#[cfg(debug_assertions)]
const ARCHIVE: &[u8] = include_bytes!("fixtures/fixture.app.tar.gz");

fn plugin_config(endpoint: &str) -> serde_json::Value {
    json!({
        "endpoints": [endpoint],
        "pubkey": FIXTURE_KEY.trim(),
        "requireSignedVersion": true
    })
}

fn app(
    configured: bool,
    config: Option<serde_json::Value>,
    executable: Option<&Path>,
) -> tauri::App<MockRuntime> {
    let mut context = mock_context(noop_assets());
    if let Some(config) = config {
        context
            .config_mut()
            .plugins
            .0
            .insert("updater".into(), config);
    }
    let app = mock_builder().build(context).unwrap();
    assert_eq!(is_configured(app.handle()), configured);
    assert!(!is_enabled(app.handle()));
    register_at(app.handle(), executable).unwrap();
    assert_eq!(is_enabled(app.handle()), configured);
    app
}

#[test]
fn requires_the_stable_feed_valid_public_key_and_signed_versions() {
    app(false, None, None);
    app(true, Some(plugin_config(STABLE_FEED)), None);
    for changed in [
        json!({"endpoints": ["https://example.org/latest.json"]}),
        json!({"endpoints": [STABLE_FEED, "https://example.org/latest.json"]}),
        json!({"requireSignedVersion": false}),
        json!({"pubkey": "bad-key"}),
        json!({"dangerousAcceptInvalidCerts": true}),
        json!({"dangerousAcceptInvalidHostnames": true}),
        json!({"dangerousInsecureTransportProtocol": true}),
        json!({"allowDowngrades": true}),
    ] {
        let mut config = plugin_config(STABLE_FEED);
        config
            .as_object_mut()
            .unwrap()
            .extend(changed.as_object().unwrap().clone());
        app(false, Some(config), None);
    }
}

#[tokio::test]
async fn disabled_builds_report_updates_unavailable() {
    let app = app(false, None, None);
    assert!(matches!(
        check(app.handle()).await,
        Err(UpdateError::Unavailable)
    ));
}

#[test]
fn only_updates_executables_inside_an_application_bundle() {
    for (path, expected) in [
        ("/Applications/Porthole.app/Contents/MacOS/Porthole", true),
        ("/tmp/porthole/target/debug/porthole", false),
        ("/tmp/porthole/Contents/MacOS/porthole", false),
        ("/Applications/Outer.app/Contents/MacOS/bin/porthole", false),
    ] {
        assert_eq!(bundled_executable(Path::new(path)), expected, "{path}");
    }
}

#[test]
fn only_accepts_newer_stable_versions() {
    let current = "1.2.3".parse().unwrap();
    for (version, expected) in [
        ("1.2.2", false),
        ("1.2.3", false),
        ("1.2.3+rebuild", false),
        ("2.0.0-rc.1", false),
        ("1.2.4", true),
    ] {
        assert_eq!(
            is_newer_stable(&current, &version.parse().unwrap()),
            expected,
            "{version}"
        );
    }
}

#[test]
fn failed_rollback_explains_how_to_recover_the_previous_app() {
    let backup = PathBuf::from("/Applications/Porthole (previous version).app");
    let destination = PathBuf::from("/Applications/Porthole.app");
    let error = UpdateError::installation_failure(
        tauri_plugin_updater::Error::PreviousAppNotRestored(backup.clone()),
        destination.clone(),
    );

    let message = error.to_string();
    assert!(message.contains(backup.to_str().unwrap()), "{message}");
    assert!(message.contains(destination.to_str().unwrap()), "{message}");
    assert!(message.contains("Move the saved app"), "{message}");
    assert!(message.contains("install the latest DMG"), "{message}");
}

#[cfg(debug_assertions)]
struct FeedArtifact {
    public_key: &'static str,
    signature: &'static str,
    platform: Option<&'static str>,
}

#[cfg(debug_assertions)]
const SIGNED_ARTIFACT: FeedArtifact = FeedArtifact {
    public_key: FIXTURE_KEY,
    signature: SIGNATURE,
    platform: Some("macos-universal"),
};

#[cfg(debug_assertions)]
struct Feed {
    app: tauri::App<MockRuntime>,
    root: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
}

#[cfg(debug_assertions)]
impl Drop for Feed {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[cfg(debug_assertions)]
impl Feed {
    async fn start(checks: &[(u16, &str)], archive: &'static [u8]) -> Self {
        Self::start_with_artifact(checks, archive, SIGNED_ARTIFACT).await
    }

    async fn start_with_artifact(
        checks: &[(u16, &str)],
        archive: &'static [u8],
        artifact: FeedArtifact,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("Fixture.app/Contents/MacOS")).unwrap();
        Self::serve(root, checks, archive, artifact).await
    }

    // Each entry provides the status and announced version for one check request.
    async fn serve(
        root: tempfile::TempDir,
        checks: &[(u16, &str)],
        archive: &'static [u8],
        artifact: FeedArtifact,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let mut config = plugin_config(&format!("{base}/latest.json"));
        config["dangerousInsecureTransportProtocol"] = json!(true);
        config["pubkey"] = json!(artifact.public_key.trim());
        let executable = root.path().join("Fixture.app/Contents/MacOS/Fixture");
        let app = app(true, Some(config), Some(&executable));
        let manifest = |version: &str| {
            let package = json!({
                "url": format!("{base}/fixture.app.tar.gz"),
                "signature": artifact.signature.trim()
            });
            let manifest = match artifact.platform {
                Some(platform) => json!({"version": version, "platforms": {platform: package}}),
                None => {
                    json!({"version": version, "url": package["url"], "signature": package["signature"]})
                }
            };
            manifest.to_string().into_bytes()
        };
        let mut checks = checks
            .iter()
            .map(|(status, version)| (*status, manifest(version)))
            .collect::<std::collections::VecDeque<_>>();
        let server = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut request = String::new();
                socket.read_line(&mut request).await.unwrap();
                let mut header = String::new();
                loop {
                    header.clear();
                    if socket.read_line(&mut header).await.unwrap() == 0 || header == "\r\n" {
                        break;
                    }
                }
                let (status, body) = match request.split_ascii_whitespace().nth(1) {
                    Some("/latest.json") => checks.pop_front().unwrap_or((204, Vec::new())),
                    Some("/fixture.app.tar.gz") => (200, archive.to_vec()),
                    _ => continue,
                };
                let response = format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if socket.write_all(response.as_bytes()).await.is_ok() {
                    let _ = socket.write_all(&body).await;
                }
            }
        });
        Self { app, root, server }
    }

    async fn check(&self) -> Result<Option<AvailableUpdate>, UpdateError> {
        check(self.app.handle()).await
    }
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn excludes_other_checks_until_verified_update_is_cancelled() {
    let feed = Feed::start(&[(200, "2.0.0"), (200, "2.0.0")], ARCHIVE).await;

    let available = feed.check().await.unwrap().unwrap();
    assert_eq!(available.version(), "2.0.0");
    assert!(matches!(feed.check().await, Err(UpdateError::Busy)));
    let mut downloaded_bytes = 0;
    let downloading = available.download(|chunk, _| downloaded_bytes += chunk);
    let mut downloading = Box::pin(downloading);
    assert!(futures_util::poll!(&mut downloading).is_pending());
    assert!(matches!(feed.check().await, Err(UpdateError::Busy)));
    let verified = downloading.await.unwrap();
    assert_eq!(downloaded_bytes, ARCHIVE.len());
    assert!(matches!(feed.check().await, Err(UpdateError::Busy)));
    drop(verified);

    assert!(feed.check().await.unwrap().is_some());
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn releases_flight_on_check_failure_or_cancelled_future() {
    let feed = Feed::start(&[(500, "2.0.0"), (200, "2.0.0")], ARCHIVE).await;

    assert!(matches!(feed.check().await, Err(UpdateError::Check(_))));
    let mut pending = Box::pin(feed.check());
    assert!(futures_util::poll!(&mut pending).is_pending());
    assert!(matches!(feed.check().await, Err(UpdateError::Busy)));
    drop(pending);

    // Cancellation may have sent the request, so the server might return 204 here.
    assert!(feed.check().await.is_ok());
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn releases_flight_on_cancelled_offer_or_download() {
    let feed = Feed::start(&[(200, "2.0.0"), (200, "2.0.0"), (200, "2.0.0")], ARCHIVE).await;
    drop(feed.check().await.unwrap().unwrap());

    let available = feed.check().await.unwrap().unwrap();
    let mut downloading = Box::pin(available.download(|_, _| {}));
    assert!(futures_util::poll!(&mut downloading).is_pending());
    drop(downloading);

    assert!(feed.check().await.unwrap().is_some());
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn applies_stable_version_order_to_the_plugin_check() {
    let feed = Feed::start(
        &[(200, "0.1.0+rebuilt"), (200, "2.0.0-rc.1"), (200, "2.0.0")],
        ARCHIVE,
    )
    .await;

    assert!(feed.check().await.unwrap().is_none());
    assert!(feed.check().await.unwrap().is_none());
    assert_eq!(feed.check().await.unwrap().unwrap().version(), "2.0.0");
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn rejects_an_archive_whose_bytes_fail_verification() {
    let feed = Feed::start(&[(200, "2.0.0")], b"tampered").await;

    let available = feed.check().await.unwrap().unwrap();
    assert!(matches!(
        available.download(|_, _| {}).await,
        Err(UpdateError::Download(
            tauri_plugin_updater::Error::Minisign(minisign_verify::Error::InvalidSignature)
        ))
    ));
    assert!(feed.check().await.unwrap().is_none());
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn rejects_an_archive_with_a_valid_but_versionless_signature() {
    let artifact = FeedArtifact {
        public_key: include_str!("fixtures/fixture-versionless.pub"),
        signature: include_str!("fixtures/fixture-versionless.app.tar.gz.sig"),
        ..SIGNED_ARTIFACT
    };
    let feed = Feed::start_with_artifact(&[(200, "2.0.0")], ARCHIVE, artifact).await;
    let available = feed.check().await.unwrap().unwrap();

    assert!(matches!(
        available.download(|_, _| {}).await,
        Err(UpdateError::Download(
            tauri_plugin_updater::Error::MissingSignedVersion
        ))
    ));
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn rejects_static_and_dynamic_manifests_without_the_universal_archive() {
    for platform in [Some("darwin-aarch64"), None] {
        let artifact = FeedArtifact {
            platform,
            ..SIGNED_ARTIFACT
        };
        let feed = Feed::start_with_artifact(&[(200, "2.0.0")], ARCHIVE, artifact).await;
        let result = feed.check().await;

        assert!(
            matches!(result, Err(UpdateError::MissingUniversalArchive)),
            "{platform:?}"
        );
    }
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn rejects_a_valid_signature_replayed_with_a_higher_manifest_version() {
    let feed = Feed::start(&[(200, "3.0.0")], ARCHIVE).await;

    let available = feed.check().await.unwrap().unwrap();
    assert!(matches!(
        available.download(|_, _| {}).await,
        Err(UpdateError::Download(
            tauri_plugin_updater::Error::SignedVersionMismatch { .. }
        ))
    ));
    assert!(feed.check().await.unwrap().is_none());
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn holds_the_install_lease_until_restart_can_be_requested() {
    let feed = Feed::start(&[(200, "2.0.0")], ARCHIVE).await;
    let available = feed.check().await.unwrap().unwrap();
    let verified = available.download(|_, _| {}).await.unwrap();
    let installed = tokio::task::spawn_blocking(move || verified.install())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(
        std::fs::read(feed.root.path().join("Fixture.app/Contents/marker.txt")).unwrap(),
        b"verified updater fixture\n"
    );
    assert!(matches!(feed.check().await, Err(UpdateError::Busy)));
    drop(installed);
    assert!(matches!(
        feed.check().await,
        Err(UpdateError::BundleChanged)
    ));
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn refuses_to_replace_a_different_bundle_at_the_same_path() {
    let feed = Feed::start(&[(200, "2.0.0"), (200, "2.0.0")], ARCHIVE).await;
    let available = feed.check().await.unwrap().unwrap();
    let verified = available.download(|_, _| {}).await.unwrap();

    let bundle = feed.root.path().join("Fixture.app");
    std::fs::rename(&bundle, feed.root.path().join("Previous.app")).unwrap();
    std::fs::create_dir(&bundle).unwrap();
    std::fs::write(bundle.join("external-update.txt"), "new bundle").unwrap();

    let result = tokio::task::spawn_blocking(move || verified.install())
        .await
        .unwrap();
    assert!(matches!(result, Err(UpdateError::BundleChanged)));
    assert_eq!(
        std::fs::read_to_string(bundle.join("external-update.txt")).unwrap(),
        "new bundle"
    );
    assert!(
        matches!(feed.check().await, Err(UpdateError::BundleChanged)),
        "a retry adopted the replacement bundle"
    );
}

#[tokio::test]
#[cfg(debug_assertions)]
async fn updates_the_canonical_bundle_behind_a_symlink() {
    let root = tempfile::tempdir().unwrap();
    let alias = root.path().join("Fixture.app");
    let bundle = root.path().join("Real.app");
    std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
    std::os::unix::fs::symlink(&bundle, &alias).unwrap();

    let feed = Feed::serve(root, &[(200, "2.0.0")], ARCHIVE, SIGNED_ARTIFACT).await;
    let available = feed.check().await.unwrap().unwrap();
    let verified = available.download(|_, _| {}).await.unwrap();
    let _installed = tokio::task::spawn_blocking(move || verified.install())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(std::fs::read_link(alias).unwrap(), bundle);
    assert_eq!(
        std::fs::read(bundle.join("Contents/marker.txt")).unwrap(),
        b"verified updater fixture\n"
    );
}
