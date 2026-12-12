#!/usr/bin/env python3
"""Enforce the 400 physical-line ceiling across all Git-tracked text files.

Counts comments, blank lines, and any unterminated trailing line. Only
`Cargo.lock` (generated Cargo lockfile) is excluded from the ceiling.
"""

from pathlib import Path
import subprocess
import sys

LIMIT = 400
EXCLUDED = {"Cargo.lock"}


def count_physical_lines(raw: bytes) -> int:
    if not raw:
        return 0
    return raw.count(b"\n") + (0 if raw.endswith(b"\n") else 1)


def main() -> int:
    tracked = subprocess.check_output(["git", "ls-files", "-z"]).decode("utf-8").split("\0")
    offenders: list[tuple[int, str]] = []
    for rel in tracked:
        if not rel or rel in EXCLUDED:
            continue
        path = Path(rel)
        if not path.is_file():
            continue
        raw = path.read_bytes()
        if b"\0" in raw:
            continue
        lines = count_physical_lines(raw)
        if lines > LIMIT:
            offenders.append((lines, rel))

    if offenders:
        offenders.sort(reverse=True)
        for lines, rel in offenders:
            print(f"{lines:5d}  {rel}")
        print(f"FAIL: {len(offenders)} tracked text file(s) exceed the {LIMIT}-line ceiling")
        return 1

    print(f"OK: all tracked text files (excluding {', '.join(sorted(EXCLUDED))}) are <= {LIMIT} lines")
    return 0


if __name__ == "__main__":
    sys.exit(main())
