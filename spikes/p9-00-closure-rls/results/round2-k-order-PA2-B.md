# Round 2: E2 F2, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q4 count | P+A2(K=2048) | 34.14 / 42.40 | n/a |  |  |
| T-bal | mid | Q4 count | P+A2(K=2048) | 13.66 / 15.34 | n/a |  |  |
| T-bal | leaf | Q4 count | P+A2(K=2048) | 0.91 / 1.22 | n/a |  |  |
| T-skew | root | Q4 count | P+A2(K=2048) | 35.39 / 43.26 | n/a |  |  |
| T-skew | mid-heavy | Q4 count | P+A2(K=2048) | 126.74 / 136.66 | n/a |  |  |
| T-skew | mid-light | Q4 count | P+A2(K=2048) | 2.48 / 3.03 | n/a |  |  |
| T-skew | leaf-max | Q4 count | P+A2(K=2048) | 8.08 / 9.01 | n/a |  |  |
| T-skew | leaf-none | Q4 count | P+A2(K=2048) | 0.90 / 1.14 | n/a |  |  |
| T-bal | root | Q4 count | B | 42.28 / 45.06 | 42.28 / 45.06 |  |  |
| T-skew | root | Q4 count | B | 43.03 / 46.43 | 43.03 / 46.43 |  |  |
