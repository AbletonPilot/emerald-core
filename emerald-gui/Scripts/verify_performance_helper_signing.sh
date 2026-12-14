#!/bin/sh
set -eu

helper_path=${1:-}
expected_team=${2:-}

fail() {
    echo "error: Release helper signing contract rejected" >&2
    exit 1
}

[ -n "$helper_path" ] || fail
[ -n "$expected_team" ] || fail
[ -f "$helper_path" ] || fail

details=$(/usr/bin/codesign -d --verbose=4 "$helper_path" 2>&1) || fail
case "$details" in
    *"Signature=adhoc"*) fail ;;
esac

team=$(printf '%s\n' "$details" | /usr/bin/awk -F= '/^TeamIdentifier=/{print $2; exit}')
authority=$(printf '%s\n' "$details" | /usr/bin/awk -F= '/^Authority=/{print $2; exit}')

[ "$team" = "$expected_team" ] || fail
case "$authority" in
    "Developer ID Application:"*) ;;
    *) fail ;;
esac
