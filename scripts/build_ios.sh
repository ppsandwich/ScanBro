#!/usr/bin/env bash
set -euo pipefail

if [ "$(uname -s)" != "Darwin" ]; then
    echo "Error: iOS IPA builds require macOS with Xcode installed." >&2
    exit 1
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HEADERS="$ROOT/crates/scanbro-ffi/include"
OUT_XC="$ROOT/apps/ios/Frameworks/ScanBroFFI.xcframework"
BUILD_DIR="$ROOT/apps/ios/build"
MODE="${1:-ipa}" # "ipa" (device arm64 unsigned IPA) or "sim" (iOS Simulator)

echo "==> Building Rust scanbro-ffi static libraries for iOS (device + simulator)..."
rustup target add aarch64-apple-ios aarch64-apple-ios-sim

cargo rustc --release -p scanbro-ffi --target aarch64-apple-ios --crate-type staticlib
cargo rustc --release -p scanbro-ffi --target aarch64-apple-ios-sim --crate-type staticlib

echo "==> Packaging ScanBroFFI.xcframework..."
rm -rf "$OUT_XC"
mkdir -p "$(dirname "$OUT_XC")"
xcodebuild -create-xcframework \
    -library "$ROOT/target/aarch64-apple-ios/release/libscanbro_ffi.a" \
    -headers "$HEADERS" \
    -library "$ROOT/target/aarch64-apple-ios-sim/release/libscanbro_ffi.a" \
    -headers "$HEADERS" \
    -output "$OUT_XC"

echo "==> Generating Xcode project via XcodeGen..."
cd "$ROOT/apps/ios"
if ! command -v xcodegen >/dev/null 2>&1; then
    echo "Error: xcodegen not found. Install with: brew install xcodegen" >&2
    exit 1
fi
xcodegen generate

rm -rf "$BUILD_DIR"
mkdir -p "$BUILD_DIR"

if [ "$MODE" = "sim" ]; then
    echo "==> Building ScanBro.app for iOS Simulator..."
    xcodebuild \
        -project ScanBro.xcodeproj \
        -scheme ScanBro \
        -destination "generic/platform=iOS Simulator" \
        -configuration Release \
        -derivedDataPath "$BUILD_DIR/DerivedData" \
        CODE_SIGNING_ALLOWED=NO \
        build
else
    echo "==> Building ScanBro.app for iOS Device (arm64) and packaging ScanBro-unsigned.ipa..."
    xcodebuild \
        -project ScanBro.xcodeproj \
        -scheme ScanBro \
        -sdk iphoneos \
        -destination "generic/platform=iOS" \
        -configuration Release \
        -derivedDataPath "$BUILD_DIR/DerivedData" \
        CODE_SIGNING_ALLOWED=NO \
        CODE_SIGNING_REQUIRED=NO \
        CODE_SIGN_IDENTITY="" \
        build

    APP_PATH="$BUILD_DIR/DerivedData/Build/Products/Release-iphoneos/ScanBro.app"
    if [ ! -d "$APP_PATH" ]; then
        echo "Error: Expected ScanBro.app not found at $APP_PATH" >&2
        exit 1
    fi

    rm -rf "$BUILD_DIR/Payload" "$BUILD_DIR/ScanBro-unsigned.ipa"
    mkdir -p "$BUILD_DIR/Payload"
    cp -R "$APP_PATH" "$BUILD_DIR/Payload/ScanBro.app"
    (cd "$BUILD_DIR" && zip -qry "ScanBro-unsigned.ipa" Payload)
    ls -lh "$BUILD_DIR/ScanBro-unsigned.ipa"
    echo "==> Done! Unsigned IPA created at apps/ios/build/ScanBro-unsigned.ipa"
fi
