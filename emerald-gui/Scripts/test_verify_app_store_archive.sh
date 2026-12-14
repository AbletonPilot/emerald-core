#!/bin/sh
set -eu

root_dir=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
verifier="$root_dir/Scripts/verify_app_store_archive.sh"
fixture_dir=$(mktemp -d "${TMPDIR:-/tmp}/emerald-app-store-archive.XXXXXX")
trap 'rm -rf "$fixture_dir"' EXIT HUP INT TERM

fail() {
    echo "archive verifier fixture failed" >&2
    exit 1
}

make_entitlements() {
    output=$1
    /usr/bin/plutil -create xml1 "$output"
    /usr/libexec/PlistBuddy -c 'Add :com.apple.security.app-sandbox bool true' "$output"
    /usr/libexec/PlistBuddy -c 'Add :com.apple.security.files.bookmarks.app-scope bool true' "$output"
    /usr/libexec/PlistBuddy -c 'Add :com.apple.security.files.user-selected.read-write bool true' "$output"
    /usr/libexec/PlistBuddy -c 'Add :com.apple.security.network.client bool true' "$output"
}

sign_fixture() {
    app=$1
    entitlements=$2
    /usr/bin/codesign --force --deep --sign - --entitlements "$entitlements" "$app" >/dev/null 2>&1
}

make_app() {
    app=$1
    entitlements=$2
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    /bin/cp /usr/bin/true "$app/Contents/MacOS/EmeraldFixture"
    /bin/chmod 755 "$app/Contents/MacOS/EmeraldFixture"

    info="$app/Contents/Info.plist"
    /usr/bin/plutil -create xml1 "$info"
    /usr/libexec/PlistBuddy -c 'Add :CFBundleIdentifier string com.emeraldcore.fixture' "$info"
    /usr/libexec/PlistBuddy -c 'Add :CFBundleExecutable string EmeraldFixture' "$info"
    /usr/libexec/PlistBuddy -c 'Add :CFBundlePackageType string APPL' "$info"

    make_entitlements "$entitlements"
    sign_fixture "$app" "$entitlements"
}

expect_accept() {
    "$verifier" "$1" >/dev/null 2>&1 || fail
}

expect_reject() {
    if "$verifier" "$1" >/dev/null 2>&1; then
        fail
    fi
}

[ -x "$verifier" ] || fail

valid_app="$fixture_dir/Valid.app"
valid_entitlements="$fixture_dir/valid.entitlements"
make_app "$valid_app" "$valid_entitlements"
expect_accept "$valid_app"

# Local acceptance is explicitly opt-in and never passes the shipping gate.
local_app="$fixture_dir/LocalCandidate.app"
local_entitlements="$fixture_dir/local.entitlements"
make_app "$local_app" "$local_entitlements"
/usr/libexec/PlistBuddy -c 'Add :EmeraldBuildProfile string local-release-candidate' "$local_app/Contents/Info.plist"
sign_fixture "$local_app" "$local_entitlements"
expect_reject "$local_app"
"$verifier" --local-release-candidate "$local_app" >/dev/null 2>&1 || fail
if "$verifier" --local-release-candidate "$valid_app" >/dev/null 2>&1; then fail; fi

archive="$fixture_dir/Valid.xcarchive"
mkdir -p "$archive/Products/Applications"
/usr/bin/plutil -create xml1 "$archive/Info.plist"
/usr/libexec/PlistBuddy -c 'Add :ArchiveVersion integer 2' "$archive/Info.plist"
/bin/cp -R "$valid_app" "$archive/Products/Applications/Valid.app"
expect_accept "$archive"

missing_sandbox_app="$fixture_dir/MissingSandbox.app"
missing_sandbox_entitlements="$fixture_dir/missing-sandbox.entitlements"
make_app "$missing_sandbox_app" "$missing_sandbox_entitlements"
/usr/libexec/PlistBuddy -c 'Delete :com.apple.security.app-sandbox' "$missing_sandbox_entitlements"
sign_fixture "$missing_sandbox_app" "$missing_sandbox_entitlements"
expect_reject "$missing_sandbox_app"

missing_bookmark_app="$fixture_dir/MissingBookmark.app"
missing_bookmark_entitlements="$fixture_dir/missing-bookmark.entitlements"
make_app "$missing_bookmark_app" "$missing_bookmark_entitlements"
/usr/libexec/PlistBuddy -c 'Delete :com.apple.security.files.bookmarks.app-scope' "$missing_bookmark_entitlements"
sign_fixture "$missing_bookmark_app" "$missing_bookmark_entitlements"
expect_reject "$missing_bookmark_app"

missing_network_app="$fixture_dir/MissingNetworkClient.app"
missing_network_entitlements="$fixture_dir/missing-network-client.entitlements"
make_app "$missing_network_app" "$missing_network_entitlements"
/usr/libexec/PlistBuddy -c 'Delete :com.apple.security.network.client' "$missing_network_entitlements"
sign_fixture "$missing_network_app" "$missing_network_entitlements"
expect_reject "$missing_network_app"

for forbidden_entitlement in \
    keychain-access-groups \
    com.apple.security.network.server \
    com.apple.security.automation.apple-events \
    com.apple.security.temporary-exception.files.absolute-path.read-write
do
    safe_name=$(printf '%s' "$forbidden_entitlement" | /usr/bin/tr '.-' '__')
    app="$fixture_dir/Entitlement-$safe_name.app"
    entitlements="$fixture_dir/entitlement-$safe_name.plist"
    make_app "$app" "$entitlements"
    case "$forbidden_entitlement" in
        keychain-access-groups|com.apple.security.temporary-exception.*)
            /usr/libexec/PlistBuddy -c "Add :$forbidden_entitlement array" "$entitlements"
            /usr/libexec/PlistBuddy -c "Add :$forbidden_entitlement:0 string forbidden" "$entitlements"
            ;;
        *)
            /usr/libexec/PlistBuddy -c "Add :$forbidden_entitlement bool true" "$entitlements"
            ;;
    esac
    sign_fixture "$app" "$entitlements"
    expect_reject "$app"
done

for forbidden_dir in LaunchServices LaunchDaemons LaunchAgents
do
    app="$fixture_dir/$forbidden_dir.app"
    entitlements="$fixture_dir/$forbidden_dir.entitlements"
    make_app "$app" "$entitlements"
    mkdir -p "$app/Contents/Library/$forbidden_dir"
    /bin/cp /usr/bin/true "$app/Contents/Library/$forbidden_dir/ForbiddenHelper"
    /bin/chmod 755 "$app/Contents/Library/$forbidden_dir/ForbiddenHelper"
    sign_fixture "$app" "$entitlements"
    expect_reject "$app"
done

sparkle_app="$fixture_dir/Sparkle.app"
sparkle_entitlements="$fixture_dir/sparkle.entitlements"
make_app "$sparkle_app" "$sparkle_entitlements"
/usr/libexec/PlistBuddy -c 'Add :SUPublicEDKey string forbidden' "$sparkle_app/Contents/Info.plist"
sign_fixture "$sparkle_app" "$sparkle_entitlements"
expect_reject "$sparkle_app"

selector_app="$fixture_dir/Selector.app"
selector_entitlements="$fixture_dir/selector.entitlements"
make_app "$selector_app" "$selector_entitlements"
/usr/bin/clang -x c -o "$selector_app/Contents/MacOS/EmeraldFixture" - <<'SOURCE'
__attribute__((used)) static const char forbidden_selector[] = "toggleStartupItem";
int main(void) { return forbidden_selector[0] == 0; }
SOURCE
sign_fixture "$selector_app" "$selector_entitlements"
expect_reject "$selector_app"

marker_index=0
for forbidden_marker in \
    /usr/sbin/purge \
    /usr/bin/dscacheutil \
    /usr/bin/killall \
    mDNSResponder \
    SMJobBless \
    com.emeraldcore.performance-helper \
    executePerformanceTask \
    updateSingleApp \
    emerald-core.com/api/version.json \
    emerald-core.com/pricing \
    activateLicense \
    validateLicenseOnline \
    license.emeraldcore.app
do
    marker_index=$((marker_index + 1))
    marker_app="$fixture_dir/ForbiddenMarker-$marker_index.app"
    marker_entitlements="$fixture_dir/forbidden-marker-$marker_index.entitlements"
    make_app "$marker_app" "$marker_entitlements"
    /usr/bin/clang -x c -o "$marker_app/Contents/MacOS/EmeraldFixture" - <<SOURCE
__attribute__((used)) static const char forbidden_marker[] = "$forbidden_marker";
int main(void) { return forbidden_marker[0] == 0; }
SOURCE
    sign_fixture "$marker_app" "$marker_entitlements"
    expect_reject "$marker_app"
done

symlink_app="$fixture_dir/Symlink.app"
/bin/ln -s "$valid_app" "$symlink_app"
expect_reject "$symlink_app"

# Production uses an absolute codesign path. Replace only that executable in a
# private verifier copy so the Developer ID authority branch is deterministic.
fake_verifier="$fixture_dir/verifier-with-fake-codesign"
/usr/bin/sed "s#/usr/bin/codesign#$fixture_dir/codesign#g" "$verifier" > "$fake_verifier"
/bin/chmod 755 "$fake_verifier"
cat > "$fixture_dir/codesign" <<'FAKE'
#!/bin/sh
case " $* " in
    *" -d --verbose=4 "*)
        echo 'Identifier=com.emeraldcore.fixture' >&2
        echo 'Authority=Developer ID Application: Fixture (TEAM123456)' >&2
        echo 'TeamIdentifier=TEAM123456' >&2
        exit 0
        ;;
esac
exec /usr/bin/codesign "$@"
FAKE
/bin/chmod 755 "$fixture_dir/codesign"
if "$fake_verifier" "$valid_app" >/dev/null 2>&1; then
    fail
fi

echo "App Store archive verifier contract: ok"
