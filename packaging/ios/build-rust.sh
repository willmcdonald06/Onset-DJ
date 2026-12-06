#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Will McDonald
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds crates/ios for Xcode, which runs this and then links the library.
set -euo pipefail
cd "$SRCROOT/../.."
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"

case "$PLATFORM_NAME" in
    iphoneos) target=aarch64-apple-ios ;;
    iphonesimulator) target=aarch64-apple-ios-sim ;;
    *)
        echo "error: no Rust target for $PLATFORM_NAME"
        exit 1
        ;;
esac
profile=dev
folder=debug
if [ "$CONFIGURATION" = Release ]; then
    profile=release
    folder=release
fi

# Xcode's SDKROOT is the device's; what runs on this Mac (build scripts) needs its own.
# Build scripts find the right SDK for the target with xcrun.
env -u SDKROOT -u LIBRARY_PATH -u CPATH \
    cargo build --locked -p dj-ios --target "$target" --profile "$profile"
mkdir -p "$BUILT_PRODUCTS_DIR"
cp "${CARGO_TARGET_DIR:-target}/$target/$folder/libdj_ios.a" "$BUILT_PRODUCTS_DIR/"
