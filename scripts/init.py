#!/usr/bin/env python3
"""Rename a project created from this template and save local BOARD/PORT defaults."""

import argparse
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parent.parent
TEMPLATE_NAME = "xiao-starter"
BOARDS = ("esp32c5", "esp32c6")
VALID_NAME = re.compile(r"[A-Za-z][A-Za-z0-9_-]*")
PACKAGE_NAME = re.compile(r'^name = "([^"]+)"', re.MULTILINE)
TEMPLATE_SECTION = re.compile(
    r"<!-- template:start -->.*?<!-- template:end -->\r?\n(\r?\n)?", re.DOTALL
)


def read(path):
    with open(path, encoding="utf-8", newline="") as file:
        return file.read()


def write(path, text):
    with open(path, "w", encoding="utf-8", newline="") as file:
        file.write(text)


def default_name(root):
    return re.sub(r"[^A-Za-z0-9_-]", "_", root.name)


def current_name(root):
    match = PACKAGE_NAME.search(read(root / "Cargo.toml"))
    if not match:
        raise RuntimeError("No package name found in Cargo.toml")
    return match.group(1)


def rename(root, name):
    if not VALID_NAME.fullmatch(name):
        raise RuntimeError(
            f"Invalid NAME {name!r}: use letters, digits, '_' or '-', "
            "starting with a letter"
        )

    name_line = re.compile(rf'^name = "{TEMPLATE_NAME}"(?=\r?$)', re.MULTILINE)
    edits = [
        # The [package] and [[bin]] names.
        (root / "Cargo.toml", name_line, f'name = "{name}"', 2),
        (root / "Taskfile.yml",
         re.compile(rf"^  APP: {TEMPLATE_NAME}(?=\r?$)", re.MULTILINE), f"  APP: {name}", 1),
    ]
    if (root / "Cargo.lock").exists():
        edits.append((root / "Cargo.lock", name_line, f'name = "{name}"', 1))

    # Validate every file before changing any of them.
    updated = []
    for path, pattern, replacement, expected in edits:
        text, count = pattern.subn(replacement, read(path))
        if count != expected:
            raise RuntimeError(f"Unexpected contents in {path.name}; rename the project manually")
        updated.append((path, text))
    for path, text in updated:
        write(path, text)

    readme = root / "README.md"
    text = TEMPLATE_SECTION.sub("", read(readme))
    title, newline, rest = text.partition("\n")
    if title.startswith("# "):
        text = f"# {name}" + ("\r" if title.endswith("\r") else "") + newline + rest
    write(readme, text)
    print(f"Initialized project {name!r}. Review the changes and commit them.")


def save_defaults(root, board, port):
    env = root / ".env"
    lines = read(env).splitlines() if env.exists() else []
    lines = [line for line in lines if not re.match(r"\s*(BOARD|PORT)\s*=", line)]
    lines.append(f"BOARD={board}")
    if port:
        lines.append(f"PORT={port}")
    write(env, "\n".join(lines) + "\n")
    print(f"Saved local defaults to .env: BOARD={board}" + (f" PORT={port}" if port else ""))


def init(root, name, board, port):
    if board not in BOARDS:
        raise RuntimeError(f"Unsupported BOARD {board!r}; choose esp32c5 or esp32c6")
    current = current_name(root)
    if current == TEMPLATE_NAME:
        rename(root, name or default_name(root))
    elif name and name != current:
        raise RuntimeError(f"Project is already initialized as {current!r}")
    save_defaults(root, board, port)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--name", default="")
    parser.add_argument("--board", required=True)
    parser.add_argument("--port", default="")
    args = parser.parse_args(argv)
    init(ROOT, args.name, args.board, args.port)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError) as error:
        print(f"Error: {error}", file=sys.stderr)
        sys.exit(1)
