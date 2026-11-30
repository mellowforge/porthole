#!/usr/bin/env bash
#
# Builds the signed, notarized universal macOS release into release/<version>/.
# A failure before promotion leaves the previous release in place. If promotion
# fails, cleanup attempts to restore the previous release and reports its path
# if the restore also fails.
#
#   scripts/release.sh [--skip-notarize]
#
# --skip-notarize stages a local build under release/<version>-local/ with an
# *_UNNOTARIZED.dmg for trying out the build.
#
# Both modes need the Developer ID certificate in Keychain. Stable releases also need the
# notarytool profile, updater passphrase in Keychain, and an absolute
# PORTHOLE_UPDATER_PRIVATE_KEY_PATH with a companion <path>.pub file.

set -euo pipefail

IDENTITY="Developer ID Application: Konstantin Penzin (9R2KGM7B52)"
TEAM_ID="9R2KGM7B52"
NOTARY_PROFILE="porthole-notary"
UPDATER_KEYCHAIN_SERVICE="io.github.mellowforge.porthole.updater"
UPDATER_KEYCHAIN_ACCOUNT="signing-key"
TARGET="universal-apple-darwin"

die() {
  echo "error: $*" >&2
  exit 1
}

usage() {
  echo "usage: scripts/release.sh [--skip-notarize]"
}

NOTARIZE=1
for arg in "$@"; do
  case "$arg" in
    --skip-notarize) NOTARIZE=0 ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      usage >&2
      die "unknown argument: $arg"
      ;;
  esac
done

cd "$(dirname "$0")/.."
# Use only the controlled release overlay and the Keychain signing passphrase.
unset TAURI_CONFIG TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PATH \
  TAURI_SIGNING_PRIVATE_KEY_PASSWORD TAURI_PRIVATE_KEY TAURI_PRIVATE_KEY_PATH TAURI_PRIVATE_KEY_PASSWORD

config_value() {
  node -p "require('./src-tauri/tauri.conf.json').$1"
}

VERSION="$(config_value version)"
PRODUCT="$(config_value productName)"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$ ]] ||
  die "unexpected version in src-tauri/tauri.conf.json: $VERSION"

if [[ "$NOTARIZE" == 1 ]]; then
  [[ "$VERSION" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] ||
    die "updater releases require a stable major.minor.patch version"
fi

node - "$VERSION" <<'JS'
const { readFileSync } = require("node:fs");
const version = process.argv[2];
const read = (path) => readFileSync(path, "utf8");
const npmLock = JSON.parse(read("package-lock.json"));
const cargoPackage = read("src-tauri/Cargo.toml").split(/^(?=\[)/m)
  .find((entry) => /^\[package\][ \t]*(?:#.*)?\r?$/m.test(entry));
const cargoLockPackage = read("src-tauri/Cargo.lock").split(/^\[\[package\]\]/m)
  .find((entry) => /^name = "porthole"$/m.test(entry));
const cargoVersion = (entry) => entry?.match(/^version = "([^"]+)"$/m)?.[1];

for (const [path, value] of [
  ["package.json", JSON.parse(read("package.json")).version],
  ["package-lock.json", npmLock.version],
  ["package-lock.json root package", npmLock.packages?.[""]?.version],
  ["src-tauri/Cargo.toml", cargoVersion(cargoPackage)],
  ["src-tauri/Cargo.lock root package", cargoVersion(cargoLockPackage)],
]) {
  if (value !== version) {
    console.error(`error: ${path} version must match src-tauri/tauri.conf.json (${version})`);
    process.exitCode = 1;
  }
}
JS

OUT="release/$VERSION"
if [[ "$NOTARIZE" == 0 ]]; then
  OUT="$OUT-local"
fi
# Tauri finds the bundle directory through Cargo metadata. Use the same absolute
# path here and for the build, resolving relative overrides from Cargo's directory.
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}"
if [[ "$CARGO_TARGET_DIR" != /* ]]; then
  CARGO_TARGET_DIR="$(pwd -P)/src-tauri/$CARGO_TARGET_DIR"
fi
BUILT_APP="$CARGO_TARGET_DIR/$TARGET/release/bundle/macos/$PRODUCT.app"

# Captured first: with pipefail, `grep -q` closing the pipe early would make
# `security` fail and report a present identity as missing.
identities="$(security find-identity -v -p codesigning)"
grep -qF "\"$IDENTITY\"" <<<"$identities" ||
  die "signing identity not found in the keychain: $IDENTITY"

if [[ "$NOTARIZE" == 1 ]] &&
  ! notary_output="$(xcrun notarytool history --keychain-profile "$NOTARY_PROFILE" 2>&1)"; then
  die "notarytool could not use the keychain profile '$NOTARY_PROFILE':
$notary_output
If the profile does not exist, create it with:
  xcrun notarytool store-credentials $NOTARY_PROFILE --apple-id <apple-id> --team-id $TEAM_ID
It prompts for an app-specific password."
fi

# Inside release/ so that the final move is a rename on the same volume.
mkdir -p release
LOCK="$PWD/release/.build-lock"
mkdir "$LOCK" || die "could not acquire the release lock at $LOCK.
If no release build is running, check release/.work-*/previous for a saved release before removing the lock."
WORK=""
cleanup() {
  if [[ -n "$WORK" ]]; then
    if [[ -e "$WORK/previous" && ! -e "$OUT" ]] && ! mv "$WORK/previous" "$OUT"; then
      echo "error: the previous release is still at $WORK/previous" >&2
      rmdir "$LOCK"
      return
    fi
    rm -rf "$WORK"
  fi
  rmdir "$LOCK"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
WORK="$(mktemp -d "$PWD/release/.work-XXXXXX")"

STAGE="$WORK/out"
mkdir "$STAGE"
APP_NAME="$PRODUCT.app"
APP="$STAGE/$APP_NAME"
ASSET_BASE="${PRODUCT}_${VERSION}_universal"
BUILD_ARGS=(--target "$TARGET" --bundles app)
if [[ "$NOTARIZE" == 1 ]]; then
  DMG="$STAGE/$ASSET_BASE.dmg"
  ARCHIVE="$STAGE/$ASSET_BASE.app.tar.gz"
  MANIFEST="$STAGE/latest.json"
  OVERLAY="$WORK/tauri.updater.json"
  [[ "${PORTHOLE_UPDATER_PRIVATE_KEY_PATH:-}" == /* ]] ||
    die "set PORTHOLE_UPDATER_PRIVATE_KEY_PATH to an absolute path outside the repository"
  UPDATER_KEY="$(node - "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH" <<'JS'
const { realpathSync, statSync } = require("node:fs");
try {
  const path = realpathSync(process.argv[2]);
  const { mode, uid } = statSync(path);
  if ((mode & 0o170000) !== 0o100000 || (mode & 0o077) !== 0 || uid !== process.getuid()) {
    process.exit(1);
  }
  process.stdout.write(path);
} catch {
  process.exit(1);
}
JS
  )" || die "the updater private key must be a regular owner-only file"
  case "$UPDATER_KEY" in
    "$(pwd -P)"/*) die "keep the updater private key outside the repository" ;;
  esac
  if git -C "$(dirname "$UPDATER_KEY")" rev-parse --git-dir >/dev/null 2>&1; then
    die "keep the updater private key outside Git repositories"
  fi
  node scripts/release-updater.mjs overlay "$UPDATER_KEY.pub" "$OVERLAY"
  BUILD_ARGS+=(--config "$OVERLAY")
else
  DMG="$STAGE/${ASSET_BASE}_UNNOTARIZED.dmg"
fi

json_field() {
  node -e '
    let text = "";
    process.stdin.on("data", (chunk) => (text += chunk)).on("end", () => {
      let value;
      try { value = JSON.parse(text)[process.argv[1]]; } catch {}
      process.stdout.write(value == null ? "" : String(value));
    });
  ' "$1"
}

# Submits a file and fails unless Apple accepts it. The status is read from the
# result because a finished submission can be rejected.
notarize() {
  local file="$1" result id status
  echo "==> Notarizing $(basename "$file")"
  result="$(xcrun notarytool submit "$file" --keychain-profile "$NOTARY_PROFILE" --wait --output-format json)" || true
  id="$(json_field id <<<"$result")"
  status="$(json_field status <<<"$result")"
  echo "    submission ${id:-unknown}: ${status:-no status}"
  if [[ "$status" != "Accepted" ]]; then
    echo "$result" >&2
    [[ -z "$id" ]] || xcrun notarytool log "$id" --keychain-profile "$NOTARY_PROFILE" >&2 || true
    die "notarization of $(basename "$file") failed"
  fi
}

staple() {
  echo "==> Stapling $(basename "$1")"
  xcrun stapler staple "$1"
  xcrun stapler validate "$1"
}

verify_app() {
  local app="$1" plist executable app_version signature arch
  plist="$app/Contents/Info.plist"
  codesign --verify --deep --strict "$app"
  signature="$(codesign -dv --verbose=4 "$app" 2>&1)"
  grep -q '^Timestamp=' <<<"$signature" || die "$app has no secure timestamp"
  app_version="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$plist")"
  [[ "$app_version" == "$VERSION" ]] || die "$app has version $app_version, expected $VERSION"
  executable="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$plist")"
  for arch in x86_64 arm64; do
    lipo "$app/Contents/MacOS/$executable" -verify_arch "$arch" ||
      die "$executable has no $arch slice"
  done
}

sign_updater_archive() (
  # Keep the passphrase out of the parent environment, argv, and trace output.
  set +x
  local password
  password="$(security find-generic-password -s "$UPDATER_KEYCHAIN_SERVICE" \
    -a "$UPDATER_KEYCHAIN_ACCOUNT" -w 2>/dev/null)" ||
    die "no updater signing passphrase in Keychain for $UPDATER_KEYCHAIN_SERVICE / $UPDATER_KEYCHAIN_ACCOUNT"
  [[ -n "$password" ]] || die "the updater signing passphrase is empty"
  TAURI_SIGNING_PRIVATE_KEY_PATH="$UPDATER_KEY" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$password" \
    ./node_modules/.bin/tauri signer sign --app-version "$VERSION" "$ARCHIVE" </dev/null >/dev/null 2>&1 ||
    die "updater signing failed; check the protected key and its Keychain passphrase"
)

build_updater_archive() {
  local extracted_app="$WORK/extracted/$APP_NAME" hardlink
  echo "==> Packaging and verifying $(basename "$ARCHIVE")"
  # Tauri strips the root from each entry path but leaves hard link sources unchanged.
  hardlink="$(find "$APP" ! -type d -links +1 -print -quit)"
  [[ -z "$hardlink" ]] || die "updater archives cannot contain hard links: $hardlink"
  # Tauri's installer strips the first path component and does not unpack
  # AppleDouble sidecars or extended attributes as macOS metadata.
  COPYFILE_DISABLE=1 tar -czf "$ARCHIVE" --no-mac-metadata --no-xattrs --no-acls --no-fflags \
    -C "$STAGE" "$APP_NAME"
  tar -tzf "$ARCHIVE" | awk -F / -v app="$APP_NAME" '
    $1 != app { bad = 1 }
    $0 == (app "/") { root = 1 }
    { for (i = 2; i <= NF; i++) if ($i == "." || $i == ".." || $i ~ /^\._/) bad = 1 }
    END { exit (bad || !root) }
  ' || die "updater archive must have only one app bundle at its root"
  mkdir -p "$extracted_app"
  COPYFILE_DISABLE=1 tar -xzf "$ARCHIVE" --strip-components 1 -C "$extracted_app"
  diff -qr "$APP" "$extracted_app"
  verify_app "$extracted_app"
  xcrun stapler validate "$extracted_app"

  sign_updater_archive
  node scripts/release-updater.mjs manifest "$OVERLAY" "$ARCHIVE" "$VERSION" "$MANIFEST"
}

echo "==> Building $PRODUCT $VERSION for $TARGET"
# Tauri notarizes on its own when these are set, and cannot use a notarytool
# profile. The app is notarized below instead.
unset APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID APPLE_API_KEY APPLE_API_KEY_PATH \
  APPLE_API_ISSUER APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD
# Only the app: a DMG made at this point would hold the app before stapling.
CARGO_TARGET_DIR="$CARGO_TARGET_DIR" APPLE_SIGNING_IDENTITY="$IDENTITY" \
  npm run tauri build -- "${BUILD_ARGS[@]}" -- --locked

[[ -d "$BUILT_APP" ]] || die "build finished without producing $BUILT_APP"
ditto "$BUILT_APP" "$APP"

echo "==> Checking the app"
verify_app "$APP"

if [[ "$NOTARIZE" == 1 ]]; then
  ditto -c -k --keepParent "$APP" "$WORK/$PRODUCT.zip"
  notarize "$WORK/$PRODUCT.zip"
  staple "$APP"
fi

echo "==> Building $(basename "$DMG")"
mkdir "$WORK/dmg"
ditto "$APP" "$WORK/dmg/$PRODUCT.app"
ln -s /Applications "$WORK/dmg/Applications"
# hdiutil occasionally fails with "Resource busy" right after a volume operation.
attempt=1
until hdiutil create -volname "$PRODUCT" -srcfolder "$WORK/dmg" -fs HFS+ -format UDZO -ov "$DMG"; do
  [[ "$attempt" -lt 3 ]] || die "hdiutil could not create $DMG"
  attempt=$((attempt + 1))
  sleep 3
done
codesign --force --sign "$IDENTITY" --timestamp "$DMG"
codesign --verify --strict "$DMG"

if [[ "$NOTARIZE" == 1 ]]; then
  notarize "$DMG"
  staple "$DMG"
fi

if [[ "$NOTARIZE" == 1 ]]; then
  echo "==> Verifying the stapled app and the DMG"
  codesign --verify --deep --strict "$APP"
  spctl -a -t open --context context:primary-signature "$DMG"
  build_updater_archive
  (
    cd "$STAGE"
    shasum -a 256 "${DMG##*/}" "${ARCHIVE##*/}" "${ARCHIVE##*/}.sig" "${MANIFEST##*/}" >SHA256SUMS.txt
    shasum -a 256 -c SHA256SUMS.txt
  )
fi

# Set the old release aside for promotion. The EXIT trap attempts to put it back
# if the move fails.
if [[ -e "$OUT" ]]; then
  mv "$OUT" "$WORK/previous"
fi
mv "$STAGE" "$OUT" || die "could not move the build to $OUT"

echo "==> Done: $OUT"
ls -1 "$OUT"
if [[ "$NOTARIZE" == 0 ]]; then
  echo "warning: --skip-notarize was given: this build is signed but NOT notarized and must not be shipped." >&2
fi
