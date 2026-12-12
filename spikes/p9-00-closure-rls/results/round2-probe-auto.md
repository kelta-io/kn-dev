# Round 2: E2 F1, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q4 count filtered | B | 40.59 / 48.49 | 40.59 / 48.49 |  |  |
| T-skew | root | Q4 count filtered | B | 39.76 / 47.35 | 39.76 / 47.35 |  |  |
| T-bal | root | Q4 count filtered | P+A2(K=2048) | 33.65 / 37.15 | 40.59 / 48.49 | p50 ≤ 44.85, p99 ≤ 58.69 | ✅ |
| T-bal | mid | Q4 count filtered | P+A2(K=2048) | 69.43 / 86.28 | 40.59 / 48.49 | p99 ≤ 60.61 | ❌ |
| T-bal | leaf | Q4 count filtered | P+A2(K=2048) | 0.75 / 1.07 | 40.59 / 48.49 | p99 ≤ 60.61 | ✅ |
| T-skew | root | Q4 count filtered | P+A2(K=2048) | 33.13 / 41.35 | 39.76 / 47.35 | p50 ≤ 43.93, p99 ≤ 57.32 | ✅ |
| T-skew | mid-heavy | Q4 count filtered | P+A2(K=2048) | 413.41 / 460.61 | 39.76 / 47.35 | p99 ≤ 59.19 | ❌ |
| T-skew | mid-light | Q4 count filtered | P+A2(K=2048) | 7.35 / 9.65 | 39.76 / 47.35 | p99 ≤ 59.19 | ✅ |
| T-skew | leaf-max | Q4 count filtered | P+A2(K=2048) | 42.48 / 52.69 | 39.76 / 47.35 | p99 ≤ 59.19 | ✅ |
| T-skew | leaf-none | Q4 count filtered | P+A2(K=2048) | 0.61 / 0.80 | 39.76 / 47.35 | p99 ≤ 59.19 | ✅ |
