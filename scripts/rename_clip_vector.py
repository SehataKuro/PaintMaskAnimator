"""Rename the unpublished .clip cel drawing's own package before a release build.

The release builds the real pman-clip-vector in place of the stub (see
docs/clip-import.md). Its package name would otherwise be in the app: in the
licence notice, in strings and in symbols. This rewrites a *temporary copy* of
its source, so nothing about the name is written in this repository::

    python scripts/rename_clip_vector.py rename <copy> --save-name <file>
    python scripts/rename_clip_vector.py check --name-file <file> <built file or folder>...

``rename`` replaces the name (in any case) in the files and file names of
<copy>; copyright lines must come through unchanged, as their licences require.
``check`` fails if the name is still in what is about to be released. Neither
prints the name: the logs are public.
"""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

NEW_NAME = "celdraw"
_PACKAGE_NAME = re.compile(r'^\[package\][^\[]*?^name\s*=\s*"([^"]+)"', re.MULTILINE | re.DOTALL)
_COPYRIGHT = re.compile(r"copyright \(c\).*", re.I)


def _replacement(match: re.Match) -> str:
    text = match.group(0)
    if text.isupper():
        return NEW_NAME.upper()
    return NEW_NAME.capitalize() if text[0].isupper() else NEW_NAME


def rename(root: Path) -> str:
    """Rename the package in *root* and return its old name."""
    found = _PACKAGE_NAME.search((root / "Cargo.toml").read_text(encoding="utf-8"))
    if not found:
        raise ValueError("Cargo.toml: [package] name not found")
    old = found.group(1)
    if not re.fullmatch(r"[a-z][a-z0-9]*", old):
        # `a-b` is `a_b` in code; a plain replacement would miss one of them.
        raise ValueError("the package name is not a single word")
    pattern = re.compile(re.escape(old), re.I)

    paths = [p for p in root.rglob("*") if ".git" not in p.relative_to(root).parts]
    for path in paths:
        if path.is_symlink() or not path.is_file():
            continue
        try:
            text = path.read_bytes().decode("utf-8")
        except UnicodeDecodeError:
            continue
        new = pattern.sub(_replacement, text)
        if new == text:
            continue
        if _COPYRIGHT.findall(new) != _COPYRIGHT.findall(text):
            raise ValueError("a copyright line would change")
        path.write_bytes(new.encode("utf-8"))
    # Deepest first, so a renamed folder does not move what is still to do.
    for path in sorted(paths, key=lambda p: len(p.parts), reverse=True):
        if pattern.search(path.name):
            path.rename(path.with_name(pattern.sub(_replacement, path.name)))
    return old


def files_with(name: str, targets: list[Path]) -> list[Path]:
    needles = [name.lower().encode("utf-8"), name.lower().encode("utf-16-le")]
    found = []
    for target in targets:
        if not target.exists():
            raise ValueError(f"{target} does not exist")
        for path in [target] if target.is_file() else sorted(target.rglob("*")):
            if path.is_file():
                data = path.read_bytes().lower()
                if any(n in data for n in needles):
                    found.append(path)
    return found


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    p = commands.add_parser("rename")
    p.add_argument("root", type=Path)
    p.add_argument("--save-name", type=Path, required=True)
    p = commands.add_parser("check")
    p.add_argument("--name-file", type=Path, required=True)
    p.add_argument("targets", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        if args.command == "rename":
            args.save_name.write_text(rename(args.root), encoding="utf-8")
            print("renamed")
            return 0
        name = args.name_file.read_text(encoding="utf-8").strip()
        if not name:
            raise ValueError("the name file is empty")
        found = files_with(name, args.targets)
    except ValueError as error:
        print(error, file=sys.stderr)
        return 1
    for path in found:
        print(f"the package name is still in {path}", file=sys.stderr)
    if not found:
        print("the package name is not in the build")
    return 1 if found else 0


if __name__ == "__main__":
    raise SystemExit(main())
