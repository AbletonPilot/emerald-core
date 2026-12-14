#!/bin/sh
set -eu

reject() {
    category=${1:-invalid-artifact}
    echo "error: App Store artifact rejected ($category)" >&2
    exit 1
}

local_candidate=false
if [ "$#" -eq 2 ] && [ "$1" = --local-release-candidate ]; then
    local_candidate=true
    shift
fi
[ "$#" -eq 1 ] || reject usage
input=$1
[ -e "$input" ] || reject missing-artifact
[ ! -L "$input" ] || reject symlink-artifact

parent=$(CDPATH= cd -- "$(dirname "$input")" 2>/dev/null && pwd -P) || reject invalid-artifact
name=$(basename "$input")
artifact="$parent/$name"

case "$artifact" in
    *.app)
        app="$artifact"
        ;;
    *.xcarchive)
        archive_info="$artifact/Info.plist"
        [ -f "$archive_info" ] && [ ! -L "$archive_info" ] || reject archive-plist
        /usr/bin/plutil -lint "$archive_info" >/dev/null 2>&1 || reject archive-plist
        applications="$artifact/Products/Applications"
        [ -d "$applications" ] && [ ! -L "$applications" ] || reject archive-inventory
        apps=$(/usr/bin/find -P "$applications" -mindepth 1 -maxdepth 1 -type d -name '*.app' -print 2>/dev/null) || reject archive-inventory
        app_count=$(printf '%s\n' "$apps" | /usr/bin/awk 'NF { count += 1 } END { print count + 0 }')
        [ "$app_count" -eq 1 ] || reject archive-inventory
        app=$apps
        [ ! -L "$app" ] || reject symlink-artifact
        ;;
    *)
        reject artifact-type
        ;;
esac

[ -d "$app" ] || reject app-bundle
[ ! -L "$app/Contents" ] || reject symlink-bundle
info="$app/Contents/Info.plist"
[ -f "$info" ] && [ ! -L "$info" ] || reject app-plist
/usr/bin/plutil -lint "$info" >/dev/null 2>&1 || reject app-plist
profile=$(/usr/bin/plutil -extract EmeraldBuildProfile raw -o - "$info" 2>/dev/null || true)
if [ "$local_candidate" = true ]; then
    [ "$profile" = local-release-candidate ] || reject local-candidate-profile
else
    [ "$profile" != local-release-candidate ] || reject local-candidate-not-shipping
fi

executable_name=$(/usr/bin/plutil -extract CFBundleExecutable raw -o - "$info" 2>/dev/null) || reject app-plist
case "$executable_name" in
    ''|*/*|.|..) reject app-executable ;;
esac
main_executable="$app/Contents/MacOS/$executable_name"
[ -f "$main_executable" ] && [ ! -L "$main_executable" ] && [ -x "$main_executable" ] || reject app-executable

temporary=$(mktemp -d "${TMPDIR:-/tmp}/emerald-app-store-verifier.XXXXXX") || reject verifier-state
trap 'rm -rf "$temporary"' EXIT HUP INT TERM
entitlements="$temporary/entitlements.plist"

/usr/bin/codesign --verify --strict --verbose=2 "$app" >/dev/null 2>&1 || reject code-signature
/usr/bin/codesign -d --entitlements :- "$app" > "$entitlements" 2>/dev/null || reject entitlements
/usr/bin/plutil -lint "$entitlements" >/dev/null 2>&1 || reject entitlements

sandbox=$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.app-sandbox' "$entitlements" 2>/dev/null) || reject sandbox-entitlement
user_selected=$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.files.user-selected.read-write' "$entitlements" 2>/dev/null) || reject user-selected-entitlement
app_bookmarks=$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.files.bookmarks.app-scope' "$entitlements" 2>/dev/null) || reject bookmark-entitlement
# Project Security's consented OSV.dev lookup (approved 2026-11-06); no other network entitlement.
network_client=$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.network.client' "$entitlements" 2>/dev/null) || reject network-client-entitlement
[ "$sandbox" = true ] || reject sandbox-entitlement
[ "$user_selected" = true ] || reject user-selected-entitlement
[ "$app_bookmarks" = true ] || reject bookmark-entitlement
[ "$network_client" = true ] || reject network-client-entitlement

has_entitlement() {
    /usr/libexec/PlistBuddy -c "Print :$1" "$entitlements" >/dev/null 2>&1
}

for forbidden_entitlement in \
    keychain-access-groups \
    com.apple.security.network.server \
    com.apple.security.automation.apple-events \
    com.apple.security.files.all \
    com.apple.security.files.downloads.read-write \
    com.apple.security.device.camera \
    com.apple.security.device.microphone
do
    if has_entitlement "$forbidden_entitlement"; then
        reject excess-entitlement
    fi
done

if /usr/bin/plutil -p "$entitlements" | /usr/bin/grep -Fq 'com.apple.security.temporary-exception.'; then
    reject temporary-exception
fi
if has_entitlement com.apple.security.get-task-allow; then
    get_task_allow=$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.get-task-allow' "$entitlements" 2>/dev/null) || reject excess-entitlement
    [ "$get_task_allow" = false ] || reject debug-entitlement
fi

signature_details=$(/usr/bin/codesign -d --verbose=4 "$app" 2>&1) || reject code-signature
if [ "$local_candidate" = true ]; then
    case "$signature_details" in
        *'Signature=adhoc'*) ;;
        *) reject local-candidate-signature ;;
    esac
fi
case "$signature_details" in
    *'Authority=Developer ID Application:'*) reject distribution-authority ;;
    *'Signature=adhoc'*) ;;
    *'Authority=Apple Distribution:'*) ;;
    *'Authority=3rd Party Mac Developer Application:'*) ;;
    *) reject distribution-authority ;;
esac

for forbidden_key in \
    SUPublicEDKey \
    SUFeedURL \
    SUEnableAutomaticChecks \
    SMPrivilegedExecutables
do
    if /usr/libexec/PlistBuddy -c "Print :$forbidden_key" "$info" >/dev/null 2>&1; then
        reject direct-distribution-plist
    fi
done

for forbidden_path in \
    Contents/Library/LaunchServices \
    Contents/Library/LaunchDaemons \
    Contents/Library/LaunchAgents \
    Contents/XPCServices \
    Contents/Helpers
do
    if [ -e "$app/$forbidden_path" ] || [ -L "$app/$forbidden_path" ]; then
        reject embedded-helper
    fi
done

if /usr/bin/find -P "$app" -type f \( -name '*EmeraldPerformanceHelper*' -o -name '*EmeraldProtectionAgent*' \) -print -quit 2>/dev/null | /usr/bin/grep -q .; then
    reject embedded-helper
fi

extra_executable=$(/usr/bin/find -P "$app/Contents" -type f -perm -111 ! -path "$main_executable" -print -quit 2>/dev/null) || reject executable-inventory
[ -z "$extra_executable" ] || reject executable-inventory

for forbidden_executable_marker in \
    /usr/sbin/purge /usr/bin/purge \
    /usr/bin/dscacheutil dscacheutil \
    /usr/bin/killall \
    mDNSResponder \
    SMJobBless AuthorizationExecuteWithPrivileges \
    com.emeraldcore.performance-helper com.emeraldcore.protection-agent \
    executePerformanceTask execute_performance_task \
    startRealtimeProtection start_realtime_protection \
    stopRealtimeProtection stop_realtime_protection \
    shredFiles shred_files \
    scanAppReset scan_app_reset \
    thinUniversalBinaries thin_universal_binaries \
    deactivateSystemExtension deactivate_system_extension \
    updateSingleApp update_single_app \
    updateSingleAppWithOptions update_single_app_with_options \
    updateAllApps update_all_apps \
    updateAllAppsCancellable update_all_apps_cancellable \
    executeApprovedUpdate execute_approved_update \
    downloadApprovedPackage download_approved_package \
    emerald-core.com/api/version.json \
    emerald-core.com/pricing \
    getLicenseInfo get_license_info \
    activateLicense activate_license \
    activateLicenseWithKey activate_license_with_key \
    deactivateLicense deactivate_license \
    isLicensed is_licensed \
    validateLicenseOnline validate_license_online \
    license.emeraldcore.app \
    toggleStartupItem toggle_startup_item
do
    if /usr/bin/strings "$main_executable" | /usr/bin/grep -Fq "$forbidden_executable_marker"; then
        reject forbidden-api
    fi
done

echo "App Store artifact verification: ok"
