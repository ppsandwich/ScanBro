#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JNILIBS="$ROOT/apps/android/app/src/main/jniLibs"
BUILD_TYPE="${1:-release}"

# Auto-detect user-space JDK 17, Gradle, and Android SDK/NDK installed in ~/Android
if [ -z "${JAVA_HOME:-}" ] && [ -d "$HOME/Android/tools/jdk-17" ]; then
    export JAVA_HOME="$HOME/Android/tools/jdk-17"
    export PATH="$JAVA_HOME/bin:$PATH"
fi
if [ -z "${ANDROID_HOME:-}" ] && [ -d "$HOME/Android/Sdk" ]; then
    export ANDROID_HOME="$HOME/Android/Sdk"
    export ANDROID_SDK_ROOT="$ANDROID_HOME"
fi
if [ -z "${ANDROID_NDK_HOME:-}" ] && [ -d "${ANDROID_HOME:-}/ndk" ]; then
    LATEST_NDK="$(ls -1d "$ANDROID_HOME/ndk/"* 2>/dev/null | sort -V | tail -n 1 || true)"
    if [ -n "$LATEST_NDK" ]; then
        export ANDROID_NDK_HOME="$LATEST_NDK"
    fi
fi
if [ -d "$HOME/Android/tools/gradle-8.11.1/bin" ]; then
    export PATH="$HOME/Android/tools/gradle-8.11.1/bin:$PATH"
fi

BUILD_TOOLS_DIR="$(ls -1d "${ANDROID_HOME:-}/build-tools/"* 2>/dev/null | sort -V | tail -n 1 || true)"
if [ -n "$BUILD_TOOLS_DIR" ]; then
    export PATH="$BUILD_TOOLS_DIR:$PATH"
fi

if [ -n "${ANDROID_HOME:-}" ]; then
    echo "sdk.dir=$ANDROID_HOME" > "$ROOT/apps/android/local.properties"
fi

echo "==> Building Rust scanbro-ffi for Android (arm64-v8a, armeabi-v7a)..."
if ! command -v cargo-ndk >/dev/null 2>&1; then
    echo "Error: cargo-ndk not found. Install with: cargo install cargo-ndk" >&2
    exit 1
fi

rustup target add aarch64-linux-android armv7-linux-androideabi
mkdir -p "$JNILIBS"

cargo ndk \
    -t arm64-v8a \
    -t armeabi-v7a \
    -o "$JNILIBS" \
    build --release -p scanbro-ffi

echo "==> Building Android APK ($BUILD_TYPE)..."
cd "$ROOT/apps/android"
if [ -x "./gradlew" ]; then
    GRADLE="./gradlew"
elif command -v gradle >/dev/null 2>&1; then
    GRADLE="gradle"
else
    echo "Error: Neither ./gradlew nor gradle found." >&2
    exit 1
fi

if [ "$BUILD_TYPE" = "debug" ]; then
    "$GRADLE" :app:assembleDebug
    mkdir -p "$ROOT/dist"
    cp "$ROOT/apps/android/app/build/outputs/apk/debug/app-debug.apk" "$ROOT/dist/ScanBro-debug.apk"
    ls -lh "$ROOT/dist/ScanBro-debug.apk"
else
    "$GRADLE" :app:assembleRelease

    UNSIGNED="$ROOT/apps/android/app/build/outputs/apk/release/app-release-unsigned.apk"
    ALIGNED="$ROOT/apps/android/app/build/outputs/apk/release/app-release-aligned.apk"
    SIGNED="$ROOT/apps/android/app/build/outputs/apk/release/ScanBro-release-signed.apk"

    KEYSTORE="${SCANBRO_KEYSTORE:-$HOME/.android/scanbro-sideload.jks}"
    KEY_ALIAS="${SCANBRO_KEY_ALIAS:-scanbro}"
    KEY_PASS="${SCANBRO_KEY_PASS:-scanbro-offline-key}"

    if [ ! -f "$KEYSTORE" ]; then
        mkdir -p "$(dirname "$KEYSTORE")"
        echo "==> Generating local APK signing keystore at $KEYSTORE..."
        keytool -genkeypair -v \
            -keystore "$KEYSTORE" \
            -storepass "$KEY_PASS" \
            -keypass "$KEY_PASS" \
            -alias "$KEY_ALIAS" \
            -keyalg RSA \
            -keysize 2048 \
            -validity 10000 \
            -dname "CN=ScanBro, OU=Mobile, O=ScanBro, L=Local, ST=Local, C=US"
    fi

    echo "==> 16KB-aligning and signing APK (v1 + v2 + v3)..."
    zipalign -P 16 -f 4 "$UNSIGNED" "$ALIGNED"
    apksigner sign \
        --ks "$KEYSTORE" \
        --ks-key-alias "$KEY_ALIAS" \
        --ks-pass "pass:$KEY_PASS" \
        --key-pass "pass:$KEY_PASS" \
        --v1-signing-enabled true \
        --v2-signing-enabled true \
        --v3-signing-enabled true \
        --out "$SIGNED" \
        "$ALIGNED"

    apksigner verify --verbose "$SIGNED"
    mkdir -p "$ROOT/dist"
    cp "$SIGNED" "$ROOT/dist/ScanBro.apk"
    rm -f "$ROOT/dist/ScanBro-android-release-unsigned.apk" "$ROOT/dist/ScanBro-android-debug.apk"
    echo "==> Ready to install: $ROOT/dist/ScanBro.apk"
    ls -lh "$ROOT/dist/ScanBro.apk"
fi
