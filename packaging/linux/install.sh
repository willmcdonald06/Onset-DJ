#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Will McDonald
# SPDX-License-Identifier: GPL-3.0-or-later
# Installs Onset DJ for the current user, or under PREFIX. `install.sh --uninstall`
# removes it (your library and settings stay).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
prefix="${PREFIX:-$HOME/.local}"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$prefix/bin/dj" \
        "$prefix/share/applications/onset-dj.desktop" \
        "$prefix/share/icons/hicolor/scalable/apps/onset-dj.svg" \
        "$prefix/share/metainfo/io.github.willmcdonald06.OnsetDJ.metainfo.xml"
    rm -rf "$prefix/share/doc/onset-dj"
    echo "Removed Onset DJ from $prefix."
    exit 0
fi

install -Dm755 "$here/dj" "$prefix/bin/dj"
install -Dm644 "$here/onset-dj.svg" "$prefix/share/icons/hicolor/scalable/apps/onset-dj.svg"
install -Dm644 "$here/io.github.willmcdonald06.OnsetDJ.metainfo.xml" \
    "$prefix/share/metainfo/io.github.willmcdonald06.OnsetDJ.metainfo.xml"
for doc in LICENSE NOTICE THIRD-PARTY-NOTICES.md README.md; do
    install -Dm644 "$here/$doc" "$prefix/share/doc/onset-dj/$doc"
done
# The full path, so the menu entry works when ~/.local/bin isn't on the PATH.
mkdir -p "$prefix/share/applications"
sed "s|^Exec=dj|Exec=\"$prefix/bin/dj\"|" "$here/onset-dj.desktop" \
    > "$prefix/share/applications/onset-dj.desktop"
# Stems and neural beats (optional; see tools/analyze/README.md there to set it up).
data="$HOME/.local/share/dj/analyze"
mkdir -p "$data"
cp "$here/tools/analyze/"{analyze.py,requirements.txt,README.md} "$data/"

echo "Installed Onset DJ in $prefix. Start it from the menu, or run $prefix/bin/dj"
