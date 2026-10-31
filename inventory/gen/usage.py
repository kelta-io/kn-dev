#!/usr/bin/env python3
"""Fill `usage.requests30d` in features.yaml from production request counts.

Input is a Prometheus instant-query result (JSON) for

    sum by (job, method, uri) (increase(http_server_requests_count[30d]))

taken from the platform's Mimir. Only aggregate counts per endpoint template are used; the query
has no tenant label, and nothing tenant-identifying is written.

Each (service, method, uri) series is matched to an `endpoint:` source item by service, method and
path with path-variable names ignored. A feature's `requests30d` is the sum over the endpoints it
owns. A feature that owns endpoints none of which saw a request gets 0; a feature that owns no
endpoint keeps null. Generic collection CRUD (`/api/{collectionName}`…) cannot be attributed to a
feature this way and is reported separately.

Writes `usage/requests-30d.json` (matched + unmatched series) and `usage/README.md` (summary), and
rewrites only the `requests30d:` value inside each row of features.yaml.

Usage: python3 gen/usage.py --mimir-json <file>
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from check import FEATURES, INVENTORY, Matcher, load_sources  # noqa: E402

import yaml  # noqa: E402

USAGE_DIR = INVENTORY / "usage"
GENERIC_OPS = {"latest", "aggregate", "_changes", "semantic-search"}

SERVICE_BY_JOB = [
    (re.compile(r"worker"), "worker"),
    (re.compile(r"gateway"), "gateway"),
    (re.compile(r"auth"), "auth"),
    (re.compile(r"(^|[/-])ai$"), "ai"),
    (re.compile(r"mcp"), "mcp"),
]


def service_of(job: str) -> str | None:
    for regex, service in SERVICE_BY_JOB:
        if regex.search(job):
            return service
    return None


def is_generic_crud(path: str) -> bool:
    """`/api/{collection}[/{id}…]` and its generic sub-operations, as served by the collection router."""
    segs = path.strip("/").split("/")
    return len(segs) >= 2 and segs[0] == "api" and segs[1] == "{}" and all(
        s == "{}" or s in GENERIC_OPS for s in segs[2:])


def norm(path: str) -> str:
    return re.sub(r"\{[^}]*\}", "{}", path.rstrip("/") or "/")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--mimir-json", required=True, type=Path)
    args = ap.parse_args()

    data = json.loads(args.mimir_json.read_text())
    if data.get("status") != "success":
        print(f"query result is not a success: {data.get('error')}", file=sys.stderr)
        return 2

    src = load_sources()
    endpoints = {i: src.items[i] for i in src.by_kind.get("endpoints", []) if i.startswith("endpoint:")}
    index: dict[tuple[str, str, str], list[str]] = defaultdict(list)
    for item_id, item in endpoints.items():
        index[(item.get("service"), item.get("method"), norm(item.get("path", "")))].append(item_id)

    per_endpoint: dict[str, float] = defaultdict(float)
    matched, unmatched, generic = [], [], []
    for series in data["data"]["result"]:
        m = series["metric"]
        count = float(series["value"][1])
        service = service_of(m.get("job", ""))
        key = (service, m.get("method"), norm(m.get("uri", "")))
        ids = index.get(key, [])
        record = {"job": m.get("job"), "service": service, "method": m.get("method"),
                  "uri": m.get("uri"), "requests": round(count)}
        if ids:
            for item_id in ids:
                per_endpoint[item_id] += count / len(ids)
            matched.append({**record, "endpoints": ids})
        elif is_generic_crud(key[2]):
            generic.append(record)
        else:
            unmatched.append(record)

    rows = yaml.safe_load(FEATURES.read_text())
    matcher = Matcher(sorted(endpoints))
    totals: dict[str, int | None] = {}
    for row in rows:
        owned = set()
        for pattern in row.get("owns") or []:
            owned.update(matcher.resolve(pattern))
        totals[row["id"]] = round(sum(per_endpoint.get(i, 0.0) for i in owned)) if owned else None

    # Rewrite only the requests30d value inside each row block, keeping the file's layout.
    out, current = [], None
    for line in FEATURES.read_text().splitlines(keepends=True):
        head = re.match(r"^- id: (\S+)", line)
        if head:
            current = head.group(1).strip("'\"")
        if current is not None and "requests30d:" in line:
            value = totals.get(current)
            line = re.sub(r"requests30d: [^,}]+", f"requests30d: {'null' if value is None else value}", line)
        out.append(line)
    FEATURES.write_text("".join(out))

    USAGE_DIR.mkdir(exist_ok=True)
    (USAGE_DIR / "requests-30d.json").write_text(json.dumps(
        {"query": "sum by (job, method, uri) (increase(http_server_requests_count[30d]))",
         "matched": sorted(matched, key=lambda r: -r["requests"]),
         "genericCollectionCrud": sorted(generic, key=lambda r: -r["requests"]),
         "unmatched": sorted(unmatched, key=lambda r: -r["requests"])}, indent=2) + "\n")

    by_id = {r["id"]: r for r in rows}
    api_series: dict[str, int] = defaultdict(int)
    for r in matched + unmatched:
        if r["service"] and r["uri"] and r["uri"].startswith("/api/"):
            api_series[r["service"]] += 1
    blind = sorted(svc for svc in {r["service"] for r in matched + unmatched if r["service"]}
                   if api_series[svc] == 0)
    measured = {k: v for k, v in totals.items() if v is not None}
    zero = sorted(k for k, v in measured.items() if v == 0 and by_id[k]["decision"] in ("port", "change"))
    top = sorted(measured.items(), key=lambda kv: -kv[1])[:25]
    lines = [
        "# Production usage (30 days, aggregate)",
        "",
        "Generated by `inventory/gen/usage.py` from the platform Mimir "
        "(`http_server_requests_count`, summed by service, method and URI template; no tenant label).",
        "",
        f"- Features with owned endpoints: **{len(measured)}** of {len(rows)}; "
        f"with zero requests in the window: **{sum(1 for v in measured.values() if v == 0)}**",
        f"- Series matched to endpoints: {len(matched)}; generic collection CRUD series: {len(generic)} "
        f"({sum(r['requests'] for r in generic):,} requests — system collections are served here, so "
        f"admin features built on generic CRUD look idle in this view); unmatched: {len(unmatched)}",
        *([f"- **Not measured:** {', '.join(blind)} export(s) no `/api/` request series (only health "
           "checks), so their features read 0 here regardless of real traffic."] if blind else []),
        "- A zero is a prompt to re-check the decision, not a reason to drop: low-traffic admin and "
        "setup features are expected to be quiet, and counters reset when pods restart.",
        "",
        "## Busiest features",
        "",
        "| Feature | Requests |",
        "|---|---:|",
        *[f"| `{k}` | {v:,} |" for k, v in top],
        "",
        "## port/change features whose endpoints saw no request",
        "",
        *[f"- `{k}` ({by_id[k]['area']})" for k in zero],
        "",
        "## Unmatched series",
        "",
        "| Service | Method | URI | Requests |",
        "|---|---|---|---:|",
        *[f"| {r['service']} | {r['method']} | `{r['uri']}` | {r['requests']:,} |" for r in
          sorted(unmatched, key=lambda r: -r["requests"])],
        "",
    ]
    (USAGE_DIR / "README.md").write_text("\n".join(lines))
    print(f"features measured: {len(measured)}, zero: {len(zero)} port/change, "
          f"matched series: {len(matched)}, generic: {len(generic)}, unmatched: {len(unmatched)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
