#!/bin/sh
set -eu

root_dir=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
fixture_dir=$(mktemp -d "${TMPDIR:-/tmp}/emerald-agent-signing.XXXXXX")
trap 'rm -rf "$fixture_dir"' EXIT HUP INT TERM

agent="$fixture_dir/EmeraldProtectionAgent"
: > "$agent"

# Exercise the production verifier unchanged apart from routing its absolute
# codesign invocation to a deterministic fake executable.
sed "s#/usr/bin/codesign#$fixture_dir/codesign#g" \
    "$root_dir/Scripts/verify_protection_agent_signing.sh" > "$fixture_dir/verifier"
chmod +x "$fixture_dir/verifier"

cat > "$fixture_dir/codesign" <<'FAKE'
#!/bin/sh
if [ "${1:-}" = "--verify" ]; then
    exit "${FAKE_VERIFY_EXIT:-0}"
fi
case " $* " in
    *" --entitlements "*)
        printf '%s\n' "${FAKE_CODESIGN_ENTITLEMENTS:-}"
        exit "${FAKE_ENTITLEMENTS_EXIT:-0}"
        ;;
esac
printf '%s\n' "${FAKE_CODESIGN_DETAILS:-}" >&2
FAKE
chmod +x "$fixture_dir/codesign"

runtime_details='Identifier=com.emeraldcore.protection-agent
CodeDirectory v=20500 size=448 flags=0x10000(runtime) hashes=2+7 location=embedded
Signature size=9051
Authority=Developer ID Application: Emerald Core Test (TEAM123456)
TeamIdentifier=TEAM123456'

app_runtime_details='Identifier=com.emeraldcore.app
CodeDirectory v=20500 size=448 flags=0x10000(runtime) hashes=2+7 location=embedded
Signature size=9051
Authority=Developer ID Application: Emerald Core Test (TEAM123456)
TeamIdentifier=TEAM123456'

valid_entitlements='<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>keychain-access-groups</key><array><string>TEAM123456.com.emeraldcore.protection.shared</string><string>TEAM123456.com.emeraldcore.protection.feed-checkpoint</string></array></dict></plist>'

valid_reordered_entitlements='<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>keychain-access-groups</key><array><string>TEAM123456.com.emeraldcore.protection.feed-checkpoint</string><string>TEAM123456.com.emeraldcore.protection.shared</string></array></dict></plist>'

wrong_entitlements='<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>keychain-access-groups</key><array><string>OTHERTEAM00.com.emeraldcore.protection.shared</string><string>TEAM123456.com.emeraldcore.protection.feed-checkpoint</string></array></dict></plist>'

missing_feed_entitlements='<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>keychain-access-groups</key><array><string>TEAM123456.com.emeraldcore.protection.shared</string></array></dict></plist>'

extra_entitlements='<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>keychain-access-groups</key><array><string>TEAM123456.com.emeraldcore.protection.shared</string><string>TEAM123456.com.emeraldcore.protection.feed-checkpoint</string><string>TEAM123456.com.emeraldcore.extra</string></array></dict></plist>'

app_entitlements='<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>keychain-access-groups</key><array><string>TEAM123456.com.emeraldcore.protection.feed-checkpoint</string></array></dict></plist>'

app_extra_entitlements='<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>keychain-access-groups</key><array><string>TEAM123456.com.emeraldcore.protection.feed-checkpoint</string><string>TEAM123456.com.emeraldcore.extra</string></array></dict></plist>'

expect_accept() {
    FAKE_CODESIGN_DETAILS="$1" FAKE_CODESIGN_ENTITLEMENTS="${3:-$valid_entitlements}" \
        FAKE_VERIFY_EXIT="${2:-0}" \
        "$fixture_dir/verifier" "$agent" TEAM123456 "${4:-agent}"
}

expect_reject() {
    if FAKE_CODESIGN_DETAILS="$1" FAKE_CODESIGN_ENTITLEMENTS="${3:-$valid_entitlements}" \
        FAKE_VERIFY_EXIT="${2:-0}" \
        "$fixture_dir/verifier" "$agent" TEAM123456 "${4:-agent}" >/dev/null 2>&1; then
        echo "expected signing contract rejection" >&2
        exit 1
    fi
}

expect_accept "$runtime_details"
expect_accept "$runtime_details" 0 "$valid_reordered_entitlements"
expect_reject "$(printf '%s\n' "$runtime_details" | sed 's/flags=0x10000(runtime)/flags=0x0(none)/')"
expect_reject "$(printf '%s\n' "$runtime_details" | sed 's/Signature size=9051/Signature=adhoc/')"
expect_reject "$(printf '%s\n' "$runtime_details" | sed 's/TeamIdentifier=TEAM123456/TeamIdentifier=OTHERTEAM00/')"
expect_reject "$(printf '%s\n' "$runtime_details" | sed 's/com.emeraldcore.protection-agent/com.attacker.agent/')"
expect_reject "$(printf '%s\n' "$runtime_details" | sed 's/Developer ID Application:/Apple Development:/')"
expect_reject "$runtime_details" 1

if FAKE_CODESIGN_DETAILS="$runtime_details" \
    FAKE_CODESIGN_ENTITLEMENTS="$wrong_entitlements" \
    "$fixture_dir/verifier" "$agent" TEAM123456 >/dev/null 2>&1; then
    echo "expected wrong Keychain access-group rejection" >&2
    exit 1
fi

expect_reject "$runtime_details" 0 "$missing_feed_entitlements"
expect_reject "$runtime_details" 0 "$extra_entitlements"
expect_accept "$app_runtime_details" 0 "$app_entitlements" app
expect_reject "$app_runtime_details" 0 "$valid_entitlements" app
expect_reject "$app_runtime_details" 0 "$app_extra_entitlements" app
expect_reject "$app_runtime_details" 0 "$missing_feed_entitlements" app
expect_reject "$runtime_details" 0 "$app_entitlements" agent
expect_reject "$(printf '%s\n' "$app_runtime_details" | sed 's/TeamIdentifier=TEAM123456/TeamIdentifier=OTHERTEAM00/')" 0 "$app_entitlements" app

if FAKE_CODESIGN_DETAILS="$runtime_details" FAKE_CODESIGN_ENTITLEMENTS="" \
    "$fixture_dir/verifier" "$agent" TEAM123456 >/dev/null 2>&1; then
    echo "expected missing Keychain access-group rejection" >&2
    exit 1
fi

if FAKE_CODESIGN_DETAILS="$runtime_details" "$fixture_dir/verifier" "$agent" "" >/dev/null 2>&1; then
    echo "expected empty-team rejection" >&2
    exit 1
fi

app_source="$root_dir/EmeraldCore/Resources/EmeraldCore.entitlements"
agent_source="$root_dir/EmeraldProtectionAgent/EmeraldProtectionAgent.entitlements"
app_group=$(/usr/bin/plutil -extract keychain-access-groups.0 raw -o - "$app_source")
[ "$app_group" = '$(AppIdentifierPrefix)com.emeraldcore.protection.feed-checkpoint' ]
if /usr/bin/plutil -extract keychain-access-groups.1 raw -o - "$app_source" >/dev/null 2>&1; then
    echo "expected one app Keychain access group" >&2
    exit 1
fi
agent_group_0=$(/usr/bin/plutil -extract keychain-access-groups.0 raw -o - "$agent_source")
agent_group_1=$(/usr/bin/plutil -extract keychain-access-groups.1 raw -o - "$agent_source")
case "$agent_group_0|$agent_group_1" in
    '$(AppIdentifierPrefix)com.emeraldcore.protection.shared|$(AppIdentifierPrefix)com.emeraldcore.protection.feed-checkpoint'|'$(AppIdentifierPrefix)com.emeraldcore.protection.feed-checkpoint|$(AppIdentifierPrefix)com.emeraldcore.protection.shared') ;;
    *) echo "unexpected agent Keychain access groups" >&2; exit 1 ;;
esac
if /usr/bin/plutil -extract keychain-access-groups.2 raw -o - "$agent_source" >/dev/null 2>&1; then
    echo "expected two agent Keychain access groups" >&2
    exit 1
fi
if /usr/bin/awk '/EmeraldPerformanceHelper:/{in_helper=1; next} in_helper && /^[[:space:]]{2}[A-Za-z].*:/{exit} in_helper && /CODE_SIGN_ENTITLEMENTS/{found=1} END{exit found ? 0 : 1}' "$root_dir/project.yml"; then
    echo "performance helper must not have malware Keychain entitlements" >&2
    exit 1
fi
[ "$(/usr/bin/grep -Fc 'CODE_SIGN_ENTITLEMENTS: EmeraldCore/Resources/EmeraldCore.entitlements' "$root_dir/project.yml")" -eq 1 ]
[ "$(/usr/bin/grep -Fc 'CODE_SIGN_ENTITLEMENTS: EmeraldProtectionAgent/EmeraldProtectionAgent.entitlements' "$root_dir/project.yml")" -eq 1 ]

echo "protection-agent signing verifier contract: ok"
