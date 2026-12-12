# Round 2: E2 F2, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q4 count | B | 41.78 / 45.40 | 41.78 / 45.40 |  |  |
| T-bal | root | Q5 aggregate | B | 122.67 / 128.90 | 122.67 / 128.90 |  |  |
| T-skew | root | Q4 count | B | 43.32 / 47.30 | 43.32 / 47.30 |  |  |
| T-skew | root | Q5 aggregate | B | 122.67 / 127.37 | 122.67 / 127.37 |  |  |
| T-bal | root | Q4 count | P+A2(K=2048) | 42.61 / 46.20 | 41.78 / 45.40 | p50 ≤ 46.16, p99 ≤ 54.98 | ✅ |
| T-bal | mid | Q4 count | P+A2(K=2048) | 13.88 / 15.82 | 41.78 / 45.40 | p99 ≤ 56.75 | ✅ |
| T-bal | leaf | Q4 count | P+A2(K=2048) | 1.13 / 1.33 | 41.78 / 45.40 | p99 ≤ 56.75 | ✅ |
| T-bal | root | Q5 aggregate | P+A2(K=2048) | 116.28 / 134.69 | 122.67 / 128.90 | p50 ≤ 135.14, p99 ≤ 155.18 | ✅ |
| T-bal | mid | Q5 aggregate | P+A2(K=2048) | 49.52 / 54.04 | 122.67 / 128.90 | p99 ≤ 161.13 | ✅ |
| T-bal | leaf | Q5 aggregate | P+A2(K=2048) | 1.35 / 2.01 | 122.67 / 128.90 | p99 ≤ 161.13 | ✅ |
| T-skew | root | Q4 count | P+A2(K=2048) | 43.90 / 47.71 | 43.32 / 47.30 | p50 ≤ 47.86, p99 ≤ 57.26 | ✅ |
| T-skew | mid-heavy | Q4 count | P+A2(K=2048) | 127.76 / 133.23 | 43.32 / 47.30 | p99 ≤ 59.13 | ❌ |
| T-skew | mid-light | Q4 count | P+A2(K=2048) | 2.50 / 3.12 | 43.32 / 47.30 | p99 ≤ 59.13 | ✅ |
| T-skew | leaf-max | Q4 count | P+A2(K=2048) | 8.17 / 9.17 | 43.32 / 47.30 | p99 ≤ 59.13 | ✅ |
| T-skew | leaf-none | Q4 count | P+A2(K=2048) | 0.87 / 1.12 | 43.32 / 47.30 | p99 ≤ 59.13 | ✅ |
| T-skew | root | Q5 aggregate | P+A2(K=2048) | 118.97 / 139.99 | 122.67 / 127.37 | p50 ≤ 135.14, p99 ≤ 153.34 | ✅ |
| T-skew | mid-heavy | Q5 aggregate | P+A2(K=2048) | 174.34 / 180.57 | 122.67 / 127.37 | p99 ≤ 159.21 | ❌ |
| T-skew | mid-light | Q5 aggregate | P+A2(K=2048) | 6.85 / 10.75 | 122.67 / 127.37 | p99 ≤ 159.21 | ✅ |
| T-skew | leaf-max | Q5 aggregate | P+A2(K=2048) | 32.70 / 38.08 | 122.67 / 127.37 | p99 ≤ 159.21 | ✅ |
| T-skew | leaf-none | Q5 aggregate | P+A2(K=2048) | 0.97 / 1.23 | 122.67 / 127.37 | p99 ≤ 159.21 | ✅ |
