# Round 2: E2 F2, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q4 count | B | 26.15 / 27.55 | 26.15 / 27.55 |  |  |
| T-bal | root | Q5 aggregate | B | 103.71 / 107.02 | 103.71 / 107.02 |  |  |
| T-bal | root | Q8 insert | B | 0.28 / 0.47 | 0.28 / 0.47 |  |  |
| T-bal | root | Q8 update amount | B | 0.53 / 0.60 | 0.53 / 0.60 |  |  |
| T-bal | root | Q8 update node | B | 0.52 / 0.67 | 0.52 / 0.67 |  |  |
| T-skew | root | Q4 count | B | 26.05 / 27.63 | 26.05 / 27.63 |  |  |
| T-skew | root | Q5 aggregate | B | 101.27 / 105.52 | 101.27 / 105.52 |  |  |
| T-skew | root | Q8 insert | B | 0.27 / 0.32 | 0.27 / 0.32 |  |  |
| T-skew | root | Q8 update amount | B | 0.53 / 0.62 | 0.53 / 0.62 |  |  |
| T-skew | root | Q8 update node | B | 0.52 / 0.59 | 0.52 / 0.59 |  |  |
| T-bal | root | Q4 count | P+A2(K=2048) | 26.11 / 27.31 | 26.15 / 27.55 | p50 ≤ 28.96, p99 ≤ 33.56 | ✅ |
| T-bal | mid | Q4 count | P+A2(K=2048) | 9.99 / 11.14 | 26.15 / 27.55 | p99 ≤ 34.44 | ✅ |
| T-bal | leaf | Q4 count | P+A2(K=2048) | 1.07 / 1.34 | 26.15 / 27.55 | p99 ≤ 34.44 | ✅ |
| T-bal | root | Q5 aggregate | P+A2(K=2048) | 94.50 / 100.27 | 103.71 / 107.02 | p50 ≤ 114.28, p99 ≤ 128.92 | ✅ |
| T-bal | mid | Q5 aggregate | P+A2(K=2048) | 49.13 / 54.45 | 103.71 / 107.02 | p99 ≤ 133.77 | ✅ |
| T-bal | leaf | Q5 aggregate | P+A2(K=2048) | 1.15 / 1.73 | 103.71 / 107.02 | p99 ≤ 133.77 | ✅ |
| T-bal | root | Q8 insert | P+A2(K=2048) | 0.32 / 0.38 | 0.28 / 0.47 | p99 ≤ 0.97 | ✅ |
| T-bal | mid | Q8 insert | P+A2(K=2048) | 0.39 / 0.50 | 0.28 / 0.47 | p99 ≤ 0.97 | ✅ |
| T-bal | leaf | Q8 insert | P+A2(K=2048) | 0.30 / 0.42 | 0.28 / 0.47 | p99 ≤ 0.97 | ✅ |
| T-bal | root | Q8 update amount | P+A2(K=2048) | 0.61 / 0.71 | 0.53 / 0.60 | p99 ≤ 1.10 | ✅ |
| T-bal | mid | Q8 update amount | P+A2(K=2048) | 0.93 / 1.02 | 0.53 / 0.60 | p99 ≤ 1.10 | ✅ |
| T-bal | leaf | Q8 update amount | P+A2(K=2048) | 0.69 / 0.77 | 0.53 / 0.60 | p99 ≤ 1.10 | ✅ |
| T-bal | root | Q8 update node | P+A2(K=2048) | 0.62 / 0.91 | 0.52 / 0.67 | p99 ≤ 1.17 | ✅ |
| T-bal | mid | Q8 update node | P+A2(K=2048) | 0.94 / 1.28 | 0.52 / 0.67 | p99 ≤ 1.17 | ❌ |
| T-bal | leaf | Q8 update node | P+A2(K=2048) | 0.69 / 0.84 | 0.52 / 0.67 | p99 ≤ 1.17 | ✅ |
| T-skew | root | Q4 count | P+A2(K=2048) | 25.98 / 27.10 | 26.05 / 27.63 | p50 ≤ 28.85, p99 ≤ 33.66 | ✅ |
| T-skew | mid-heavy | Q4 count | P+A2(K=2048) | 119.60 / 133.99 | 26.05 / 27.63 | p99 ≤ 34.54 | ❌ |
| T-skew | mid-light | Q4 count | P+A2(K=2048) | 1.97 / 2.73 | 26.05 / 27.63 | p99 ≤ 34.54 | ✅ |
| T-skew | leaf-max | Q4 count | P+A2(K=2048) | 5.59 / 6.16 | 26.05 / 27.63 | p99 ≤ 34.54 | ✅ |
| T-skew | leaf-none | Q4 count | P+A2(K=2048) | 0.82 / 1.09 | 26.05 / 27.63 | p99 ≤ 34.54 | ✅ |
| T-skew | root | Q5 aggregate | P+A2(K=2048) | 97.58 / 102.84 | 101.27 / 105.52 | p50 ≤ 111.60, p99 ≤ 127.13 | ✅ |
| T-skew | mid-heavy | Q5 aggregate | P+A2(K=2048) | 158.15 / 167.55 | 101.27 / 105.52 | p99 ≤ 131.90 | ❌ |
| T-skew | mid-light | Q5 aggregate | P+A2(K=2048) | 6.05 / 10.85 | 101.27 / 105.52 | p99 ≤ 131.90 | ✅ |
| T-skew | leaf-max | Q5 aggregate | P+A2(K=2048) | 30.72 / 35.63 | 101.27 / 105.52 | p99 ≤ 131.90 | ✅ |
| T-skew | leaf-none | Q5 aggregate | P+A2(K=2048) | 0.89 / 1.22 | 101.27 / 105.52 | p99 ≤ 131.90 | ✅ |
| T-skew | root | Q8 insert | P+A2(K=2048) | 0.33 / 0.41 | 0.27 / 0.32 | p99 ≤ 0.82 | ✅ |
| T-skew | mid-heavy | Q8 insert | P+A2(K=2048) | 0.77 / 0.91 | 0.27 / 0.32 | p99 ≤ 0.82 | ❌ |
| T-skew | mid-light | Q8 insert | P+A2(K=2048) | 0.32 / 0.42 | 0.27 / 0.32 | p99 ≤ 0.82 | ✅ |
| T-skew | leaf-max | Q8 insert | P+A2(K=2048) | 0.30 / 0.43 | 0.27 / 0.32 | p99 ≤ 0.82 | ✅ |
| T-skew | leaf-none | Q8 insert | P+A2(K=2048) | 0.30 / 0.41 | 0.27 / 0.32 | p99 ≤ 0.82 | ✅ |
| T-skew | root | Q8 update amount | P+A2(K=2048) | 0.63 / 0.90 | 0.53 / 0.62 | p99 ≤ 1.12 | ✅ |
| T-skew | mid-heavy | Q8 update amount | P+A2(K=2048) | 2.00 / 2.29 | 0.53 / 0.62 | p99 ≤ 1.12 | ❌ |
| T-skew | mid-light | Q8 update amount | P+A2(K=2048) | 0.75 / 0.95 | 0.53 / 0.62 | p99 ≤ 1.12 | ✅ |
| T-skew | leaf-max | Q8 update amount | P+A2(K=2048) | 0.70 / 0.81 | 0.53 / 0.62 | p99 ≤ 1.12 | ✅ |
| T-skew | leaf-none | Q8 update amount | P+A2(K=2048) | n/a | 0.53 / 0.62 |  |  |
| T-skew | root | Q8 update node | P+A2(K=2048) | 0.62 / 0.74 | 0.52 / 0.59 | p99 ≤ 1.09 | ✅ |
| T-skew | mid-heavy | Q8 update node | P+A2(K=2048) | 1.99 / 2.30 | 0.52 / 0.59 | p99 ≤ 1.09 | ❌ |
| T-skew | mid-light | Q8 update node | P+A2(K=2048) | 0.74 / 0.87 | 0.52 / 0.59 | p99 ≤ 1.09 | ✅ |
| T-skew | leaf-max | Q8 update node | P+A2(K=2048) | 0.69 / 0.79 | 0.52 / 0.59 | p99 ≤ 1.09 | ✅ |
| T-skew | leaf-none | Q8 update node | P+A2(K=2048) | n/a | 0.52 / 0.59 |  |  |
