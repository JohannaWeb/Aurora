"""Sharded WPT expectations storage under `tests/wpt/expectations/<suite>.json`."""

import json
from pathlib import Path


def suite_for_test(test_path: str) -> str:
    """Map a WPT test path to its shard filename stem (keeping shards <= 400 lines)."""
    parts = test_path.split("/")
    if len(parts) >= 2 and parts[0] in ("dom", "html"):
        return f"{parts[0]}-{parts[1]}"
    return parts[0]


def dump_shard(entries: dict) -> str:
    """One test per line, so a change to one test is a one-line diff."""
    lines = [
        f"{json.dumps(test)}: {json.dumps(entry, sort_keys=True, ensure_ascii=False)}"
        for test, entry in sorted(entries.items())
    ]
    return "{\n" + ",\n".join(lines) + "\n}\n"


def load_expectations(expectations_dir: Path) -> dict:
    """Load and merge all sharded JSON files from `expectations_dir`."""
    merged = {}
    if not expectations_dir.is_dir():
        return merged
    for shard in sorted(expectations_dir.glob("*.json")):
        merged.update(json.loads(shard.read_text(encoding="utf-8")))
    return merged


def save_expectations(expectations_dir: Path, expected: dict) -> None:
    """Write `expected` into per-suite JSON shards under `expectations_dir`."""
    expectations_dir.mkdir(parents=True, exist_ok=True)
    grouped: dict[str, dict] = {}
    for test, entry in sorted(expected.items()):
        grouped.setdefault(suite_for_test(test), {})[test] = entry

    expected_files = {f"{suite}.json" for suite in grouped}
    for existing in expectations_dir.glob("*.json"):
        if existing.name not in expected_files:
            existing.unlink()

    for suite, entries in sorted(grouped.items()):
        (expectations_dir / f"{suite}.json").write_text(
            dump_shard(entries), encoding="utf-8"
        )
