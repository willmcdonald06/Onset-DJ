#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Will McDonald
# SPDX-License-Identifier: GPL-3.0-or-later
# Enforces house style rules that rustfmt/clippy can't express.
#
# Rule: no one-line conditional expressions, e.g. `let x = if a { b } else { c };`.
# Use a multi-line if/else block or a match instead.
set -euo pipefail
cd "$(dirname "$0")/.."

# Not grep -P: macOS's grep doesn't have it.
# shellcheck disable=SC2016
pattern='print "$ARGV:$.: $_" if /\bif\b[^{]*\{[^}]*\}\s*else\s*\{[^}]*\}/; close ARGV if eof'
matches=$(find crates -name '*.rs' -print0 | xargs -0 perl -ne "$pattern")
if [ -n "$matches" ]; then
    echo "error: one-line if/else expressions are not allowed (use a block or match):"
    echo "$matches"
    exit 1
fi
echo "style ok"
