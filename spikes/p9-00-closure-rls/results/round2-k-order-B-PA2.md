# Round 2: E2 F2, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q4 count | B | 43.09 / 45.88 | 43.09 / 45.88 |  |  |
| T-skew | root | Q4 count | B | 42.28 / 44.83 | 42.28 / 44.83 |  |  |
| T-bal | root | Q4 count | P+A2(K=2048) | 34.66 / 42.68 | 43.09 / 45.88 | p50 ≤ 47.60, p99 ≤ 55.55 | ✅ |
| T-bal | mid | Q4 count | P+A2(K=2048) | 13.49 / 15.35 | 43.09 / 45.88 | p99 ≤ 57.34 | ✅ |
| T-bal | leaf | Q4 count | P+A2(K=2048) | 0.91 / 1.11 | 43.09 / 45.88 | p99 ≤ 57.34 | ✅ |
| T-skew | root | Q4 count | P+A2(K=2048) | 34.67 / 43.21 | 42.28 / 44.83 | p50 ≤ 46.71, p99 ≤ 54.30 | ✅ |
| T-skew | mid-heavy | Q4 count | P+A2(K=2048) | 128.91 / 135.92 | 42.28 / 44.83 | p99 ≤ 56.04 | ❌ |
| T-skew | mid-light | Q4 count | P+A2(K=2048) | 2.52 / 3.05 | 42.28 / 44.83 | p99 ≤ 56.04 | ✅ |
| T-skew | leaf-max | Q4 count | P+A2(K=2048) | 8.12 / 9.39 | 42.28 / 44.83 | p99 ≤ 56.04 | ✅ |
| T-skew | leaf-none | Q4 count | P+A2(K=2048) | 0.92 / 1.19 | 42.28 / 44.83 | p99 ≤ 56.04 | ✅ |
