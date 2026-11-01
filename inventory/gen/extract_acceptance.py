#!/usr/bin/env python3
"""Extract kn-acceptance's test → feature-row tables into `sources/acceptance-tests.json`.

Usage (from the kn-dev root):

    python3 inventory/gen/extract_acceptance.py --ref <kn-acceptance checkout> --out inventory/sources/
    python3 inventory/gen/extract_acceptance.py --ref <kn-acceptance checkout> --out inventory/sources/ --sync-features

Each suite README records which inventory rows its tests cover, in a table under a heading
`## Inventory rows`. A suite is a top-level folder (`<suite>/README.md`: the reference suites and
`@contract` tests) or a Kelta Next suite under `kn/` (`kn/<suite>/README.md`); a nested suite's
name is its path, `kn/<suite>`.

    | Test | Inventory rows |
    |---|---|
    | `tests/harness/collection-lifecycle.spec.ts` | `core.metadata.collections`, `core.metadata.fields` |

The test cell is one backticked spec path relative to the suite directory, optionally followed by
` › <describe> › <title>`; the rows cell lists backticked row ids from `features.yaml`. An optional
third column `Tags` lists the test's Playwright tags (`@contract`, `@drop`, `@later`); `@tag` words in
the test cell count too. Each table row becomes an item `kn-acc:<suite>/<test cell>` with `rows`
(the row ids it names) and `tags`, for example `kn-acc:api/tests/endpoints/list-views.spec.ts` or
`kn-acc:kn/platform/tests/streams.spec.ts`. `check.py` reports a named row that does not exist (error) and
a named row whose `tests` do not list the test (warning); a `contract: true` row needs a listed
test tagged `@contract`. `--sync-features` adds the missing test ids to the rows' `tests`.

Writes `sources/acceptance-tests.json` and `sources/_meta_acceptance.json` (`refSha`, `counts`).
Python 3.12 + PyYAML.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

SUITE_READMES = ["*/README.md", "kn/*/README.md"]  # reference suites; Kelta Next suites (ROADMAP → Acceptance)
HEADING = re.compile(r"^##\s+Inventory rows\s*$", re.I)
TICKED = re.compile(r"`([^`]+)`")
TAG = re.compile(r"(?<!\w)@[a-z][a-z0-9-]*")


def git_head(root: Path) -> str | None:
    try:
        out = subprocess.run(["git", "-C", str(root), "rev-parse", "HEAD"],
                             capture_output=True, text=True, check=True)
    except (OSError, subprocess.CalledProcessError):
        return None
    return out.stdout.strip() or None


def table_rows(text: str) -> tuple[list[str], list[tuple[list[str], int]]]:
    """Header and body rows of the first table under `## Inventory rows`, as (cells, 1-based line)."""
    lines = text.split("\n")
    start = next((i for i, line in enumerate(lines) if HEADING.match(line)), None)
    if start is None:
        return [], []
    header: list[str] = []
    rows, in_table = [], False
    for i in range(start + 1, len(lines)):
        line = lines[i].strip()
        if line.startswith("#"):
            break
        if not line.startswith("|"):
            if in_table:
                break
            continue
        cells = [c.strip() for c in line.strip("|").split("|")]
        if not in_table:  # header row, then the separator
            in_table = True
            header = cells
            continue
        if all(set(c) <= set("-: ") for c in cells):
            continue
        rows.append((cells, i + 1))
    return header, rows


def extract(ref: Path) -> list[dict]:
    items: dict[str, dict] = {}
    for readme in sorted({r for pattern in SUITE_READMES for r in ref.glob(pattern)}):
        suite = readme.parent.relative_to(ref).as_posix()
        rel = readme.relative_to(ref).as_posix()
        header, body = table_rows(readme.read_text())
        tags_col = next((i for i, c in enumerate(header) if c.lower() == "tags"), None)
        for cells, line in body:
            if len(cells) < 2:
                continue
            test = TICKED.findall(cells[0])
            if not test:
                continue
            title = cells[0].split("`", 2)[-1].strip()  # ` › describe › title` after the path
            test_id = f"kn-acc:{suite}/{test[0]}" + (f" {title}" if title.startswith("›") else "")
            item = items.setdefault(test_id, {"id": test_id, "file": rel, "line": line, "suite": suite,
                                              "rows": [], "tags": []})
            for row_id in TICKED.findall(cells[1]):
                if row_id not in item["rows"]:
                    item["rows"].append(row_id)
            tag_text = cells[0] + (" " + cells[tags_col] if tags_col is not None and len(cells) > tags_col else "")
            for tag in TAG.findall(tag_text):
                if tag not in item["tags"]:
                    item["tags"].append(tag)
    for item in items.values():
        item["rows"].sort()
        item["tags"].sort()
    return [items[k] for k in sorted(items)]


def sync_features(items: list[dict], features: Path) -> int:
    """Add each table's test id to the `tests` of every row it names, keeping the file's layout."""
    wanted: dict[str, list[str]] = {}
    for item in items:
        for row_id in item["rows"]:
            wanted.setdefault(row_id, []).append(item["id"])
    lines = features.read_text().split("\n")
    out, added, current, i = [], 0, None, 0
    while i < len(lines):
        line = lines[i]
        head = re.match(r"^- id: (\S+)", line)
        if head:
            current = head.group(1).strip("'\"")
        if current in wanted and re.match(r"^  tests:", line):
            listed = []
            j = i + 1
            while j < len(lines) and lines[j].startswith("    - "):
                listed.append(lines[j][6:].strip().strip('"'))
                j += 1
            new = [t for t in wanted[current] if t not in listed]
            out.append("  tests:" if new else line)
            out.extend(lines[i + 1:j])
            out.extend(f'    - "{t}"' for t in new)
            added += len(new)
            i = j
            continue
        out.append(line)
        i += 1
    features.write_text("\n".join(out))
    return added


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--ref", required=True, type=Path, help="a kn-acceptance checkout")
    ap.add_argument("--out", required=True, type=Path, help="the sources/ directory")
    ap.add_argument("--sync-features", action="store_true", help="add missing test ids to features.yaml")
    args = ap.parse_args()

    items = extract(args.ref)
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "acceptance-tests.json").write_text(json.dumps(items, indent=2, ensure_ascii=False) + "\n")
    counts: dict[str, int] = {}
    for item in items:
        counts[item["suite"]] = counts.get(item["suite"], 0) + 1
    (args.out / "_meta_acceptance.json").write_text(json.dumps(
        {"refSha": git_head(args.ref), "generator": "gen/extract_acceptance.py",
         "counts": dict(sorted(counts.items()))}, indent=2) + "\n")
    print(f"acceptance tests: {len(items)} ({', '.join(f'{k} {v}' for k, v in sorted(counts.items())) or 'none'})")
    if args.sync_features:
        features = args.out.parent / "features.yaml"
        print(f"features.yaml: added {sync_features(items, features)} test ids")
    return 0


if __name__ == "__main__":
    sys.exit(main())
