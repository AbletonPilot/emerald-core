#!/bin/bash
# ============================================================================
# Emerald Core — UI test sets
# ============================================================================
# Usage (from the repository root):
#   emerald-gui/Scripts/run_ui_tests.sh quick|full <derived-data> <result-bundle>
#
#   quick  Korean and English: the changed screens (the four *MinimumChanged layout gates,
#          with review screenshots) and the safety core: Return never runs a cleanup,
#          Escape cancels, nothing is chosen at first. Under 30 minutes; for everyday changes.
#   full   Every UI test, all 7 languages. About 2 hours; once before submission.
#
# Build first, into derived data outside ~/Documents (a runner there triggers a TCC prompt):
#   xcodebuild build-for-testing -project emerald-gui/EmeraldCore.xcodeproj \
#     -scheme EmeraldCoreUITests -destination 'platform=macOS,arch=arm64' -derivedDataPath <derived-data>
# The real-system tests skip on their own; never set EMERALD_ALLOW_REAL_* here (CLAUDE.md §5).
# ============================================================================

set -euo pipefail

if [[ $# -ne 3 || ( "$1" != quick && "$1" != full ) ]]; then
    echo "usage: $0 quick|full <derived-data> <result-bundle>" >&2
    exit 2
fi
SET=$1 DERIVED=$2 RESULT=$3

# XCUITest types through the current input source: a Korean one turns typed text into Hangul and
# the search and rename tests fail for no reason of their own. Stop before anything launches.
INPUT_SOURCE=$(swift -e 'import Carbon
let source = TISCopyCurrentKeyboardInputSource().takeRetainedValue()
let id = Unmanaged<CFString>.fromOpaque(TISGetInputSourceProperty(source, kTISPropertyInputSourceID)).takeUnretainedValue()
print(id)' 2>/dev/null || echo unknown)
case "$INPUT_SOURCE" in
    *Korean*|*korean*)
        echo "The input source is Korean ($INPUT_SOURCE). Switch to ABC (or U.S.) in the menu bar, then run again." >&2
        exit 3 ;;
esac
echo "input source: $INPUT_SOURCE"

G=EmeraldCoreUITests
QUICK=(
    "$G/LayoutQualityMatrixUITests/testKoreanLightMinimumChanged"
    "$G/LayoutQualityMatrixUITests/testKoreanDarkMinimumChanged"
    "$G/LayoutQualityMatrixUITests/testEnglishLightMinimumChanged"
    "$G/LayoutQualityMatrixUITests/testEnglishDarkMinimumChanged"
    "$G/AiWorkspaceSetupUITests"
    "$G/AiWorkspaceResultsUITests"
    "$G/DevProjectsFixtureUITests"
    "$G/OverviewScanHandoffUITests"
    "$G/SystemJunkFlowUITests"
    "$G/ProjectSecurityConsentUITests"
    "$G/EmeraldCoreLaunchTests/testHomeFolderRemovalAsksFirstAndReturnKeepsIt"
    "$G/CleanupResultMatrixUITests/testKoreanLight"
    "$G/CleanupResultMatrixUITests/testKoreanDark"
    "$G/CleanupResultMatrixUITests/testEnglishLight"
    "$G/CleanupResultMatrixUITests/testEnglishDark"
    "$G/ScreenTourUITests/testKeyboardOnlyPathsDark"
)

ONLY=()
if [[ $SET == quick ]]; then
    for test in "${QUICK[@]}"; do ONLY+=("-only-testing:$test"); done
fi

# A sleeping or locked screen ends UI automation, so the Mac stays awake for the run.
exec caffeinate -dimsu xcodebuild test-without-building \
    -project emerald-gui/EmeraldCore.xcodeproj -scheme EmeraldCoreUITests \
    -destination 'platform=macOS,arch=arm64' -derivedDataPath "$DERIVED" \
    -resultBundlePath "$RESULT" ${ONLY[@]+"${ONLY[@]}"}
