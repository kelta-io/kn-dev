# Round 2: E2 F2, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q4 count | P+A2(K=2048) | 43.11 / 46.51 | n/a |  |  |
| T-bal | mid | Q4 count | P+A2(K=2048) | 13.81 / 15.77 | n/a |  |  |
| T-bal | leaf | Q4 count | P+A2(K=2048) | 1.16 / 1.38 | n/a |  |  |
| T-bal | root | Q5 aggregate | P+A2(K=2048) | 116.58 / 133.55 | n/a |  |  |
| T-bal | mid | Q5 aggregate | P+A2(K=2048) | 49.83 / 55.15 | n/a |  |  |
| T-bal | leaf | Q5 aggregate | P+A2(K=2048) | 1.35 / 1.71 | n/a |  |  |
| T-skew | root | Q4 count | P+A2(K=2048) | 44.09 / 47.61 | n/a |  |  |
| T-skew | mid-heavy | Q4 count | P+A2(K=2048) | 127.62 / 131.92 | n/a |  |  |
| T-skew | mid-light | Q4 count | P+A2(K=2048) | 2.47 / 2.95 | n/a |  |  |
| T-skew | leaf-max | Q4 count | P+A2(K=2048) | 8.15 / 8.98 | n/a |  |  |
| T-skew | leaf-none | Q4 count | P+A2(K=2048) | 0.87 / 1.16 | n/a |  |  |
| T-skew | root | Q5 aggregate | P+A2(K=2048) | 119.29 / 140.59 | n/a |  |  |
| T-skew | mid-heavy | Q5 aggregate | P+A2(K=2048) | 173.92 / 178.65 | n/a |  |  |
| T-skew | mid-light | Q5 aggregate | P+A2(K=2048) | 7.04 / 11.57 | n/a |  |  |
| T-skew | leaf-max | Q5 aggregate | P+A2(K=2048) | 32.55 / 37.91 | n/a |  |  |
| T-skew | leaf-none | Q5 aggregate | P+A2(K=2048) | 0.96 / 1.20 | n/a |  |  |
| T-bal | root | Q4 count | B | 42.46 / 45.83 | 42.46 / 45.83 |  |  |
| T-bal | root | Q5 aggregate | B | 124.23 / 135.34 | 124.23 / 135.34 |  |  |
| T-skew | root | Q4 count | B | 43.53 / 46.00 | 43.53 / 46.00 |  |  |
| T-skew | root | Q5 aggregate | B | 121.47 / 135.24 | 121.47 / 135.24 |  |  |
