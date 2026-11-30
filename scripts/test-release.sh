#!/usr/bin/env bash
# Exercises the macOS release script with disposable updater keys and a fake Apple toolchain.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
FIXTURE="$(mktemp -d "${TMPDIR:-/tmp}/porthole-release-test.XXXXXX")"
trap 'rm -rf "$FIXTURE"' EXIT
FIXTURE="$(cd "$FIXTURE" && pwd -P)"
REPO="$FIXTURE/repo"
FAKES="$FIXTURE/bin"
mkdir -p "$FAKES" "$REPO/scripts" "$REPO/src-tauri" "$REPO/node_modules/.bin" "$FIXTURE/keys"
cp "$ROOT"/scripts/release*.sh "$REPO/scripts/"
for helper in "$ROOT"/scripts/release-*.mjs; do
  [[ ! -f "$helper" ]] || cp "$helper" "$REPO/scripts/"
done
cp "$ROOT"/{package.json,package-lock.json} "$REPO/"
cp "$ROOT"/src-tauri/{tauri.conf.json,Cargo.toml,Cargo.lock} "$REPO/src-tauri/"
export TAURI_FIXTURE_CLI="$ROOT/node_modules/.bin/tauri"
export RELEASE_TEST_CAPTURE="$FIXTURE/capture"
export PORTHOLE_UPDATER_PRIVATE_KEY_PATH="$FIXTURE/keys/updater.key"
export RELEASE_TEST_PASSWORD="disposable-fixture-passphrase"
chmod 700 "$FIXTURE/keys"
"$TAURI_FIXTURE_CLI" signer generate --ci --password "$RELEASE_TEST_PASSWORD" \
  --write-keys "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH" >"$FIXTURE/generate.log" 2>&1
mkdir "$RELEASE_TEST_CAPTURE"
export PATH="$FAKES:$PATH"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="should-not-be-inherited"

cat > "$FAKES/npm" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1 $2 $3 $4 $5 $6 $7 $8" == 'run tauri build -- --target universal-apple-darwin --bundles app' ]]
[[ -z "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" ]] || touch "$RELEASE_TEST_CAPTURE/build-credential"
shift 8
if [[ "${1:-}" == --config ]]; then
  cp "$2" "$RELEASE_TEST_CAPTURE/overlay.json"
  shift 2
fi
[[ "$*" == '-- --locked' ]]
# Start with a signed but unstapled bundle and preserve a relative symlink.
app="src-tauri/target/universal-apple-darwin/release/bundle/macos/Porthole.app"
mkdir -p "$app"/Contents/{MacOS,Resources}
version="$(node -p 'require("./src-tauri/tauri.conf.json").version')"
/usr/libexec/PlistBuddy -c 'Add :CFBundleExecutable string porthole' \
  -c "Add :CFBundleShortVersionString string ${RELEASE_TEST_APP_VERSION:-$version}" "$app/Contents/Info.plist"
printf 'x86_64 arm64\n' > "$app/Contents/MacOS/porthole"
chmod +x "$app/Contents/MacOS/porthole"
ln -s ../MacOS/porthole "$app/Contents/Resources/executable"
SH
cat > "$FAKES/security" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "$1" in
  find-identity)
    printf '"Developer ID Application: Konstantin Penzin (9R2KGM7B52)"\n'
    ;;
  find-generic-password)
    [[ "$*" == 'find-generic-password -s io.github.mellowforge.porthole.updater -a signing-key -w' ]]
    printf 'keychain\n' >> "$RELEASE_TEST_CAPTURE/events"
    printf '%s\n' "$RELEASE_TEST_PASSWORD"
    ;;
  *) exit 1 ;;
esac
SH
cat > "$FAKES/xcrun" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "$1 $2" in
  'notarytool history') ;;
  'notarytool submit')
    [[ -s "$3" ]]
    printf '{"id":"fixture-notarization","status":"Accepted"}\n'
    ;;
  'stapler staple')
    if [[ -d "$3" ]]; then
      touch "$3/Contents/StapledTicket"
    else
      [[ -s "$3" ]]
    fi
    ;;
  'stapler validate')
    if [[ -d "$3" ]]; then
      [[ -f "$3/Contents/StapledTicket" ]]
      if [[ "$3" == */extracted/* ]]; then
        printf 'validate-extracted-ticket\n' >> "$RELEASE_TEST_CAPTURE/events"
        [[ "${RELEASE_TEST_FAILURE:-}" != staple ]]
      fi
    else
      [[ -s "$3" ]]
    fi
    ;;
  *) exit 1 ;;
esac
SH
cat > "$FAKES/hdiutil" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1 $4" == 'create -srcfolder' ]]
# A tar is enough to check the exact app tree the DMG builder received.
tar -czf "${@: -1}" -C "$5" Porthole.app Applications
SH
cat > "$FAKES/codesign" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "$1" in
  -dv) printf 'Timestamp=fixture\n' >&2 ;;
  --verify)
    path="${@: -1}"
    [[ -e "$path" ]]
    if [[ "$path" == */extracted/* ]]; then
      printf 'validate-extracted-signature\n' >> "$RELEASE_TEST_CAPTURE/events"
      [[ "${RELEASE_TEST_FAILURE:-}" != codesign ]]
    fi
    ;;
  --force) [[ -s "${@: -1}" ]] ;;
  *) exit 1 ;;
esac
SH
cat > "$FAKES/lipo" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "$2" == -verify_arch ]]
if [[ "$1" == */extracted/* ]]; then
  printf 'validate-extracted-%s\n' "$3" >> "$RELEASE_TEST_CAPTURE/events"
  [[ "${RELEASE_TEST_FAILURE:-}" != "$3" ]] || exit 1
fi
grep -qw "$3" "$1"
SH
cat > "$FAKES/mv" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${RELEASE_TEST_FAILURE:-}" == move && "$1" == */out ]]; then
  exit 1
fi
exec /bin/mv "$@"
SH
cat > "$FAKES/spctl" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ -s "${@: -1}" ]]
SH
cat > "$REPO/node_modules/.bin/tauri" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1 $2 $3" == 'signer sign --app-version' ]]
[[ "$TAURI_SIGNING_PRIVATE_KEY_PASSWORD" == "$RELEASE_TEST_PASSWORD" ]]
[[ "$TAURI_SIGNING_PRIVATE_KEY_PATH" == "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH" ]]
[[ "${RELEASE_TEST_FAILURE:-}" != signer ]] || exit 1
tar -tzf "$5" | grep -x 'Porthole.app/Contents/StapledTicket' >/dev/null
printf 'signer\n' >> "$RELEASE_TEST_CAPTURE/events"
if [[ "${RELEASE_TEST_FAILURE:-}" == version ]]; then
  set -- "$1" "$2" "$3" 1.0.0 "$5"
fi
"$TAURI_FIXTURE_CLI" "$@" || exit 1
if [[ "${RELEASE_TEST_FAILURE:-}" == tamper ]]; then
  printf 'tampered after signing' >> "$5"
fi
SH
chmod +x "$FAKES"/* "$REPO/node_modules/.bin/tauri"

fail() {
  echo "release fixture: $*" >&2
  if [[ -f "$FIXTURE/release.log" ]]; then
    cat "$FIXTURE/release.log" >&2
  fi
  exit 1
}

run_release() {
  rm -rf "$REPO/src-tauri/target"
  rm -f "$RELEASE_TEST_CAPTURE"/{overlay.json,events,build-credential}
  (cd "$REPO" && bash -x scripts/release.sh "$@") >"$FIXTURE/release.log" 2>&1
}

expect_clean_work() {
  [[ -z "$(find "$REPO/release" -mindepth 1 -maxdepth 1 -name '.*' -print)" ]] ||
    fail "temporary release state survived"
}

run_release || fail "stable release failed"
[[ -f "$RELEASE_TEST_CAPTURE/overlay.json" ]] || fail "stable build did not receive an updater overlay"
[[ ! -e "$RELEASE_TEST_CAPTURE/build-credential" ]] || fail "build received a signer credential"
[[ ! -e "$REPO/src-tauri/tauri.macos.conf.json" ]] || fail "updater configuration escaped staging"
VERSION="$(node -p 'require(process.argv[1]).version' "$REPO/src-tauri/tauri.conf.json")"
OUT="$REPO/release/$VERSION"
FILE="Porthole_${VERSION}_universal"
ARCHIVE="$FILE.app.tar.gz"
for asset in "$FILE.dmg" "$ARCHIVE" "$ARCHIVE.sig" latest.json SHA256SUMS.txt; do
  [[ -s "$OUT/$asset" ]] || fail "missing $asset"
done
node --input-type=commonjs - "$OUT" "$RELEASE_TEST_CAPTURE/overlay.json" \
  "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH.pub" "$ARCHIVE" "$VERSION" <<'JS'
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const path = require("node:path");
const [out, overlayPath, publicKeyPath, archive, version] = process.argv.slice(2);
const read = (name) => readFileSync(path.join(out, name), "utf8");
const signature = read(archive + ".sig").trim();
assert.deepEqual(JSON.parse(readFileSync(overlayPath, "utf8")).plugins.updater, {
  pubkey: readFileSync(publicKeyPath, "utf8").trim(),
  endpoints: ["https://github.com/mellowforge/porthole/releases/latest/download/latest.json"],
  requireSignedVersion: true,
});
const manifest = JSON.parse(read("latest.json"));
assert.equal(manifest.version, version);
assert.deepEqual(manifest.platforms, {
  "macos-universal": {
    signature,
    url: `https://github.com/mellowforge/porthole/releases/download/v${version}/${archive}`,
  },
});
assert.ok(Buffer.from(signature, "base64").toString().includes(`\tversion:${version}\n`));
const checksums = read("SHA256SUMS.txt").trim().split("\n").map((line) => line.slice(66)).sort();
assert.deepEqual(checksums, [archive, archive + ".sig", `Porthole_${version}_universal.dmg`, "latest.json"].sort());
JS
(cd "$OUT" && shasum -a 256 -c SHA256SUMS.txt)
mkdir "$FIXTURE/extract-update" "$FIXTURE/extract-dmg"
tar -xzf "$OUT/$ARCHIVE" --strip-components 1 -C "$FIXTURE/extract-update"
tar -xzf "$OUT/$FILE.dmg" -C "$FIXTURE/extract-dmg"
[[ -f "$FIXTURE/extract-update/Contents/StapledTicket" ]] || fail "archive lost the staple"
[[ "$(readlink "$FIXTURE/extract-update/Contents/Resources/executable")" == ../MacOS/porthole ]] ||
  fail "archive lost the bundle symlink"
diff -qr "$FIXTURE/extract-update" "$FIXTURE/extract-dmg/Porthole.app"
for event in validate-extracted-ticket validate-extracted-signature validate-extracted-x86_64 validate-extracted-arm64; do
  grep -qx "$event" "$RELEASE_TEST_CAPTURE/events" || fail "missing $event"
done
[[ "$(tail -n 2 "$RELEASE_TEST_CAPTURE/events")" == $'keychain\nsigner' ]] ||
  fail "keychain lookup occurred outside signing"
[[ "$(grep -cx keychain "$RELEASE_TEST_CAPTURE/events")" == 1 ]] || fail "repeated password lookup"
! grep -qF "$RELEASE_TEST_PASSWORD" "$FIXTURE/release.log" || fail "password reached release output"
expect_clean_work

touch "$OUT/previous-release"
for failure in staple codesign x86_64 arm64 signer version tamper move; do
  if RELEASE_TEST_FAILURE="$failure" run_release; then
    fail "$failure failure was accepted"
  fi
  if [[ "$failure" == tamper ]]; then
    grep -q 'Updater archive signature verification failed' "$FIXTURE/release.log" ||
      fail "tampering failed for the wrong reason"
  fi
  [[ -f "$OUT/previous-release" ]] || fail "$failure failure replaced the previous release"
  (cd "$OUT" && shasum -a 256 -c SHA256SUMS.txt) >/dev/null
  expect_clean_work
done

# A different valid key is as unusable as a corrupt archive for installed clients.
"$TAURI_FIXTURE_CLI" signer generate --ci --password "$RELEASE_TEST_PASSWORD" \
  --write-keys "$FIXTURE/keys/other.key" >"$FIXTURE/generate.log" 2>&1
mv "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH.pub" "$FIXTURE/keys/matching.pub"
cp "$FIXTURE/keys/other.key.pub" "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH.pub"
if run_release; then
  fail "a mismatched signing key was accepted"
fi
grep -q 'Updater signature does not match the embedded public key' "$FIXTURE/release.log" ||
  fail "mismatched signing key failed for the wrong reason"
mv "$FIXTURE/keys/matching.pub" "$PORTHOLE_UPDATER_PRIVATE_KEY_PATH.pub"
[[ -f "$OUT/previous-release" ]] || fail "mismatched key replaced the previous release"
expect_clean_work

if RELEASE_TEST_APP_VERSION=1.0.0 run_release; then
  fail "build version differing from the release was accepted"
fi
[[ -f "$OUT/previous-release" ]] || fail "mislabeled app replaced the previous release"
expect_clean_work

# Neither provisioning credentials nor an updater overlay is needed for a local build.
PORTHOLE_UPDATER_PRIVATE_KEY_PATH= run_release --skip-notarize || fail "local build failed"
[[ ! -e "$RELEASE_TEST_CAPTURE/overlay.json" && ! -e "$RELEASE_TEST_CAPTURE/events" ]] ||
  fail "skip-notarize used updater configuration or release signing"
[[ ! -e "$RELEASE_TEST_CAPTURE/build-credential" ]] || fail "local build received a signer credential"
[[ -f "$OUT/${FILE}_UNNOTARIZED.dmg" && -d "$OUT/Porthole.app" ]] || fail "local output is incomplete"
[[ "$(find "$OUT" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')" == 2 ]] ||
  fail "local build staged a public release asset"
expect_clean_work
echo "release fixture passed"
