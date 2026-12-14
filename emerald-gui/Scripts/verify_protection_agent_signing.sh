#!/bin/sh
set -eu

agent_path=${1:-}
expected_team=${2:-}
target_kind=${3:-agent}

fail() {
    echo "error: Release protection-agent signing contract rejected" >&2
    exit 1
}

[ -n "$agent_path" ] || fail
[ -n "$expected_team" ] || fail
[ -f "$agent_path" ] || fail

/usr/bin/codesign --verify --strict --verbose=2 "$agent_path" >/dev/null 2>&1 || fail
details=$(/usr/bin/codesign -d --verbose=4 "$agent_path" 2>&1) || fail
case "$details" in
    *"Signature=adhoc"*) fail ;;
esac
case "$details" in
    *"flags="*"runtime"*) ;;
    *) fail ;;
esac

identifier=$(printf '%s\n' "$details" | /usr/bin/awk -F= '/^Identifier=/{print $2; exit}')
team=$(printf '%s\n' "$details" | /usr/bin/awk -F= '/^TeamIdentifier=/{print $2; exit}')
authority=$(printf '%s\n' "$details" | /usr/bin/awk -F= '/^Authority=/{print $2; exit}')
entitlements=$(/usr/bin/codesign -d --entitlements :- "$agent_path" 2>/dev/null) || fail
access_group_0=$(printf '%s\n' "$entitlements" | \
    /usr/bin/plutil -extract keychain-access-groups.0 raw -o - - 2>/dev/null) || fail
[ "$team" = "$expected_team" ] || fail
policy_group="$expected_team.com.emeraldcore.protection.shared"
feed_group="$expected_team.com.emeraldcore.protection.feed-checkpoint"
case "$target_kind" in
    agent)
        [ "$identifier" = "com.emeraldcore.protection-agent" ] || fail
        access_group_1=$(printf '%s\n' "$entitlements" | \
            /usr/bin/plutil -extract keychain-access-groups.1 raw -o - - 2>/dev/null) || fail
        case "$access_group_0|$access_group_1" in
            "$policy_group|$feed_group"|"$feed_group|$policy_group") ;;
            *) fail ;;
        esac
        if printf '%s\n' "$entitlements" | \
            /usr/bin/plutil -extract keychain-access-groups.2 raw -o - - >/dev/null 2>&1; then
            fail
        fi
        ;;
    app)
        [ "$identifier" = "com.emeraldcore.app" ] || fail
        [ "$access_group_0" = "$feed_group" ] || fail
        if printf '%s\n' "$entitlements" | \
            /usr/bin/plutil -extract keychain-access-groups.1 raw -o - - >/dev/null 2>&1; then
            fail
        fi
        ;;
    *) fail ;;
esac
case "$authority" in
    "Developer ID Application:"*) ;;
    *) fail ;;
esac
