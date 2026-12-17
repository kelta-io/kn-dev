"""Summarize the two Kelta PostgreSQL benchmark runs."""

import json
import math
import statistics
import sys
from pathlib import Path


def version(number):
    major, minor = divmod(number, 10_000)
    return f"{major}.{minor}"


def percentile_95(samples):
    return sorted(samples)[math.ceil(len(samples) * 0.95) - 1]


def main(directory):
    baseline = json.loads((directory / "15.json").read_text())
    candidate = json.loads((directory / "19.json").read_text())
    for expected, run in ((15, baseline), (19, candidate)):
        if run["server_version_num"] // 10_000 != expected:
            raise ValueError(f"Expected PostgreSQL {expected}, got {version(run['server_version_num'])}")
    for field in ("rows_per_import", "query_fixture_rows", "csv_bytes"):
        if baseline[field] != candidate[field]:
            raise ValueError(f"Workloads differ in {field}")

    rows = baseline["rows_per_import"]
    print("### Kelta PostgreSQL benchmark")
    print()
    print(f"{rows:,} rows per import and {baseline['query_fixture_rows']:,} records in the query fixture.")
    print(f"Each bulk-results CSV was {baseline['csv_bytes']:,} bytes.")
    print()
    old = version(baseline["server_version_num"])
    new = version(candidate["server_version_num"])
    print(f"| Workload | Samples per version | PostgreSQL {old} | PostgreSQL {new} | Median latency change |")
    print("| --- | ---: | ---: | ---: | ---: |")
    first, second = baseline["samples_ms"], candidate["samples_ms"]
    if first.keys() != second.keys() or not first:
        raise ValueError("Workload names differ or are missing")
    for name, before in first.items():
        after = second[name]
        if len(before) != len(after) or not before or not all(
            math.isfinite(value) and value > 0 for value in before + after
        ):
            raise ValueError(f"Invalid samples for {name}")
        old_median, new_median = statistics.median(before), statistics.median(after)
        old_stat, new_stat = f"{old_median:.2f} ms median", f"{new_median:.2f} ms median"
        if name == "CSV import":
            old_stat += f", {rows * 1_000 / old_median:,.0f} rows/s"
            new_stat += f", {rows * 1_000 / new_median:,.0f} rows/s"
        else:
            old_stat += f", {percentile_95(before):.2f} ms p95"
            new_stat += f", {percentile_95(after):.2f} ms p95"
        print(f"| {name} | {len(before)} | {old_stat} | {new_stat} | {new_median / old_median - 1:+.1%} |")
    print()
    print("Imports include job scheduling and completion polling. Export is the bulk-job results download.")
    print("The CI databases use tmpfs with durability settings disabled. Timings are informational.")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
