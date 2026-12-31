#!/usr/bin/env python3
"""Writes LICENSES.txt, which goes into every package: the licence of the app, then what is in the app
that others wrote, with the words their licences want to be passed on.

    python3 scripts/licenses.py TARGET OUT

TARGET is the triple of the build (`x86_64-unknown-linux-gnu`): it asks cargo which crates end up in the
programs built for it. What only builds or tests them is left out. The texts are those that the crates
themselves bring; many bring the same, which then stands once.
"""

import json
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROGRAMS = ("raccoon-finder", "rf-open")
NAMES = ("license", "licence", "copying", "notice", "copyright", "unlicense", "ofl")
RULE = "=" * 78

# What a licence wants to be said, in its own words, beside its text.
SAID = {
    "IJG": "This software is based in part on the work of the Independent JPEG Group.",
}


def crates(target):
    """The crates that are in the programs for `target`, those of this repository left out."""
    asked = ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target]
    told = subprocess.run(asked, cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout
    meta = json.loads(told)
    packages = {package["id"]: package for package in meta["packages"]}
    nodes = {node["id"]: node for node in meta["resolve"]["nodes"]}
    waiting = [one for one, package in packages.items() if package["name"] in PROGRAMS]
    if len(waiting) != len(PROGRAMS):
        sys.exit(f"the programs {PROGRAMS} are not all in the workspace")
    seen = set(waiting)
    while waiting:
        for dep in nodes[waiting.pop()]["deps"]:
            built_in = any(kind["kind"] is None for kind in dep["dep_kinds"])
            if built_in and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                waiting.append(dep["pkg"])
    found = (packages[one] for one in seen)
    return sorted(
        (package for package in found if package["source"] is not None),
        key=lambda package: (package["name"].lower(), package["version"]),
    )


def texts(package):
    """The licences that the folder of `package` has, by the name of their file."""
    folder = Path(package["manifest_path"]).parent
    named = [
        path
        for path in folder.iterdir()
        if path.is_dir() and path.name.lower() in ("licenses", "license", "licences")
        or path.name.lower().startswith(NAMES)
    ]
    files = []
    for path in sorted(named):
        files += sorted(one for one in path.rglob("*") if one.is_file()) if path.is_dir() else [path]
    if package["license_file"]:
        files.append((folder / package["license_file"]).resolve())
    said = []
    for path in dict.fromkeys(files):
        if path.suffix.lower() in (".rs", ".toml", ".html", ".json"):
            continue
        text = path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip("\n")
        if text.strip():
            said.append(text)
    return said


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    target, out = sys.argv[1], Path(sys.argv[2])
    packages = crates(target)
    if len(packages) < 100:
        sys.exit(f"only {len(packages)} crates for {target}: something went wrong")

    # The words of a text, without how its lines break, tell whether it is the same.
    bring, silent = defaultdict(list), []
    first = {}
    for package in packages:
        own = texts(package)
        if not own:
            silent.append(package)
        for text in own:
            key = " ".join(text.split())
            first.setdefault(key, text)
            name = f"{package['name']} {package['version']}"
            if name not in bring[key]:
                bring[key].append(name)

    lines = [
        "Raccoon Finder",
        "",
        "This program is free software: you can redistribute it and/or modify it under the terms of the",
        "GNU General Public License as published by the Free Software Foundation, either version 3 of the",
        "License, or (at your option) any later version. It is distributed in the hope that it will be",
        "useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS",
        "FOR A PARTICULAR PURPOSE. The text of the licence is the first below. The source code is at",
        "https://github.com/doguri25/Racoon-Finder",
        "",
        "It is built with the software of others that is listed here, each with its licence. The texts",
        "that they bring follow. This list was made for " + target + ".",
        "",
    ]
    for licence, words in SAID.items():
        if any(licence in (package["license"] or "") for package in packages):
            lines += [words, ""]
    for package in packages:
        where = package["repository"] or f"https://crates.io/crates/{package['name']}"
        terms = package["license"] or "see its text below"
        lines.append(f"{package['name']} {package['version']} ({terms})  {where}")
    if silent:
        lines += ["", "These bring no text of their own; that of their licence is among those below.", ""]
    for package in silent:
        by = ", ".join(author.split(" <")[0] for author in package["authors"]) or "its authors"
        lines.append(f"{package['name']} {package['version']}: copyright of {by}")
    lines += ["", RULE, "GNU General Public License, version 3: Raccoon Finder", RULE, ""]
    lines.append((ROOT / "LICENSE").read_text(encoding="utf-8").strip("\n"))
    for key, names in sorted(bring.items(), key=lambda one: (-len(one[1]), one[1])):
        lines += ["", RULE, ", ".join(names), RULE, "", first[key]]
    out.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"{out}: {len(packages)} crates, {len(bring)} texts, {out.stat().st_size // 1024} KB")
    print(f"{len(silent)} bring no text of their own: {', '.join(one['name'] for one in silent)}")


if __name__ == "__main__":
    main()
