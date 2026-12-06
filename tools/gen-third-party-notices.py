#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 Will McDonald
# SPDX-License-Identifier: GPL-3.0-or-later
"""Write THIRD-PARTY-NOTICES.md: every third-party component in the released program,
with its licence text. Run it after changing dependencies (`cargo fetch` first).

Only crates linked into the program on the platforms it's released for are listed
(no dev or build dependencies).
"""
import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGETS = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin",
           "x86_64-apple-darwin", "x86_64-pc-windows-msvc", "aarch64-apple-ios"]
LICENCE_FILE = re.compile(r"^(licen[sc]e|copying|unlicense|notice|copyright)", re.I)
# Terms that can be combined into a GPL-3.0-or-later program. For "A OR B" one is enough.
COMPATIBLE = {
    "MIT", "Apache-2.0", "BSD-1-Clause", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "MPL-2.0",
    "Unlicense", "CC0-1.0", "0BSD", "BSL-1.0", "Unicode-3.0", "MIT-0",
    "Apache-2.0 WITH LLVM-exception",
}
BUNDLED = [
    ("Signalsmith Stretch", "MIT", "https://github.com/Signalsmith-Audio/signalsmith-stretch",
     "third_party/signalsmith-stretch/LICENSE.txt"),
    ("Signalsmith Linear", "MIT", "https://github.com/Signalsmith-Audio/linear",
     "third_party/signalsmith-linear/LICENSE.txt"),
    ("Noto Sans fonts", "OFL-1.1", "https://fonts.google.com/noto",
     "crates/ui/assets/fonts/OFL.txt"),
]


def linked_crates():
    crates = {}
    for target in TARGETS:
        meta = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--locked",
             "--filter-platform", target], cwd=ROOT))
        packages = {p["id"]: p for p in meta["packages"]}
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        todo = [p["id"] for p in meta["packages"] if p["name"] == "dj-desktop"]
        seen = set()
        while todo:
            id = todo.pop()
            if id in seen:
                continue
            seen.add(id)
            kinds = {t["kind"][0] for t in packages[id]["targets"]}
            if "proc-macro" in kinds:
                continue
            for dep in nodes[id]["deps"]:
                if any(k["kind"] is None for k in dep["dep_kinds"]):
                    todo.append(dep["pkg"])
            if packages[id]["source"]:
                crates[id] = packages[id]
    return sorted(crates.values(), key=lambda p: (p["name"], p["version"]))


def compatible(expression):
    """Whether an SPDX expression has a choice that can go into a GPL program."""
    text = expression.replace("/", " OR ")
    for name in sorted(COMPATIBLE, key=len, reverse=True):
        text = re.sub(rf"(?<![\w.-]){re.escape(name)}(?![\w.-])", " True ", text)
    text = re.sub(r"\b(?!True\b|OR\b|AND\b)[\w.-]+(\s+WITH\s+[\w.-]+)?", " False ", text)
    return eval(text.replace("OR", "or").replace("AND", "and"))  # only True/False/and/or


def main():
    crates = linked_crates()
    bad = [p for p in crates if not compatible(p["license"] or "unknown")]
    if bad:
        raise SystemExit("not GPL compatible: "
                         + ", ".join(f"{p['name']} ({p['license']})" for p in bad))
    out = ["# Third-party notices", "",
           "Onset DJ includes the components below, each under its own licence.", "",
           "Crates under the MPL-2.0 are used unmodified; their source code is available",
           "from the repository listed and from https://crates.io/crates/NAME/VERSION.", "",
           "SQLite, which is also included, is in the public domain.", "",
           "| Component | Licence | Source |", "| --- | --- | --- |"]
    for name, licence, url, _ in BUNDLED:
        out.append(f"| {name} | {licence} | {url} |")
    texts = {}
    for name, _, _, path in BUNDLED:
        texts.setdefault((ROOT / path).read_text().strip(), []).append(name)
    missing = []
    for p in crates:
        label = f"{p['name']} {p['version']}"
        url = p["repository"] or f"https://crates.io/crates/{p['name']}"
        out.append(f"| {label} | {p['license']} | {url} |")
        folder = Path(p["manifest_path"]).parent
        files = sorted(f for f in folder.iterdir() if f.is_file() and LICENCE_FILE.match(f.name))
        found = [f.read_text(errors="replace").strip() for f in files]
        if not found:
            missing.append(p)
        for text in found:
            texts.setdefault(text, []).append(label)
    if missing:
        out += ["", "These crates ship no licence file of their own; the licence named above,",
                "whose standard text appears below, applies, with copyright held by their authors:", ""]
        for p in missing:
            by = ", ".join(re.sub(r"\s*<[^>]*>", "", a) for a in p["authors"]) or "its contributors"
            out.append(f"- {p['name']} {p['version']} ({p['license']}): {by}")
    out += ["", "## Licence texts"]
    for text, names in sorted(texts.items(), key=lambda t: t[1][0].lower()):
        fence = "~~~~"
        out += ["", "### " + ", ".join(names), "", fence + "text", text, fence]
    (ROOT / "THIRD-PARTY-NOTICES.md").write_text("\n".join(out) + "\n")
    print(f"{len(crates)} crates, {len(missing)} without a licence file")


if __name__ == "__main__":
    main()
