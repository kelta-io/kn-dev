# Round 2: E2 F1, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q4 count filtered | B | 39.94 / 44.80 | 39.94 / 44.80 |  |  |
| T-skew | root | Q4 count filtered | B | 39.20 / 42.18 | 39.20 / 42.18 |  |  |
| T-bal | root | Q4 count filtered | P+A2(K=2048) | 41.14 / 47.30 | 39.94 / 44.80 | p50 ≤ 44.13, p99 ≤ 54.26 | ✅ |
| T-bal | mid | Q4 count filtered | P+A2(K=2048) | 42.12 / 59.59 | 39.94 / 44.80 | p99 ≤ 56.00 | ❌ |
| T-bal | leaf | Q4 count filtered | P+A2(K=2048) | 0.85 / 1.39 | 39.94 / 44.80 | p99 ≤ 56.00 | ✅ |
| T-skew | root | Q4 count filtered | P+A2(K=2048) | 33.29 / 39.03 | 39.20 / 42.18 | p50 ≤ 43.32, p99 ≤ 51.12 | ✅ |
| T-skew | mid-heavy | Q4 count filtered | P+A2(K=2048) | 40.10 / 47.19 | 39.20 / 42.18 | p99 ≤ 52.73 | ✅ |
| T-skew | mid-light | Q4 count filtered | P+A2(K=2048) | 7.33 / 10.60 | 39.20 / 42.18 | p99 ≤ 52.73 | ✅ |
| T-skew | leaf-max | Q4 count filtered | P+A2(K=2048) | 28.96 / 34.02 | 39.20 / 42.18 | p99 ≤ 52.73 | ✅ |
| T-skew | leaf-none | Q4 count filtered | P+A2(K=2048) | 0.69 / 0.96 | 39.20 / 42.18 | p99 ≤ 52.73 | ✅ |
