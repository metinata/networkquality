#!/usr/bin/env python3
"""Writes the licenses of the third-party code in networkquality's release
builds into a folder:

    python3 .github/scripts/third-party-notices.py notices

THIRD-PARTY-NOTICES.md lists the crates that the program links on the release
targets, with the license files each crate ships (identical texts once), and
the notices of musl, the C library of the Linux builds.
RUST-LIBRARY-NOTICES.html holds those of the Rust standard library, as the
toolchain that runs this script ships them.

Build and development dependencies and procedural macros run only while
compiling, so they are left out. The script fails if a crate ships no license
text, so that the notices are never silently incomplete.
"""

import hashlib
import json
import pathlib
import shutil
import subprocess
import sys

TARGETS = [
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-musl",
]
# Names of files with license texts and notices, in lower case.
PREFIXES = ("license", "licence", "copying", "copyright", "notice", "unlicense")
# musl's copyright and licenses, from the copyright file of Debian's musl 1.2.5
# package, without the parts about Debian's own files. The Linux builds link
# musl statically.
MUSL = pathlib.Path(__file__).resolve().parent / "musl-copyright"


def rust_library_notices():
    """The notices of the Rust standard library and the code it includes."""
    sysroot = subprocess.run(
        ["rustc", "--print", "sysroot"], check=True, capture_output=True, text=True
    ).stdout.strip()
    path = pathlib.Path(sysroot, "share", "doc", "rust", "COPYRIGHT-library.html")
    if not path.is_file():
        sys.exit(f"The Rust toolchain has no {path}")
    return path


def metadata(target):
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    return json.loads(out)


def is_proc_macro(package):
    return any("proc-macro" in t["kind"] for t in package["targets"])


def linked_packages():
    """The packages linked into the program on any of the release targets."""
    found = {}
    for target in TARGETS:
        meta = metadata(target)
        packages = {p["id"]: p for p in meta["packages"]}
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        root = meta["resolve"]["root"]
        seen, todo = {root}, [root]
        while todo:
            for dep in nodes[todo.pop()]["deps"]:
                normal = any(k["kind"] is None for k in dep["dep_kinds"])
                package = packages[dep["pkg"]]
                if normal and dep["pkg"] not in seen and not is_proc_macro(package):
                    seen.add(dep["pkg"])
                    todo.append(dep["pkg"])
        for id in seen - {root}:
            found[id] = packages[id]
    return sorted(found.values(), key=lambda p: (p["name"], p["version"]))


def license_texts(package):
    """The license files of a package: (file name, text)."""
    directory = pathlib.Path(package["manifest_path"]).parent
    paths = [p for p in directory.iterdir() if p.is_file() and p.name.lower().startswith(PREFIXES)]
    if package.get("license_file"):
        paths.append(directory / package["license_file"])
    texts = {}
    for path in sorted(set(p.resolve() for p in paths)):
        texts[path.name] = path.read_text(encoding="utf-8", errors="replace").strip()
    return list(texts.items())


def fence(text):
    """A code fence longer than any run of backticks in the text."""
    longest, run = 0, 0
    for c in text:
        run = run + 1 if c == "`" else 0
        longest = max(longest, run)
    return "`" * max(3, longest + 1)


def main():
    if len(sys.argv) != 2:
        sys.exit("Usage: third-party-notices.py FOLDER")
    folder = pathlib.Path(sys.argv[1])
    rust = rust_library_notices()
    packages = linked_packages()
    # The same text, such as the Apache License, is printed once.
    texts = {}
    rows, missing = [], []
    for p in packages:
        refs = []
        for name, text in license_texts(p):
            key = hashlib.sha256(text.encode()).hexdigest()
            entry = texts.setdefault(key, {"text": text, "name": name, "users": []})
            entry["users"].append(f"{p['name']} {p['version']}")
            refs.append(key)
        if not refs:
            missing.append(f"{p['name']} {p['version']}")
        rows.append((p, refs))
    if missing:
        sys.exit("No license file in: " + ", ".join(missing))

    numbers = {key: i + 1 for i, key in enumerate(texts)}
    out = [
        "# Third-party notices",
        "",
        "networkquality includes the open-source code below. Each project is listed",
        "with its license and the numbers of its license texts, which follow the list.",
        "",
        "| Project | Version | License | Texts |",
        "|---|---|---|---|",
    ]
    for p, refs in rows:
        numbered = ", ".join(str(numbers[r]) for r in refs)
        url = p.get("repository") or f"https://crates.io/crates/{p['name']}"
        out.append(f"| [{p['name']}]({url}) | {p['version']} | {p['license'] or 'see texts'} | {numbered} |")
    musl = MUSL.read_text(encoding="utf-8").strip()
    mark = fence(musl)
    out += [
        "",
        "## The Rust standard library",
        "",
        "Every build includes the [Rust standard library](https://github.com/rust-lang/rust),",
        "under MIT OR Apache-2.0. Its notices, with those of the code it includes, are",
        "in RUST-LIBRARY-NOTICES.html next to this file.",
        "",
        "## musl",
        "",
        "The Linux builds include [musl](https://musl.libc.org), the C library, under",
        "the MIT license. Some of its parts are under other permissive licenses, as",
        "its copyright file lists:",
        "",
        mark + "text",
        musl,
        mark,
        "",
        "## License texts",
        "",
    ]
    for key, entry in texts.items():
        mark = fence(entry["text"])
        out += [
            f"### {numbers[key]}. {entry['name']}",
            "",
            "Used by: " + ", ".join(entry["users"]) + ".",
            "",
            mark + "text",
            entry["text"],
            mark,
            "",
        ]
    folder.mkdir(parents=True, exist_ok=True)
    with open(folder / "THIRD-PARTY-NOTICES.md", "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(out))
    shutil.copyfile(rust, folder / "RUST-LIBRARY-NOTICES.html")


if __name__ == "__main__":
    main()
