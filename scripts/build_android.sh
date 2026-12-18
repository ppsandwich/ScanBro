#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
JNILIBS="$ROOT/apps/android/app/src/main/jniLibs"
BUILD_TYPE="${1:-debug}"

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

if [ "$BUILD_TYPE" = "release" ]; then
    "$GRADLE" :app:assembleRelease
else
    "$GRADLE" :app:assembleDebug
fi
echo "==> Done! APK output:"
ls -lh "$ROOT/apps/android/app/build/outputs/apk/"*/*.apk
