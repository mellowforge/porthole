# Contributing to Porthole

Porthole is a Tauri 2 desktop app: a Rust core in `src-tauri` and a React/TypeScript UI in `src`.

## Prerequisites

- macOS with the Xcode Command Line Tools (`xcode-select --install`)
- Node 22 or newer
- Rust (stable toolchain)
- Docker (only for the integration tests and the manual check)

## Install and run

```sh
npm install
npm run tauri dev
```

To work on the UI alone, without the Rust side, start the Vite dev server and open it with mock data:

```sh
npm run dev
```

Then open <http://localhost:1420/?mock> in a browser. The mock only exists on the dev server; tests and production builds never use it.

## Tests

All commands run from the repository root.

UI tests and type checks:

```sh
npm test
npx tsc --noEmit
npx tsc -p tsconfig.node.json --noEmit
```

Rust unit tests and integration tests (the integration tests need the test databases running):

```sh
docker compose -f docker-compose.test.yml up -d --wait   # PG 11 on :54311, PG 17 on :54317, MySQL 8.4 on :33084, MariaDB 11.4 on :33114,
                                                        # MongoDB 6.0 on :27060, 8.0 on :27080, 8.0 replica set on :27082
(cd src-tauri && cargo test)
(cd src-tauri && cargo clippy --all-targets -- -D warnings)
docker compose -f docker-compose.test.yml down    # when finished
```

`cargo test` runs the unit tests and the integration tests in `src-tauri/tests`. The integration tests serialize themselves.

`tests/pg_integration.rs` runs against both PostgreSQL servers. To target other servers, set `TEST_PG_URLS` to a comma-separated list of URLs:

```sh
(cd src-tauri && TEST_PG_URLS="postgres://user:pass@host:5432/db" cargo test --test pg_integration)
```

Default: `postgres://postgres:test@localhost:54311/app_test,postgres://postgres:test@localhost:54317/app_test`.

`tests/mysql_integration.rs` runs against both MySQL and MariaDB the same way; it recreates the databases `fx` and `fx_other` and the user `ts_app` on each. To target other servers, set `TEST_MYSQL_URLS`:

```sh
(cd src-tauri && TEST_MYSQL_URLS="mysql://root:pass@host:3306/app_test" cargo test --test mysql_integration)
```

`tests/mongo_integration.rs` runs against MongoDB 6.0 and 8.0 (standalone, with auth) and an 8.0 single-node replica set (no auth; `--wait` holds until its healthcheck has initiated it). It recreates the databases `fx` and `fx_other` on each, and on the servers with auth the read-only user `ro` (role `read` on `fx`). To target other servers, set `TEST_MONGO_URLS`; a URL without a user is treated as a server without auth:

```sh
(cd src-tauri && TEST_MONGO_URLS="mongodb://root:pass@host:27017/?authSource=admin" cargo test --test mongo_integration)
```

Default: `mongodb://root:test@localhost:27060/?authSource=admin,mongodb://root:test@localhost:27080/?authSource=admin,mongodb://localhost:27082/`.

One test touches the real macOS Keychain and is ignored by default. Run it on a Mac with:

```sh
(cd src-tauri && cargo test --lib keychain_roundtrip -- --ignored)
```

Run `bash scripts/test-ssh.sh` for the isolated SSH integration check. It creates disposable SSH keys and a test CA, starts a Docker bastion and three databases, runs the tunnel tests, and tears down the fixtures. The database addresses are only resolvable within the Docker network.

## Build a local app

```sh
npm run tauri build
```

The results are in `src-tauri/target/release/bundle/`:

- `macos/Porthole.app`
- `dmg/Porthole_<version>_<arch>.dmg`, where `<arch>` is your Mac's architecture (`aarch64` or `x64`)

This build is not signed with a Developer ID, so macOS will warn when you open it unless you sign it with your own Developer ID. To build a signed, notarized release, see [Releasing](#releasing-maintainers).

## Manual check

The window, menus, dialogs and Keychain are checked by hand. See [docs/manual-check.md](docs/manual-check.md).

## Where data lives

- Connection profiles, saved queries, history and open tabs: `~/Library/Application Support/io.github.mellowforge.porthole/app.db` (SQLite)
- Passwords: macOS Keychain, service `io.github.mellowforge.porthole`, account `connection:{id}`. Passwords are never written to `app.db`.

## Internal Windows and Linux builds

Build from a clean checkout with Node 22 or newer and stable Rust. Keep the initial packages on local build hosts or in restricted storage. Record the commit and SHA-256 with each installer.

On Windows 11 x64, install the MSVC C++ Build Tools, Windows SDK, and the Rust MSVC x64 target. Build the unsigned per-user installer:

```powershell
npm ci
npm run tauri build -- --target x86_64-pc-windows-msvc --bundles nsis --no-sign -- --locked
Get-FileHash src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/*-setup.exe
```

The installer uses the system WebView2 runtime and can download its bootstrapper on connected machines. Windows saves credentials in Credential Manager. SSH agent authentication uses the Windows OpenSSH Authentication Agent service. PostgreSQL through SSH on Windows supports TLS through `verify-ca`. It rejects `verify-full` before connecting because the loopback transport cannot verify the original database hostname. Direct PostgreSQL connections still support `verify-full`.

On Ubuntu 22.04 amd64, install the Tauri build dependencies and the D-Bus headers:

```sh
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev libdbus-1-dev
npm ci
npm run tauri build -- --target x86_64-unknown-linux-gnu --bundles deb -- --locked
sha256sum src-tauri/target/x86_64-unknown-linux-gnu/release/bundle/deb/*.deb
```

Linux saves credentials using the desktop Secret Service. GNOME Keyring is one provider. Unlock the keyring in the same desktop session as Porthole before testing saved credentials. Install the package with `sudo apt install ./<package>.deb` to resolve the runtime dependencies.

Use the [internal desktop checks](docs/manual-check.md#internal-windows-and-linux-packages) for acceptance. The pull request workflow validates Windows in a disposable runner and leaves the installer there.

## Feature delivery

1. Implement the feature on a branch. Update the relevant user and contributor docs and manual checks in the same PR. Bump the release version consistently in `package.json`, both root version entries in `package-lock.json`, `src-tauri/Cargo.toml`, the `porthole` package entry in `src-tauri/Cargo.lock`, and `src-tauri/tauri.conf.json`.
2. Run the checks above and the relevant steps in the [manual checklist](docs/manual-check.md). Push the branch and open a PR against `main` with the feature summary, verification results, and intended release version.
3. After the PR merges, a maintainer builds and publishes a signed, notarized macOS release from the merge commit on the release Mac. When explicitly asked to handle the release, Codex watches for the PR to merge and runs the same steps on that Mac.

## Releasing (maintainers)

`scripts/release.sh` builds the signed, notarized universal app and its updater assets. Set `PORTHOLE_UPDATER_PRIVATE_KEY_PATH` as described below before running it.

```sh
scripts/release.sh
```

It writes the following to the git-ignored `release/<version>/` directory. The script reads the stable `major.minor.patch` version from `src-tauri/tauri.conf.json` and checks that the npm and Cargo versions match.

- `Porthole.app`, the signed and stapled local app bundle.
- `Porthole_<version>_universal.dmg`, the signed and stapled installer.
- `Porthole_<version>_universal.app.tar.gz`, an updater archive containing the same signed and stapled app as the DMG.
- `Porthole_<version>_universal.app.tar.gz.sig`, the archive’s updater signature bound to the release version.
- `latest.json`, the stable feed manifest with the `macos-universal` archive URL for the exact release tag and its signature.
- `SHA256SUMS.txt`, covering the DMG, archive, detached signature, and manifest.

`scripts/release.sh --skip-notarize` stages a Developer ID-signed app and `Porthole_<version>_universal_UNNOTARIZED.dmg` under `release/<version>-local/` for local testing. This mode skips notarization, stapling, updater configuration and assets, and checksum generation. Keep its output local.

The script verifies the full staging directory before moving it into place. If a build is interrupted and `release/.build-lock` remains, first confirm that no release build is running. Inspect `release/.work-*/previous` for a saved release. If its destination is missing, move the saved directory back to `release/<version>/` or `release/<version>-local/` as appropriate. If the destination already exists, verify its build and checksums where available before removing a backup. Remove the stale lock with `rmdir release/.build-lock` after checking the saved release, then rerun the build.

### Release Mac setup

1. Install both Rust targets of the universal build:

   ```sh
   rustup target add aarch64-apple-darwin x86_64-apple-darwin
   ```

2. Install the Developer ID Application certificate named at the top of the script in your login keychain.
3. Store the notary credentials in a keychain profile. The command prompts for an app-specific password:

   ```sh
   xcrun notarytool store-credentials porthole-notary --apple-id <apple-id> --team-id <team-id>
   ```

4. Install the locked CLI with `npm ci`. To provision the first updater signing key, choose an absolute path outside any Git repository. Run the signer on the release Mac and enter a strong passphrase when prompted.

   ```sh
   export PORTHOLE_UPDATER_PRIVATE_KEY_PATH="$HOME/.local/share/porthole-release/updater.key"
   (
     unset CI
     umask 077
     mkdir -p "$(dirname "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH")"
     ./node_modules/.bin/tauri signer generate -w "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH"
     chmod 600 "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH"
   )
   ```

   Keep the matching public key alongside it at `<path>.pub`. The release script requires a regular private key file owned by the build user, with access limited to that user. Set `PORTHOLE_UPDATER_PRIVATE_KEY_PATH` in each release shell.
5. In Keychain Access, add a generic password to the login keychain named `io.github.mellowforge.porthole.updater` (the service) with account `signing-key`. Store the private key’s passphrase there. Keep an encrypted backup of the private key, its companion public key, and access to the passphrase. Reuse the same key pair for stable builds. Existing installs trust the public key embedded in their app, so losing the key or changing it without a migration requires users to install a new DMG.

Keep keys and passphrases out of Git, `.env` files, shell history, and build logs.

Before publishing the repository or a release, run the audit:

```sh
scripts/audit-public.sh
```

It fails if a tracked file holds credentials, key files or personal home folders. It also applies any extra patterns from the optional, git-ignored file named in the script.

### Build and publish a merged feature

1. Fetch `origin/main`. Confirm the PR is merged and its merge commit is reachable from `origin/main`. Use a clean checkout of that exact commit. Read the version from `src-tauri/tauri.conf.json` and confirm the matching `v<version>` tag is available on GitHub. If a tag or draft already exists from a previous attempt, confirm the tag points to the same commit before resuming.
2. Install the locked frontend dependencies with `npm ci`, run `scripts/audit-public.sh`, then run `scripts/release.sh` with notarization enabled. The script verifies both architecture slices, the signatures, the notarization staples, and the DMG with Gatekeeper. From `release/<version>/`, run `shasum -a 256 -c SHA256SUMS.txt`. Mount the DMG, copy the app out, and launch it to smoke-test the packaged build. Exercise the installed-to-installed update with the disposable fixture. [macOS updater checklist](docs/manual-check.md#macos-updater)
3. Create a draft GitHub release for `v<version>` with the verified commit SHA as the target and notes describing the changes since the previous release. Upload all five assets from the same build (the DMG, updater archive, `.sig`, `latest.json`, and `SHA256SUMS.txt`). Keep the standalone `Porthole.app` local. Confirm that all five downloads are in the draft and the checksum file covers the other four assets. Publish as a stable release and mark it as latest. Keep Windows and Linux testing packages on the prerelease.
4. Verify the public tag’s commit and download the five published assets. Recheck `SHA256SUMS.txt` and confirm that GitHub’s `/releases/latest/download/latest.json` serves the same manifest, with the expected version, `macos-universal` entry, signature, and archive URL under `/releases/download/v<version>/`. The first updater-enabled stable build is 1.4.0. Existing users install it from the DMG and receive newer stable versions through the app.

Before publishing the repository, also check its history:

```sh
scripts/audit-public.sh --history --single-commit
```

`--history` also checks the author and committer emails, messages and tree paths of every commit reachable from `HEAD`. `--single-commit` fails if there is more than one such commit. `--single-commit` needs `--history`.

### Manual reinstall and rollback

Quit Porthole and replace `Porthole.app` from a stable DMG to recover from an installation failure. If the error reports a saved bundle and destination, you can restore that bundle to the shown location with Porthole closed. App replacement leaves the application support directory and Keychain in place.

Before an upgrade you may need to roll back, quit Porthole and snapshot `~/Library/Application Support/io.github.mellowforge.porthole/` as a directory, including any SQLite sidecar files. Keep the earlier signed DMG and access to the relevant Keychain entries. A newer app may change the data format. To roll back, quit Porthole, save a copy of the current application support directory, then pair the earlier app with its pre-upgrade data snapshot. That restores local app data to the snapshot point. Credentials live in Keychain, and edits or transactions already committed to a connected database remain committed.
