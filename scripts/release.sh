#!/usr/bin/env bash
# Builds, signs and packages Emerald Core for download from GitHub Releases.
#
#   scripts/release.sh
#
#   1. Universal build of the sandboxed app (LocalRelease configuration, App Store engine features)
#   2. Signature with the project's own self-signed identity: Hardened Runtime, the app's four
#      entitlements. The app is not notarized by Apple, so macOS asks once before the first launch
#      ("Open Anyway", see README). The identity never changes between releases, so the app's
#      designated requirement stays the same and macOS keeps the folder permissions people gave it
#      (an ad-hoc signature changes with every build, and macOS would ask again after each update).
#   3. DMG with an Applications shortcut (hdiutil)
#   4. Checks: signature, designated requirement, entitlements; the Gatekeeper result is printed
#   5. SHA-256 file
#
# Output: target/dist/EmeraldCore-<version>.dmg and .dmg.sha256. Nothing is uploaded.
# SIGNING_IDENTITY (default "Emerald Core Release") must be in the keychain; its private key stays
# there and is never part of the repository. SIGNING_CERT_SHA1 is the certificate every release is
# signed with: signing with another one would make macOS ask everyone for their permissions again.
# Each step checks what it needs and stops (exit 2) with what to do when it is missing.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"
identity=${SIGNING_IDENTITY:-Emerald Core Release}
expected_cert=$(tr '[:upper:]' '[:lower:]' <<<"${SIGNING_CERT_SHA1:-C29A5A7D2112F20C7232E7B94E220D9C678F0AC5}")
dist=target/dist
derived=$dist/derived
entitlements=emerald-gui/EmeraldCore/Resources/EmeraldCore.entitlements

step() { printf '\n== %s\n' "$*"; }
stop() { printf '\nSTOPPED at %s\n%s\n' "$current" "$*" >&2; exit 2; }

[[ -z "$(git status --porcelain)" ]] || { current="start"; stop "Commit or stash local changes first: the release is built from HEAD as committed."; }
mkdir -p "$dist"

current="1/5 build"; step "$current (LocalRelease, universal, sandboxed) from $(git rev-parse --short HEAD)"
emerald-gui/Scripts/build_rust.sh --release --universal --app-store > "$dist/build_rust.log" 2>&1 \
  || { tail -20 "$dist/build_rust.log"; stop "Rust build failed; see $dist/build_rust.log"; }
xcodebuild build -project emerald-gui/EmeraldCore.xcodeproj -scheme EmeraldCoreLocalRelease \
  -configuration LocalRelease -destination generic/platform=macOS -derivedDataPath "$derived" \
  CODE_SIGN_IDENTITY=- DEVELOPMENT_TEAM= > "$dist/xcodebuild.log" 2>&1 \
  || { grep -E 'error:' "$dist/xcodebuild.log" | head -20; stop "Xcode build failed; see $dist/xcodebuild.log"; }
app="$derived/Build/Products/LocalRelease/Emerald Core.app"
version=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$app/Contents/Info.plist")
lipo "$app/Contents/MacOS/Emerald Core" -verify_arch arm64 x86_64 || stop "the app is not universal"
emerald-gui/Scripts/verify_app_store_archive.sh --local-release-candidate "$app" > "$dist/verify.log" 2>&1 \
  || { tail -20 "$dist/verify.log"; stop "release build checks failed; see $dist/verify.log"; }
echo "Emerald Core $version built: $app"

current="2/5 signature"; step "$current ($identity)"
# A self-signed certificate is not trusted by the system, so look at every identity, not only valid ones.
security find-identity -p codesigning | grep -qF "\"$identity\"" || stop "No code signing identity \"$identity\" in the keychain.
  Releases are signed with one self-signed certificate that never changes. If it is lost, restore it from a
  keychain backup. Only for a first release: Keychain Access › Certificate Assistant › Create a Certificate…,
  Name \"$identity\", Identity Type \"Self-Signed Root\", Certificate Type \"Code Signing\", then set
  SIGNING_CERT_SHA1 to its SHA-1 fingerprint. Then run scripts/release.sh again."
# The app holds no other code (no frameworks, helpers or extensions), so one signature covers it.
codesign --force --sign "$identity" --options runtime --timestamp=none --entitlements "$entitlements" "$app"
codesign --verify --strict --verbose=2 "$app"
requirement=$(codesign -d -r- "$app" 2>&1 | sed -n 's/^designated => //p')
echo "designated requirement: $requirement"
[[ "$requirement" == *"certificate leaf = H\"$expected_cert\""* ]] || stop "the app is signed with a different certificate than every earlier release ($expected_cert).
  macOS would ask everyone for their folder permissions again. Use the release certificate, or set
  SIGNING_CERT_SHA1 only when you mean to change it for good."
codesign -d --entitlements :- "$app" 2>/dev/null > "$dist/signed-entitlements.plist"
python3 -c 'import plistlib, sys; a, b = (plistlib.load(open(p, "rb")) for p in sys.argv[1:]); sys.exit(a != b)' \
  "$dist/signed-entitlements.plist" "$entitlements" || stop "signed entitlements differ from $entitlements"

current="3/5 DMG"; step "$current"
stage="$dist/dmg"
dmg="$dist/EmeraldCore-$version.dmg"
rm -rf "$stage" "$dmg"
mkdir -p "$stage"
ditto "$app" "$stage/Emerald Core.app"
ln -s /Applications "$stage/Applications"
hdiutil create -volname "Emerald Core $version" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg"
rm -rf "$stage"

current="4/5 checks"; step "$current"
codesign --verify --strict --verbose=2 "$app"
hdiutil verify "$dmg"
# Not notarized: Gatekeeper is expected to reject it until the person chooses "Open Anyway".
echo "Gatekeeper (expected to reject, not notarized): $(spctl --assess --type execute "$app" 2>&1 | tr '\n' ' ')"

current="5/5 SHA-256"; step "$current"
(cd "$dist" && shasum -a 256 "$(basename "$dmg")" | tee "$(basename "$dmg").sha256")
echo "Ready to upload (not uploaded): $dmg and $dmg.sha256"
