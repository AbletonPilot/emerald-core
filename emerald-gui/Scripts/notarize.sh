#!/bin/bash
# ============================================================================
# Emerald Core — Notarization Script
# ============================================================================
# Usage:
#   ./Scripts/notarize.sh <path-to-app-bundle>
#
# Prerequisites:
#   - Xcode CLI tools installed
#   - Developer ID Application certificate in keychain
#   - Notarytool credentials stored:
#     xcrun notarytool store-credentials "notary" \
#       --apple-id "YOUR_APPLE_ID" \
#       --team-id "YOUR_TEAM_ID" \
#       --password "APP_SPECIFIC_PASSWORD"
#
# Environment variables (override defaults):
#   SIGNING_IDENTITY  — Developer ID Application identity
#   ENTITLEMENTS      — Path to entitlements file
#   NOTARY_PROFILE    — Keychain profile name for notarytool
# ============================================================================

set -euo pipefail

# ─── Configuration ──────────────────────────────────────────────────────────

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
GUI_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

SIGNING_IDENTITY="${SIGNING_IDENTITY:-Developer ID Application: Emerald Core Team}"
ENTITLEMENTS="${ENTITLEMENTS:-$GUI_ROOT/EmeraldCore/Resources/EmeraldCore.entitlements}"
NOTARY_PROFILE="${NOTARY_PROFILE:-notary}"

# ─── Arguments ──────────────────────────────────────────────────────────────

if [[ $# -lt 1 ]]; then
    echo "Usage: $0 <path-to-app-bundle>"
    echo ""
    echo "Example:"
    echo "  $0 build/Release/Emerald\\ Core.app"
    exit 1
fi

APP="$1"

if [[ ! -d "$APP" ]]; then
    echo "Error: App bundle not found: $APP"
    exit 1
fi

if [[ ! -f "$ENTITLEMENTS" ]]; then
    echo "Error: Entitlements file not found: $ENTITLEMENTS"
    exit 1
fi

APP_NAME="$(basename "$APP" .app)"
APP_ZIP="${APP}.zip"

echo "╔══════════════════════════════════════════════════════════════╗"
echo "║  Emerald Core — Notarization Pipeline                       ║"
echo "║  App: $APP_NAME                                              "
echo "╚══════════════════════════════════════════════════════════════╝"
echo ""

# ─── Step 1: Code Sign ─────────────────────────────────────────────────────

echo "[1/4] Signing app bundle..."
codesign --deep --force --verify --verbose \
    --sign "$SIGNING_IDENTITY" \
    --options runtime \
    --timestamp \
    --entitlements "$ENTITLEMENTS" \
    "$APP"

# Verify signature
echo ""
echo "   Verifying signature..."
if ! codesign --verify --deep --strict --verbose=2 "$APP" 2>&1; then
    echo "Error: Code signature verification failed."
    exit 1
fi
echo "   OK: Signature valid"
echo ""

# ─── Step 2: Create ZIP for submission ─────────────────────────────────────

echo "[2/4] Creating submission archive..."
rm -f "$APP_ZIP"
ditto -c -k --keepParent "$APP" "$APP_ZIP"

if [[ ! -f "$APP_ZIP" ]]; then
    echo "Error: Failed to create ZIP archive."
    exit 1
fi
echo "   OK: $(du -h "$APP_ZIP" | cut -f1) archive created"
echo ""

# ─── Step 3: Submit for notarization ───────────────────────────────────────

echo "[3/4] Submitting to Apple notarization service..."
echo "   This may take several minutes..."
echo ""

if ! xcrun notarytool submit "$APP_ZIP" \
    --keychain-profile "$NOTARY_PROFILE" \
    --wait; then
    echo ""
    echo "Error: Notarization failed."
    echo "  Check submission log with:"
    echo "    xcrun notarytool log <submission-id> --keychain-profile $NOTARY_PROFILE"
    echo ""
    echo "  Common issues:"
    echo "    - Hardened Runtime not enabled"
    echo "    - Missing entitlements"
    echo "    - Unsigned nested code (frameworks, dylibs)"
    echo "    - Invalid Developer ID certificate"
    rm -f "$APP_ZIP"
    exit 1
fi

echo "   OK: Notarization accepted"
echo ""

# ─── Step 4: Staple the ticket ─────────────────────────────────────────────

echo "[4/4] Stapling notarization ticket..."
if ! xcrun stapler staple "$APP"; then
    echo "Error: Stapling failed."
    echo "  The app is notarized but the ticket couldn't be attached."
    echo "  Users with internet access will still pass Gatekeeper."
    rm -f "$APP_ZIP"
    exit 1
fi

# Final verification
echo ""
echo "   Verifying stapled ticket..."
xcrun stapler validate "$APP"
echo "   OK: Ticket stapled"

# ─── Cleanup & Summary ─────────────────────────────────────────────────────

rm -f "$APP_ZIP"

echo ""
echo "╔══════════════════════════════════════════════════════════════╗"
echo "║  OK: Notarization complete                                   ║"
echo "║  App is signed, notarized, and stapled.                      ║"
echo "║  Ready for distribution.                                     ║"
echo "╚══════════════════════════════════════════════════════════════╝"
echo ""
echo "SHA-256: $(shasum -a 256 "$APP/Contents/MacOS/$APP_NAME" 2>/dev/null | awk '{print $1}' || echo 'N/A')"
