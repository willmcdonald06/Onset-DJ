#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Will McDonald
# SPDX-License-Identifier: GPL-3.0-or-later
# Builds the release download for this machine's platform into dist/.
#   Linux: a tarball with the program, desktop entry, icon and install.sh
#   Windows (Git Bash): a zip with the program
#   macOS: a zip with a universal (Apple silicon and Intel) Onset DJ.app
set -euo pipefail
cd "$(dirname "$0")/.."

version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
docs=(LICENSE NOTICE THIRD-PARTY-NOTICES.md README.md CHANGELOG.md)
export CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=symbols
# Keep build paths out of the program.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~ --remap-path-prefix=$PWD=."
mkdir -p dist

checksum() {
    if command -v sha256sum > /dev/null; then
        sha256sum "$1"
    else
        shasum -a 256 "$1"
    fi
}

case "$(uname -s)" in
Linux)
    cargo build --release --locked -p dj-app
    name="onset-dj-$version-linux-$(uname -m)"
    out="dist/$name"
    rm -rf "$out"
    mkdir -p "$out/tools/analyze" "$out/docs"
    cp target/release/dj packaging/onset-dj.svg packaging/linux/* "${docs[@]}" "$out/"
    cp docs/* "$out/docs/"
    cp tools/analyze/{analyze.py,requirements.txt,README.md} "$out/tools/analyze/"
    file="$name.tar.gz"
    tar -C dist -czf "dist/$file" "$name"
    ;;
Darwin)
    export MACOSX_DEPLOYMENT_TARGET=11.0
    targets=(aarch64-apple-darwin x86_64-apple-darwin)
    for target in "${targets[@]}"; do
        cargo build --release --locked -p dj-app --target "$target"
    done
    name="onset-dj-$version-macos-universal"
    out="dist/$name"
    app="$out/Onset DJ.app"
    rm -rf "$out"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$out/tools/analyze" "$out/docs"
    lipo -create -output "$app/Contents/MacOS/dj" \
        target/aarch64-apple-darwin/release/dj target/x86_64-apple-darwin/release/dj
    sed "s/@VERSION@/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
    iconset="$(mktemp -d)/onset-dj.iconset"
    mkdir -p "$iconset"
    for size in 16 32 128 256 512; do
        sips -z $size $size packaging/onset-dj.png \
            --out "$iconset/icon_${size}x${size}.png" > /dev/null
        sips -z $((size * 2)) $((size * 2)) packaging/onset-dj.png \
            --out "$iconset/icon_${size}x${size}@2x.png" > /dev/null
    done
    iconutil -c icns -o "$app/Contents/Resources/onset-dj.icns" "$iconset"
    cp "${docs[@]}" "$app/Contents/Resources/"
    cp "${docs[@]}" "$out/"
    cp docs/* "$out/docs/"
    cp tools/analyze/{analyze.py,requirements.txt,README.md} "$out/tools/analyze/"
    # Ad-hoc signature: Apple silicon runs nothing unsigned.
    codesign --force --sign - "$app"
    file="$name.zip"
    rm -f "dist/$file"
    ditto -c -k --sequesterRsrc --keepParent "$out" "dist/$file"
    ;;
MINGW* | MSYS*)
    # The C and C++ runtime is linked in, so nothing else has to be installed.
    export RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+crt-static"
    cargo build --release --locked -p dj-app
    name="onset-dj-$version-windows-x86_64"
    out="dist/$name"
    rm -rf "$out"
    mkdir -p "$out/tools/analyze" "$out/docs"
    cp target/release/dj.exe "$out/Onset DJ.exe"
    cp "${docs[@]}" "$out/"
    cp docs/* "$out/docs/"
    cp tools/analyze/{analyze.py,requirements.txt,README.md} "$out/tools/analyze/"
    file="$name.zip"
    rm -f "dist/$file"
    (cd dist && 7z a -bso0 "$file" "$name")
    ;;
*)
    echo "error: no packaging for $(uname -s)" >&2
    exit 1
    ;;
esac
(cd dist && checksum "$file" > "$file.sha256")
echo "dist/$file"
