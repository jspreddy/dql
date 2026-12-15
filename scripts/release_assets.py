#!/usr/bin/env python3
"""Pack dqlrs release binaries and write the GitHub Release notes.

Used by .github/workflows/publish-binaries.yml on every runner (Linux, macOS, Windows), so it
needs only the Python standard library.

    release_assets.py package --target x86_64-unknown-linux-gnu --version 0.7.12 \\
        --binary rust-impl/target/x86_64-unknown-linux-gnu/release/dqlrs --out dist
    release_assets.py notes --version 0.7.12 --changelog CHANGELOG.md --tag dqlrs-0.7.12
    release_assets.py self-test

Asset names are dqlrs-<version>-<os>-<arch>.<tar.gz|zip>, where <os> is linux, macos or
windows and <arch> is x86_64 or aarch64. Each archive holds the binary (dqlrs, or dqlrs.exe),
LICENSE and README.md, inside a folder of the same name. A .sha256 file next to it has the
`sha256sum -c` format. WSL runs the Linux builds.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Rust target triple -> (os, arch) in the asset name.
TARGETS = {
    "x86_64-unknown-linux-gnu": ("linux", "x86_64"),
    "aarch64-unknown-linux-gnu": ("linux", "aarch64"),
    "x86_64-apple-darwin": ("macos", "x86_64"),
    "aarch64-apple-darwin": ("macos", "aarch64"),
    "x86_64-pc-windows-msvc": ("windows", "x86_64"),
}

# Files packed next to the binary, from the repository root.
EXTRA_FILES = ("LICENSE", "README.md")


def asset_stem(version: str, target: str) -> str:
    if target not in TARGETS:
        raise SystemExit(
            f"unknown target {target!r}; known: {', '.join(sorted(TARGETS))}"
        )
    os_name, arch = TARGETS[target]
    return f"dqlrs-{version}-{os_name}-{arch}"


def asset_name(version: str, target: str) -> str:
    stem = asset_stem(version, target)
    return f"{stem}.zip" if TARGETS[target][0] == "windows" else f"{stem}.tar.gz"


def sha256_line(path: Path) -> str:
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    return f"{digest}  {path.name}\n"


def package(
    version: str, target: str, binary: Path, out: Path, root: Path = ROOT
) -> Path:
    """Write the archive and its .sha256 into `out`. Returns the archive path."""
    if not binary.is_file():
        raise SystemExit(f"no binary at {binary}")
    stem = asset_stem(version, target)
    windows = TARGETS[target][0] == "windows"
    exe = "dqlrs.exe" if windows else "dqlrs"
    members = [(binary, f"{stem}/{exe}", 0o755)]
    members += [(root / name, f"{stem}/{name}", 0o644) for name in EXTRA_FILES]
    out.mkdir(parents=True, exist_ok=True)
    archive = out / asset_name(version, target)
    if windows:
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as zf:
            for source, name, _mode in members:
                zf.write(source, name)
    else:
        with tarfile.open(archive, "w:gz") as tf:
            for source, name, mode in members:
                info = tf.gettarinfo(str(source), name)
                # The same mode on every runner, and no runner user or group in the archive.
                info.mode = mode
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                with source.open("rb") as fh:
                    tf.addfile(info, fh)
    archive.with_name(archive.name + ".sha256").write_text(
        sha256_line(archive), encoding="utf-8"
    )
    return archive


def changelog_section(text: str, version: str) -> str:
    """The body under `## dqlrs <version> (<date>)`, up to the next `## ` heading."""
    heading = re.compile(
        rf"^## dqlrs {re.escape(version)}(?: \(.*\))?\s*$", re.MULTILINE
    )
    match = heading.search(text)
    if not match:
        return ""
    rest = text[match.end() :]
    end = re.search(r"^## ", rest, re.MULTILINE)
    return (rest[: end.start()] if end else rest).strip()


def notes(version: str, changelog: str, tag: str, repo: str) -> str:
    section = changelog_section(changelog, version)
    if not section:
        section = (
            f"See [CHANGELOG.md](https://github.com/{repo}/blob/{tag}/CHANGELOG.md)."
        )
    rows = "\n".join(
        f"| {label} | `{asset_name(version, target)}` |"
        for label, target in (
            ("Linux x86_64, and WSL", "x86_64-unknown-linux-gnu"),
            ("Linux ARM64, and WSL on ARM", "aarch64-unknown-linux-gnu"),
            ("macOS Apple silicon", "aarch64-apple-darwin"),
            ("macOS Intel", "x86_64-apple-darwin"),
            ("Windows x86_64", "x86_64-pc-windows-msvc"),
        )
    )
    raw = f"https://raw.githubusercontent.com/{repo}/{tag}/scripts"
    return f"""{section}

## Install

macOS, Linux and WSL:

```bash
curl -fsSL {raw}/install-dqlrs.sh | DQLRS_VERSION={version} sh
```

Windows (PowerShell):

```powershell
$env:DQLRS_VERSION = "{version}"; irm {raw}/install-dqlrs.ps1 | iex
```

The scripts pick the right file below, check its SHA-256, and install `dqlrs`.

## Downloads

| Platform | File |
| --- | --- |
{rows}

Each file has a `.sha256` next to it. Unpack it and put `dqlrs` (`dqlrs.exe` on Windows) on
your `PATH`. On WSL, use the Linux file. The macOS and Windows binaries are not signed: on
macOS, a file downloaded in a browser needs `xattr -d com.apple.quarantine dqlrs` before
it runs.

To build from source instead:

```bash
cargo install --git https://github.com/{repo}.git --tag {tag} --locked --root ~/.local dql-cli
```
"""


def self_test() -> None:
    assert (
        asset_name("0.7.12", "x86_64-unknown-linux-gnu")
        == "dqlrs-0.7.12-linux-x86_64.tar.gz"
    )
    assert (
        asset_name("0.8.0-rc.1", "aarch64-apple-darwin")
        == "dqlrs-0.8.0-rc.1-macos-aarch64.tar.gz"
    )
    assert (
        asset_name("0.7.12", "x86_64-pc-windows-msvc")
        == "dqlrs-0.7.12-windows-x86_64.zip"
    )

    log = "# Changelog\n\n## Unreleased\n\n- next\n\n## dqlrs 0.7.12 (2026-12-15)\n\n- one\n- two\n\n## dqlrs 0.7.11 (2026-11-15)\n\n- old\n"
    assert changelog_section(log, "0.7.12") == "- one\n- two"
    assert changelog_section(log, "0.7.11") == "- old"
    assert changelog_section(log, "0.7.1") == ""
    body = notes("0.7.12", log, "dqlrs-0.7.12", "o/r")
    assert body.startswith("- one\n- two\n\n## Install")
    assert "`dqlrs-0.7.12-windows-x86_64.zip`" in body and "--tag dqlrs-0.7.12" in body
    assert "o/r/dqlrs-0.7.12/scripts/install-dqlrs.sh | DQLRS_VERSION=0.7.12 sh" in body
    assert "CHANGELOG.md" in notes("9.9.9", log, "dqlrs-9.9.9", "o/r")

    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        for name in EXTRA_FILES:
            (tmp / name).write_text(name, encoding="utf-8")
        binary = tmp / "dqlrs-bin"
        binary.write_bytes(b"\x7fELF")
        out = tmp / "dist"
        archive = package("1.2.3", "aarch64-unknown-linux-gnu", binary, out, root=tmp)
        with tarfile.open(archive) as tf:
            names = {m.name: m for m in tf.getmembers()}
        stem = "dqlrs-1.2.3-linux-aarch64"
        assert set(names) == {
            f"{stem}/dqlrs",
            f"{stem}/LICENSE",
            f"{stem}/README.md",
        }, names
        assert names[f"{stem}/dqlrs"].mode == 0o755 and names[f"{stem}/dqlrs"].uid == 0
        line = (out / f"{archive.name}.sha256").read_text(encoding="utf-8")
        assert line == sha256_line(archive) and line.endswith(f"  {archive.name}\n")

        archive = package("1.2.3", "x86_64-pc-windows-msvc", binary, out, root=tmp)
        with zipfile.ZipFile(archive) as zf:
            assert sorted(zf.namelist()) == sorted(
                f"dqlrs-1.2.3-windows-x86_64/{n}"
                for n in ("dqlrs.exe", "LICENSE", "README.md")
            )
            assert zf.read("dqlrs-1.2.3-windows-x86_64/dqlrs.exe") == b"\x7fELF"
    print("release_assets self-test passed")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    pack = sub.add_parser("package", help="pack one binary with its .sha256")
    pack.add_argument("--target", required=True, choices=sorted(TARGETS))
    pack.add_argument("--version", required=True)
    pack.add_argument("--binary", required=True, type=Path)
    pack.add_argument("--out", required=True, type=Path)
    note = sub.add_parser("notes", help="print the release notes")
    note.add_argument("--version", required=True)
    note.add_argument("--changelog", required=True, type=Path)
    note.add_argument("--tag", required=True)
    note.add_argument(
        "--repo", default=os.environ.get("GITHUB_REPOSITORY", "jspreddy/dql")
    )
    sub.add_parser("self-test", help="check the naming, notes and packing")
    args = parser.parse_args()
    if args.command == "package":
        print(package(args.version, args.target, args.binary, args.out))
    elif args.command == "notes":
        text = args.changelog.read_text(encoding="utf-8")
        sys.stdout.write(notes(args.version, text, args.tag, args.repo))
    else:
        self_test()


if __name__ == "__main__":
    main()
