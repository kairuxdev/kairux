#!/usr/bin/env bash
# Builds the diagnostic native library, generates the base APK
# with aapt2, aligns it, and signs it only if JDK + dev key exist.
#
# Variables de entorno (todas opcionales):
#   ANDROID_HOME / ANDROID_SDK_ROOT   SDK (default: ~/Android/Sdk)
#   ANDROID_NDK_HOME                  NDK (default: latest in $SDK/ndk)
#   KAIRUX_ANDROID_API                NDK linker API (default 33)
#   KAIRUX_ANDROID_MIN_SDK            manifest minSdk (default 33)
#   KAIRUX_ANDROID_TARGET_SDK         targetSdk (default 33)
#   KAIRUX_ANDROID_COMPILE_SDK        resources android.jar (default 35)
#   KAIRUX_ANDROID_BUILD_TOOLS        build-tools version (default: latest)
#   KAIRUX_ANDROID_KEYSTORE           key path (outside the repo)
#   KAIRUX_ANDROID_KEY_ALIAS          alias (default kairux-dev)
#   KAIRUX_ANDROID_KEYSTORE_PASSWORD  development password from the environment;
#                                     when absent, load it from the dev
#                                     file (default
#                                     ~/.config/kairux/android-dev.password) y,
#                                     if no key exists either, generate the
#                                     key+password pair automatically
#                                     outside the repo. Never printed.
#   KAIRUX_ANDROID_KEYSTORE_PASSWORD_FILE  password file path
#
# Usage: build.sh project [root] | build.sh run [serial] | build.sh probe|host|counter
#   project: release profile, signed APK without installing (app.apk).
#   run:     optimized development profile (debug assertions, incremental APK);
#            signs, installs, and opens on the phone (app-debug.apk).
# Exit codes: 0 = verified signed APK; 3 = aligned unsigned APK
# (only when signing is impossible: no JDK or no password for an
# existing key); 1 = build/packaging error.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
OUT_DIR="$REPO_ROOT/target/android"
MODE="${1:-probe}"
PROJECT_ROOT=""
unset KAIRUX_ANDROID_APP_RS

die() {
    printf 'build-android: ERROR: %s\n' "$*" >&2
    exit 1
}

case "$MODE" in
    probe)
        CRATE_DIR="$SCRIPT_DIR/probe"
        MANIFEST_PATH="$SCRIPT_DIR/AndroidManifest.xml"
        SO_NAME="libkairux_android_probe.so"
        PREFIX="kairux-android-probe"
        ;;
    host)
        CRATE_DIR="$SCRIPT_DIR/host"
        MANIFEST_PATH="$SCRIPT_DIR/host/AndroidManifest.xml"
        SO_NAME="libkairux_android_host.so"
        PREFIX="kairux-android-host"
        ;;
    project|run|counter)
        CRATE_DIR="$SCRIPT_DIR/host"
        SO_NAME="libkairux_android_host.so"
        if [ "$MODE" = "counter" ]; then
            # The counter lives in the sibling kairux-ejemplos repo.
            PROJECT_ROOT="$REPO_ROOT/../kairux-ejemplos/proyecto-ejemplo"
            [ -d "$PROJECT_ROOT" ] || die "Missing sibling kairux-ejemplos checkout at $PROJECT_ROOT. Clone it beside Kairux or use 'build.sh project <path>'"
            PREFIX="kairux-android-counter"
        else
            PROJECT_PATH="."
            if [ "$MODE" = "project" ]; then
                PROJECT_PATH="${2:-.}"
            fi
            PROJECT_ROOT="$(cd -- "$PROJECT_PATH" && pwd -P)" || die "Could not find the project root"
            OUT_DIR="$PROJECT_ROOT/target/android"
            PREFIX="app"
        fi
        MANIFEST_PATH="$PROJECT_ROOT/android/AndroidManifest.xml"
        export KAIRUX_ANDROID_APP_RS="$PROJECT_ROOT/lib/src/app.rs"
        [ -f "$KAIRUX_ANDROID_APP_RS" ] || die "Missing $KAIRUX_ANDROID_APP_RS"
        [ -f "$MANIFEST_PATH" ] || die "Missing $MANIFEST_PATH"
        ;;
    *) die "Usage: build.sh project [root] | build.sh run [serial] | build.sh probe|host|counter" ;;
esac

if [ "$MODE" = "run" ]; then
    DEVICE_SERIAL="$(bash "$SCRIPT_DIR/install.sh" --select "${2:-}")"
fi

# Build profile: run = optimized development (opt-level 2, incremental,
# debug assertions retained); project/build and others = release.
if [ "$MODE" = "run" ]; then
    CARGO_PROFILE="debug"
    PROFILE_DIR="debug"
    PREFIX="app-debug"
    # Keep debug assertions/live reload, while compiling the runtime
    # with an optimized dev profile. Override for profiling experiments.
    export CARGO_PROFILE_DEV_OPT_LEVEL="${KAIRUX_DEV_OPT_LEVEL:-2}"
    export CARGO_PROFILE_DEV_DEBUG_ASSERTIONS=true
else
    CARGO_PROFILE="release"
    PROFILE_DIR="release"
fi

mkdir -p "$OUT_DIR"
BUILD_DIR="$(mktemp -d "$OUT_DIR/.build.XXXXXX")"
trap 'rm -rf -- "$BUILD_DIR"' EXIT
CARGO_OUTPUT="$OUT_DIR/cargo-$MODE"
if [ "$MODE" = "run" ]; then
    CARGO_OUTPUT="$OUT_DIR/cargo-project-debug"
fi
warn() {
    printf 'build-android: WARNING: %s\n' "$*" >&2
}

require_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "Required tool '$1' is missing from PATH"
}

# --- SDK / NDK / version resolution -----------------------------------
SDK_DIR="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
[ -d "$SDK_DIR" ] || die "No SDK at '$SDK_DIR'. Set ANDROID_HOME or ANDROID_SDK_ROOT."

BUILD_TOOLS_VERSION="${KAIRUX_ANDROID_BUILD_TOOLS:-}"
if [ -z "$BUILD_TOOLS_VERSION" ]; then
    BUILD_TOOLS_VERSION="$(ls -1 "$SDK_DIR/build-tools" 2>/dev/null | sort -V | tail -n 1)"
fi
[ -n "$BUILD_TOOLS_VERSION" ] || die "No build tools in $SDK_DIR/build-tools"
BUILD_TOOLS_DIR="$SDK_DIR/build-tools/$BUILD_TOOLS_VERSION"
AAPT2="$BUILD_TOOLS_DIR/aapt2"
ZIPALIGN="$BUILD_TOOLS_DIR/zipalign"
APKSIGNER="$BUILD_TOOLS_DIR/apksigner"
for tool in "$AAPT2" "$ZIPALIGN"; do
    [ -x "$tool" ] || die "Missing $tool"
done

API_LEVEL="${KAIRUX_ANDROID_API:-33}"
MIN_SDK="${KAIRUX_ANDROID_MIN_SDK:-33}"
TARGET_SDK="${KAIRUX_ANDROID_TARGET_SDK:-33}"
COMPILE_SDK="${KAIRUX_ANDROID_COMPILE_SDK:-35}"
ANDROID_JAR="$SDK_DIR/platforms/android-$COMPILE_SDK/android.jar"
[ -f "$ANDROID_JAR" ] || die "Missing $ANDROID_JAR (install Android API $COMPILE_SDK using sdkmanager)"

NDK_DIR="${ANDROID_NDK_HOME:-}"
if [ -z "$NDK_DIR" ]; then
    NDK_DIR="$(ls -d "$SDK_DIR"/ndk/*/ 2>/dev/null | sort -V | tail -n 1)"
fi
[ -n "$NDK_DIR" ] && [ -d "$NDK_DIR" ] || die "No NDK in $SDK_DIR/ndk. Set ANDROID_NDK_HOME."
NDK_DIR="${NDK_DIR%/}"
LLVM_BIN="$NDK_DIR/toolchains/llvm/prebuilt/linux-x86_64/bin"
LINKER="$LLVM_BIN/aarch64-linux-android${API_LEVEL}-clang"
[ -x "$LINKER" ] || die "Missing NDK linker: $LINKER"

require_cmd cargo
require_cmd rustc
require_cmd zip
if command -v rustup >/dev/null 2>&1; then
    rustup target list --installed | grep -qx 'aarch64-linux-android' \
        || die "Missing Rust target aarch64-linux-android (rustup target add aarch64-linux-android)"
fi

printf 'SDK:   %s (build-tools %s)\n' "$SDK_DIR" "$BUILD_TOOLS_VERSION"
printf 'NDK:   %s\n' "$NDK_DIR"
printf 'APIs:  min=%s target=%s compile=%s linker=%s\n' "$MIN_SDK" "$TARGET_SDK" "$COMPILE_SDK" "$API_LEVEL"
printf 'Profile: %s (mode %s)\n' "$CARGO_PROFILE" "$MODE"

# --- ARM64 native library (linker only for this process) ----------------
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$LINKER"
if [ "$CARGO_PROFILE" = "release" ]; then
    cargo build --release \
        --manifest-path "$CRATE_DIR/Cargo.toml" \
        --target-dir "$CARGO_OUTPUT" \
        --target aarch64-linux-android
else
    cargo build \
        --manifest-path "$CRATE_DIR/Cargo.toml" \
        --target-dir "$CARGO_OUTPUT" \
        --target aarch64-linux-android
fi

SO_PATH="$CARGO_OUTPUT/aarch64-linux-android/$PROFILE_DIR/$SO_NAME"
[ -f "$SO_PATH" ] || die "Build did not produce $SO_PATH"

# ELF/symbol/dependency validation with the NDK's own binutils when available.
validate_with() {
    local readelf="$1" nm="$2"
    "$readelf" -h "$SO_PATH" | grep -q 'Machine:.*AArch64' \
        || die "The library is not an ARM64 ELF file"
    "$nm" -D --defined-only "$SO_PATH" | grep -q ' T ANativeActivity_onCreate' \
        || die "The library does not export ANativeActivity_onCreate"
    printf 'ARM64 ELF and ANativeActivity_onCreate: OK\n'
    printf 'NEEDED:\n'
    "$readelf" -d "$SO_PATH" | grep NEEDED || true
}
if [ -x "$LLVM_BIN/llvm-readelf" ] && [ -x "$LLVM_BIN/llvm-nm" ]; then
    validate_with "$LLVM_BIN/llvm-readelf" "$LLVM_BIN/llvm-nm"
elif command -v readelf >/dev/null 2>&1 && command -v nm >/dev/null 2>&1; then
    validate_with readelf nm
else
    warn "ELF validation skipped because llvm-readelf/nm and host readelf/nm are unavailable"
fi

# --- Base APK + alignment ---------------------------------------------------
STAGE_DIR="$BUILD_DIR/stage"
mkdir -p "$STAGE_DIR/lib/arm64-v8a"
cp "$SO_PATH" "$STAGE_DIR/lib/arm64-v8a/$SO_NAME"
if [ "$CARGO_PROFILE" = "release" ]; then
    # Package a symbol-stripped copy (KPA-09B: ~21% smaller
    # native library); the unstripped cargo output at
    # $SO_PATH is kept for crash symbolication. Dynamic
    # exports (ANativeActivity_onCreate) are preserved.
    STAGED_SO="$STAGE_DIR/lib/arm64-v8a/$SO_NAME"
    if [ -x "$LLVM_BIN/llvm-strip" ]; then
        "$LLVM_BIN/llvm-strip" --strip-all "$STAGED_SO" || die "llvm-strip failed on the staged library"
        printf 'Stripped packaged library (unstripped original kept at %s)\n' "$SO_PATH"
    else
        warn "llvm-strip unavailable: packaging the library unstripped"
    fi
fi

UNSIGNED_APK="$BUILD_DIR/unsigned.apk"
ALIGNED_APK="$OUT_DIR/$PREFIX-aligned.apk"
RESOURCES=()
# Project resources win; standalone crates (host/probe) fall
# back to their own res/ (canonical manifest resources such
# as data_extraction_rules.xml, M06.9E). Never both: duplicate
# resource definitions would fail the link.
RES_SRC=""
if [ -n "$PROJECT_ROOT" ] && [ -d "$PROJECT_ROOT/android/res" ]; then
    RES_SRC="$PROJECT_ROOT/android/res"
elif [ -d "$CRATE_DIR/res" ]; then
    RES_SRC="$CRATE_DIR/res"
fi
if [ -n "$RES_SRC" ]; then
    "$AAPT2" compile --dir "$RES_SRC" -o "$BUILD_DIR/resources.zip" \
        || die "aapt2 could not compile android/res"
    RESOURCES=(-R "$BUILD_DIR/resources.zip")
fi
AAPT2_DEBUG=()
if [ "$MODE" = "run" ]; then
    # run is development: debuggable APK (like Gradle debug mode).
    AAPT2_DEBUG=(--debug-mode)
fi
"$AAPT2" link -o "$UNSIGNED_APK" -I "$ANDROID_JAR" \
    --manifest "$MANIFEST_PATH" \
    --min-sdk-version "$MIN_SDK" \
    --target-sdk-version "$TARGET_SDK" "${RESOURCES[@]}" "${AAPT2_DEBUG[@]}" \
    || die "aapt2 link failed"
if [ "$MODE" = "project" ] || [ "$MODE" = "run" ]; then
    BADGING="$("$AAPT2" dump badging "$UNSIGNED_APK")" || die "Could not read the packaged manifest"
    grep -q "^launchable-activity: name='org.kairux.host.ImeActivity'" <<< "$BADGING" \
        || die "Declare org.kairux.host.ImeActivity as the launch activity in AndroidManifest.xml"
    grep -q "^application-icon-" <<< "$BADGING" \
        || die "Set android:icon in AndroidManifest.xml to a resource under android/res"
fi
if [ "$MODE" = "run" ]; then
    PACKAGE="$(sed -nE "s/^package: name='([a-zA-Z0-9_.]+)'.*/\1/p" <<< "$BADGING")"
    [ -n "$PACKAGE" ] || die "Could not determine the APK package ID"
fi

# SDK Java tools and signing must use the same JDK.
for cand in "${JAVA_HOME:-}" \
    "$(command -v javac >/dev/null 2>&1 && dirname "$(dirname "$(readlink -f "$(command -v javac)")")")" \
    "$HOME/.local/share/JetBrains/Toolbox/apps/android-studio/jbr" \
    /opt/android-studio/jbr /usr/lib/jvm/*/ "$HOME/.sdkman/candidates/java/current"; do
    if [ -n "$cand" ] && [ -x "$cand/bin/java" ] && [ -x "$cand/bin/javac" ]; then
        export JAVA_HOME="$cand"
        export PATH="$cand/bin:$PATH"
        break
    fi
done

# --- DEX (IME host only; probe still has no Java code) -----------------------
if [ "$MODE" != "probe" ]; then
    JAVA_SRC_DIR="$CRATE_DIR/java"
    JAVA_OUT_DIR="$BUILD_DIR/java-classes"
    D8="$BUILD_TOOLS_DIR/d8"
    [ -x "$D8" ] || die "Missing d8 in $BUILD_TOOLS_DIR"
    JAVAC_BIN="${JAVA_HOME:-}/bin/javac"
    [ -x "$JAVAC_BIN" ] || die "Missing javac (set JAVA_HOME or install a JDK)"
    mkdir -p "$JAVA_OUT_DIR"
    mapfile -d '' -t JAVA_SOURCES < <(find "$JAVA_SRC_DIR" -name '*.java' -print0)
    "$JAVAC_BIN" --release 17 -classpath "$ANDROID_JAR" -d "$JAVA_OUT_DIR" "${JAVA_SOURCES[@]}" || die "javac failed"
    mapfile -d '' -t JAVA_CLASSES < <(find "$JAVA_OUT_DIR" -name '*.class' -print0)
    "$D8" --min-api "$MIN_SDK" --output "$STAGE_DIR" "${JAVA_CLASSES[@]}" || die "d8 failed"
    [ -f "$STAGE_DIR/classes.dex" ] || die "d8 did not generate classes.dex"
    printf 'DEX:   Generated classes.dex (%s)\n' "$JAVAC_BIN"
fi

# -0: the .so stays uncompressed; zipalign -P 16 page-aligns ZIP entries to 16 KiB.
( cd "$STAGE_DIR" && if [ -f classes.dex ]; then zip -q -r -0 "$UNSIGNED_APK" lib classes.dex; else zip -q -r -0 "$UNSIGNED_APK" lib; fi ) \
    || die "Could not add the native library to the APK"
"$ZIPALIGN" -P 16 -f -v 4 "$UNSIGNED_APK" "$BUILD_DIR/aligned.apk" || die "zipalign failed"
"$ZIPALIGN" -P 16 -c -v 4 "$BUILD_DIR/aligned.apk" || die "zipalign -c could not verify APK alignment"
ln -- "$BUILD_DIR/aligned.apk" "$BUILD_DIR/aligned-public.apk"
mv -f -- "$BUILD_DIR/aligned-public.apk" "$ALIGNED_APK"
printf 'Aligned unsigned APK: %s\n' "$ALIGNED_APK"

# --- Development signing (only with JDK + key outside the repo) -------------- 
signing_blocked() {
    warn "Signing blocked: $1"
    warn "The unsigned APK remains at $ALIGNED_APK. Sign it before installing."
    exit 3
}

if command -v java >/dev/null 2>&1; then
    printf 'JDK:   %s (%s)\n' "$(command -v java)" "$(java -version 2>&1 | head -n 1)"
fi
command -v java >/dev/null 2>&1 || signing_blocked "Java is missing. Install JDK 17 or later and run the command again."
[ -x "$APKSIGNER" ] || signing_blocked "Missing apksigner in $BUILD_TOOLS_DIR"
KEYSTORE="${KAIRUX_ANDROID_KEYSTORE:-$HOME/.config/kairux/android-dev.keystore}"
KEY_ALIAS="${KAIRUX_ANDROID_KEY_ALIAS:-kairux-dev}"
DEV_PASSWORD_FILE="${KAIRUX_ANDROID_KEYSTORE_PASSWORD_FILE:-$HOME/.config/kairux/android-dev.password}"

# H-06: signing credentials are created and kept restrictive
# (dir 0700, keystore/password 0600). Tightening is applied
# only to the default development paths below — explicitly
# configured locations are the owner's responsibility and are
# never modified here. Failures are fatal, never silent.
restrict_default_file() {
    # $1 = path (only called for default dev paths)
    if [ -f "$1" ]; then
        chmod 600 "$1" || die "Could not restrict permissions to 600 on $1"
    fi
}
if [ "$KEYSTORE" = "$HOME/.config/kairux/android-dev.keystore" ]; then
    restrict_default_file "$KEYSTORE"
fi
if [ "$DEV_PASSWORD_FILE" = "$HOME/.config/kairux/android-dev.password" ]; then
    restrict_default_file "$DEV_PASSWORD_FILE"
    if [ -d "$HOME/.config/kairux" ]; then
        chmod 700 "$HOME/.config/kairux" || die "Could not restrict permissions to 700 on $HOME/.config/kairux"
    fi
fi

# Frictionless development password: environment first
# (KAIRUX_ANDROID_KEYSTORE_PASSWORD); when absent, load it from the dev
# file outside the repo ($DEV_PASSWORD_FILE). The value is never printed.
if [ -z "${KAIRUX_ANDROID_KEYSTORE_PASSWORD:-}" ] && [ -f "$DEV_PASSWORD_FILE" ]; then
    KAIRUX_ANDROID_KEYSTORE_PASSWORD="$(cat -- "$DEV_PASSWORD_FILE")"
    export KAIRUX_ANDROID_KEYSTORE_PASSWORD
    printf 'Signing: loaded the development password from %s\n' "$DEV_PASSWORD_FILE"
fi

# Without a key or usable password: generate the pair automatically
# (random password only in the dev file, permissions 600).
if [ ! -f "$KEYSTORE" ] && [ -z "${KAIRUX_ANDROID_KEYSTORE_PASSWORD:-}" ]; then
    (umask 077; mkdir -p "$(dirname -- "$DEV_PASSWORD_FILE")")
    generated_password="$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')"
    (umask 077; printf '%s' "$generated_password" > "$DEV_PASSWORD_FILE")
    KAIRUX_ANDROID_KEYSTORE_PASSWORD="$generated_password"
    export KAIRUX_ANDROID_KEYSTORE_PASSWORD
    printf 'Signing: created a development key (password file: %s)\n' "$DEV_PASSWORD_FILE"
fi

if [ ! -f "$KEYSTORE" ]; then
    if command -v keytool >/dev/null 2>&1 && [ -n "${KAIRUX_ANDROID_KEYSTORE_PASSWORD:-}" ]; then
        # umask 077 subshell: directory (0700) and keystore
        # (0600) are restrictive from creation time (H-06).
        (umask 077; mkdir -p "$(dirname "$KEYSTORE")"; \
            keytool -genkeypair -keystore "$KEYSTORE" -alias "$KEY_ALIAS" \
            -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Kairux Dev" \
            -storepass:env KAIRUX_ANDROID_KEYSTORE_PASSWORD \
            -keypass:env KAIRUX_ANDROID_KEYSTORE_PASSWORD) \
            || die "keytool could not create the development key"
    else
        signing_blocked "No key at $KEYSTORE and no keytool available. Install JDK 17 or later."
    fi
fi
[ -n "${KAIRUX_ANDROID_KEYSTORE_PASSWORD:-}" ] \
    || signing_blocked "No password is available for the existing key at $KEYSTORE. Set KAIRUX_ANDROID_KEYSTORE_PASSWORD or restore $DEV_PASSWORD_FILE."

SIGNED_APK="$OUT_DIR/$PREFIX.apk"
"$APKSIGNER" sign \
    --ks "$KEYSTORE" --ks-key-alias "$KEY_ALIAS" \
    --ks-pass "env:KAIRUX_ANDROID_KEYSTORE_PASSWORD" \
    --key-pass "env:KAIRUX_ANDROID_KEYSTORE_PASSWORD" \
    --out "$BUILD_DIR/signed.apk" "$BUILD_DIR/aligned.apk" \
    || die "apksigner sign failed"
"$APKSIGNER" verify --verbose --print-certs "$BUILD_DIR/signed.apk" || die "apksigner verify failed"
"$ZIPALIGN" -P 16 -c -v 4 "$BUILD_DIR/signed.apk" || die "The signed APK failed the alignment check"
ln -- "$BUILD_DIR/signed.apk" "$BUILD_DIR/signed-public.apk"
mv -f -- "$BUILD_DIR/signed-public.apk" "$SIGNED_APK"
printf 'Verified signed APK: %s\n' "$SIGNED_APK"

if [ "$MODE" = "run" ]; then
    bash "$SCRIPT_DIR/install.sh" "$BUILD_DIR/signed.apk" "$DEVICE_SERIAL" "$PACKAGE"
fi
