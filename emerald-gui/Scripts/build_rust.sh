#!/bin/bash
# ============================================================================
# Emerald Core — Rust Build & Binding Generation Script
# ============================================================================
# Usage:
#   ./Scripts/build_rust.sh [--release|--debug] [--arm64|--x86_64|--universal]
#                           [--app-store|--direct-distribution]
#
# This script:
#   1. Builds the Rust engine (libemerald_core.a) for specified architectures
#   2. Creates a universal (fat) library if --universal
#   3. Regenerates UniFFI Swift bindings
#   4. Copies artifacts into the SPM package (Packages/EmeraldRustFFI/)
# ============================================================================

set -euo pipefail

# ─── Cleanup Trap ──────────────────────────────────────────────────────────

cleanup() {
    local exit_code=$?
    if [[ $exit_code -ne 0 ]]; then
        echo ""
        echo "╔══════════════════════════════════════════════════════════════╗"
        echo "║  ❌ Build FAILED (exit code $exit_code)                           ║"
        echo "╚══════════════════════════════════════════════════════════════╝"
        # Clean up partial universal output to prevent stale artifacts
        if [[ -d "$RUST_ROOT/target/universal-apple-darwin/${PROFILE_DIR:-release}" ]]; then
            rm -f "$RUST_ROOT/target/universal-apple-darwin/${PROFILE_DIR:-release}/libemerald_core.a"
            echo "   Cleaned partial universal artifact."
        fi
    fi
}
trap cleanup EXIT

# ─── Configuration ──────────────────────────────────────────────────────────

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
GUI_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
RUST_ROOT="$(cd "$GUI_ROOT/.." && pwd)"
SPM_PKG="$GUI_ROOT/Packages/EmeraldRustFFI"
VERIFY_DEPLOYMENT_TARGET="$SCRIPT_DIR/verify_macos_deployment_target.sh"

# Cargo builds invoke C and assembly toolchains for dependencies such as
# SQLite and ring. Without an explicit floor those objects inherit the host
# SDK version, which can silently make the app incompatible with macOS 14.
readonly EMERALD_MACOS_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
export MACOSX_DEPLOYMENT_TARGET="$EMERALD_MACOS_DEPLOYMENT_TARGET"

PROFILE="release"
ARCH="universal"
DISTRIBUTION="app-store"

# The committed Swift bindings are SwiftFormat's output. One pinned version formats them on every
# host (CI downloads the same one); another version, or none, would write a different file.
readonly SWIFTFORMAT_VERSION="0.64.8"
SWIFTFORMAT="${SWIFTFORMAT:-$(command -v swiftformat || true)}"

# ─── Argument Parsing ───────────────────────────────────────────────────────

while [[ $# -gt 0 ]]; do
    case $1 in
        --release)  PROFILE="release"; shift ;;
        --debug)    PROFILE="dev"; shift ;;
        --arm64)    ARCH="arm64"; shift ;;
        --x86_64)   ARCH="x86_64"; shift ;;
        --universal) ARCH="universal"; shift ;;
        --app-store) DISTRIBUTION="app-store"; shift ;;
        --direct-distribution) DISTRIBUTION="direct-distribution"; shift ;;
        -h|--help)
            echo "Usage: $0 [--release|--debug] [--arm64|--x86_64|--universal] [--app-store|--direct-distribution]"
            exit 0
            ;;
        *)
            echo "Error: Unknown option: $1"
            echo "Run '$0 --help' for usage."
            exit 1
            ;;
    esac
done

PROFILE_DIR="release"
CARGO_PROFILE_FLAG="--release"
if [[ "$PROFILE" == "dev" ]]; then
    PROFILE_DIR="debug"
    CARGO_PROFILE_FLAG=""
fi

if [[ "$DISTRIBUTION" == "app-store" ]]; then
    CARGO_FEATURE_FLAGS=(--no-default-features --features app-store)
else
    CARGO_FEATURE_FLAGS=(--no-default-features --features direct-distribution)
fi

if [[ -z "$SWIFTFORMAT" || "$("$SWIFTFORMAT" --version 2>/dev/null)" != "$SWIFTFORMAT_VERSION" ]]; then
    echo "Error: SwiftFormat $SWIFTFORMAT_VERSION formats the Swift bindings; found: ${SWIFTFORMAT:-none}"
    echo "  Download swiftformat.zip from https://github.com/nicklockwood/SwiftFormat/releases/tag/$SWIFTFORMAT_VERSION"
    echo "  and set SWIFTFORMAT=/path/to/swiftformat (or put that version first on PATH)."
    exit 1
fi

echo "╔══════════════════════════════════════════════════════════════╗"
echo "║  Emerald Core — Rust Build Pipeline                         ║"
echo "║  Profile: $PROFILE | Architecture: $ARCH | Distribution: $DISTRIBUTION"
echo "╚══════════════════════════════════════════════════════════════╝"
echo ""

# ─── Step 1: Build Rust Static Library ──────────────────────────────────────

build_target() {
    local target=$1
    echo "[1/4] Building for $target ($PROFILE)..."
    if ! (cd "$RUST_ROOT" && cargo build $CARGO_PROFILE_FLAG "${CARGO_FEATURE_FLAGS[@]}" --lib --target "$target"); then
        echo "Error: cargo build failed for target '$target'."
        echo "  Check Cargo.toml dependencies and Rust toolchain installation."
        echo "  Ensure target is installed: rustup target add $target"
        exit 1
    fi

    # Verify the static library was produced
    local lib_path="$RUST_ROOT/target/$target/$PROFILE_DIR/libemerald_core.a"
    if [[ ! -f "$lib_path" ]]; then
        echo "Error: Expected static library not found at:"
        echo "  $lib_path"
        echo "  Ensure Cargo.toml includes crate-type = [\"staticlib\"]."
        exit 1
    fi
    "$VERIFY_DEPLOYMENT_TARGET" "$lib_path" "$EMERALD_MACOS_DEPLOYMENT_TARGET"
    echo "   OK: $target build complete"
}

case $ARCH in
    arm64)
        build_target "aarch64-apple-darwin"
        STATIC_LIB="$RUST_ROOT/target/aarch64-apple-darwin/$PROFILE_DIR/libemerald_core.a"
        DYLIB="$RUST_ROOT/target/aarch64-apple-darwin/$PROFILE_DIR/libemerald_core.dylib"
        ;;
    x86_64)
        build_target "x86_64-apple-darwin"
        STATIC_LIB="$RUST_ROOT/target/x86_64-apple-darwin/$PROFILE_DIR/libemerald_core.a"
        DYLIB="$RUST_ROOT/target/x86_64-apple-darwin/$PROFILE_DIR/libemerald_core.dylib"
        ;;
    universal)
        # The architecture target directories are independent. Building them
        # concurrently avoids serializing two full static-library link steps
        # inside Xcode's bounded Release gate.
        build_target "aarch64-apple-darwin" &
        arm64_pid=$!
        build_target "x86_64-apple-darwin" &
        x86_64_pid=$!
        build_failed=0
        if ! wait "$arm64_pid"; then
            build_failed=1
        fi
        if ! wait "$x86_64_pid"; then
            build_failed=1
        fi
        if [[ $build_failed -ne 0 ]]; then
            echo "Error: one or more universal-library architecture builds failed."
            exit 1
        fi

        echo "[2/4] Creating universal (fat) library..."
        local_arm64="$RUST_ROOT/target/aarch64-apple-darwin/$PROFILE_DIR/libemerald_core.a"
        local_x86="$RUST_ROOT/target/x86_64-apple-darwin/$PROFILE_DIR/libemerald_core.a"

        # Verify both inputs exist before lipo
        for lib in "$local_arm64" "$local_x86"; do
            if [[ ! -f "$lib" ]]; then
                echo "Error: Missing library for lipo: $lib"
                exit 1
            fi
        done

        mkdir -p "$RUST_ROOT/target/universal-apple-darwin/$PROFILE_DIR"
        lipo -create "$local_arm64" "$local_x86" \
            -output "$RUST_ROOT/target/universal-apple-darwin/$PROFILE_DIR/libemerald_core.a"
        STATIC_LIB="$RUST_ROOT/target/universal-apple-darwin/$PROFILE_DIR/libemerald_core.a"
        DYLIB="$RUST_ROOT/target/aarch64-apple-darwin/$PROFILE_DIR/libemerald_core.dylib"

        # Verify universal binary contains exactly arm64 + x86_64
        LIPO_INFO="$(lipo -info "$STATIC_LIB" 2>&1)"
        if ! echo "$LIPO_INFO" | grep -q "arm64" || ! echo "$LIPO_INFO" | grep -q "x86_64"; then
            echo "Error: Universal binary does not contain both architectures."
            echo "  lipo -info output: $LIPO_INFO"
            exit 1
        fi
        echo "   OK: Universal library created ($LIPO_INFO)"
        ;;
esac

echo ""

# ─── Step 2: Build uniffi-bindgen explicitly ───────────────────────────────

echo "[2/4] Building uniffi-bindgen..."
if ! (cd "$RUST_ROOT" && cargo build --bin uniffi-bindgen $CARGO_PROFILE_FLAG "${CARGO_FEATURE_FLAGS[@]}"); then
    echo "Error: Failed to build uniffi-bindgen."
    echo "  Ensure [[bin]] name = \"uniffi-bindgen\" is in Cargo.toml."
    exit 1
fi

# ─── Step 3: Regenerate UniFFI Swift Bindings ──────────────────────────────

echo "[3/4] Regenerating UniFFI Swift bindings..."
# UniFFI would run whichever swiftformat is on PATH and ignore its failures; the pinned one runs
# below instead, and its failure stops the build.
if ! "$RUST_ROOT/target/$PROFILE_DIR/uniffi-bindgen" generate \
    --library "$DYLIB" \
    --language swift \
    --no-format \
    --out-dir "$RUST_ROOT/bindings/swift"; then
    echo "Error: UniFFI bindgen failed."
    echo "  Ensure the dylib exists: $DYLIB"
    echo "  And that #[uniffi::export] attributes are valid."
    exit 1
fi
if ! "$SWIFTFORMAT" --quiet "$RUST_ROOT/bindings/swift/emerald_core.swift"; then
    echo "Error: SwiftFormat $SWIFTFORMAT_VERSION failed on the generated Swift bindings."
    exit 1
fi
echo "   OK: Bindings regenerated"

# The C header is not formatted and carries trailing spaces. Normalize only
# trailing whitespace so every checked-in generated copy is deterministic.
perl -pi -e 's/[ \t]+$//' \
    "$RUST_ROOT/bindings/swift/emerald_core.swift" \
    "$RUST_ROOT/bindings/swift/emerald_coreFFI.h"
echo ""

# ─── Step 4: Copy Artifacts to SPM Package ─────────────────────────────────

echo "[4/4] Copying artifacts to SPM package..."

# Verify source files exist
for src_file in "$STATIC_LIB" \
    "$RUST_ROOT/bindings/swift/emerald_core.swift" \
    "$RUST_ROOT/bindings/swift/emerald_coreFFI.h"; do
    if [[ ! -f "$src_file" ]]; then
        echo "Error: Required artifact not found: $src_file"
        exit 1
    fi
done

# Verify destination directories exist
for dest_dir in "$SPM_PKG" \
    "$SPM_PKG/Sources/EmeraldRustFFI" \
    "$SPM_PKG/include"; do
    if [[ ! -d "$dest_dir" ]]; then
        echo "Error: SPM package directory missing: $dest_dir"
        echo "  Run xcodegen first or create the package structure."
        exit 1
    fi
done

cp "$STATIC_LIB" "$SPM_PKG/libemerald_core.a"
cp "$RUST_ROOT/bindings/swift/emerald_core.swift" "$SPM_PKG/Sources/EmeraldRustFFI/"
cp "$RUST_ROOT/bindings/swift/emerald_coreFFI.h" "$SPM_PKG/include/"
cp "$RUST_ROOT/bindings/swift/emerald_coreFFI.h" "$SPM_PKG/Sources/EmeraldRustFFI/"

# Fail the official build if any tracked generated copy diverges.
cmp "$RUST_ROOT/bindings/swift/emerald_core.swift" \
    "$SPM_PKG/Sources/EmeraldRustFFI/emerald_core.swift"
cmp "$RUST_ROOT/bindings/swift/emerald_coreFFI.h" \
    "$SPM_PKG/include/emerald_coreFFI.h"
cmp "$RUST_ROOT/bindings/swift/emerald_coreFFI.h" \
    "$SPM_PKG/Sources/EmeraldRustFFI/emerald_coreFFI.h"
echo "   OK: Artifacts copied"
echo ""

# ─── Verification ──────────────────────────────────────────────────────────

echo "Verification:"
echo "   Static lib:  $(du -h "$SPM_PKG/libemerald_core.a" | cut -f1)"
echo "   Swift file:  $(wc -l < "$SPM_PKG/Sources/EmeraldRustFFI/emerald_core.swift") lines"
echo "   Header:      $(wc -l < "$SPM_PKG/include/emerald_coreFFI.h") lines"
if [[ "$ARCH" == "universal" ]]; then
    echo "   Archs:       $(lipo -info "$SPM_PKG/libemerald_core.a" 2>&1 | awk -F': ' '{print $NF}')"
fi

# SHA-256 checksums for reproducible build tracking
echo ""
echo "SHA-256 Checksums:"
shasum -a 256 "$SPM_PKG/libemerald_core.a" | awk '{print "   lib:     " $1}'
shasum -a 256 "$SPM_PKG/Sources/EmeraldRustFFI/emerald_core.swift" | awk '{print "   swift:   " $1}'
shasum -a 256 "$SPM_PKG/include/emerald_coreFFI.h" | awk '{print "   header:  " $1}'

echo ""
echo "╔══════════════════════════════════════════════════════════════╗"
echo "║  OK: Build complete — ready for Xcode Cmd+B                 ║"
echo "╚══════════════════════════════════════════════════════════════╝"
