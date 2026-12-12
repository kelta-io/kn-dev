# Round 2: E2 F1, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q7 get in reach | B | 0.26 / 0.42 | 0.26 / 0.42 |  |  |
| T-bal | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-bal | root | Q8 insert | B | 0.29 / 0.54 | 0.29 / 0.54 |  |  |
| T-bal | root | Q8 update amount | B | 0.55 / 0.80 | 0.55 / 0.80 |  |  |
| T-bal | root | Q8 update node | B | 0.56 / 0.70 | 0.56 / 0.70 |  |  |
| T-skew | root | Q7 get in reach | B | 0.26 / 0.30 | 0.26 / 0.30 |  |  |
| T-skew | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-skew | root | Q8 insert | B | 0.26 / 0.47 | 0.26 / 0.47 |  |  |
| T-skew | root | Q8 update amount | B | 0.50 / 0.68 | 0.50 / 0.68 |  |  |
| T-skew | root | Q8 update node | B | 0.54 / 1.63 | 0.54 / 1.63 |  |  |
| T-bal | root | Q7 get in reach | P+A2(K=2048) | 0.24 / 0.36 | 0.26 / 0.42 | p99 ≤ 0.70 | ✅ |
| T-bal | mid | Q7 get in reach | P+A2(K=2048) | 0.86 / 1.82 | 0.26 / 0.42 | p99 ≤ 0.70 | ❌ |
| T-bal | leaf | Q7 get in reach | P+A2(K=2048) | 0.46 / 0.69 | 0.26 / 0.42 | p99 ≤ 0.70 | ✅ |
| T-bal | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-bal | mid | Q7 get out of reach | P+A2(K=2048) | 1.00 / 1.78 | n/a |  |  |
| T-bal | leaf | Q7 get out of reach | P+A2(K=2048) | 0.51 / 0.79 | n/a |  |  |
| T-bal | root | Q8 insert | P+A2(K=2048) | 0.30 / 0.37 | 0.29 / 0.54 | p99 ≤ 1.04 | ✅ |
| T-bal | mid | Q8 insert | P+A2(K=2048) | 0.95 / 1.38 | 0.29 / 0.54 | p99 ≤ 1.04 | ❌ |
| T-bal | leaf | Q8 insert | P+A2(K=2048) | 0.54 / 0.66 | 0.29 / 0.54 | p99 ≤ 1.04 | ✅ |
| T-bal | root | Q8 update amount | P+A2(K=2048) | 0.58 / 0.75 | 0.55 / 0.80 | p99 ≤ 1.30 | ✅ |
| T-bal | mid | Q8 update amount | P+A2(K=2048) | 1.61 / 2.57 | 0.55 / 0.80 | p99 ≤ 1.30 | ❌ |
| T-bal | leaf | Q8 update amount | P+A2(K=2048) | 0.84 / 1.13 | 0.55 / 0.80 | p99 ≤ 1.30 | ✅ |
| T-bal | root | Q8 update node | P+A2(K=2048) | 0.57 / 0.74 | 0.56 / 0.70 | p99 ≤ 1.20 | ✅ |
| T-bal | mid | Q8 update node | P+A2(K=2048) | 1.62 / 3.01 | 0.56 / 0.70 | p99 ≤ 1.20 | ❌ |
| T-bal | leaf | Q8 update node | P+A2(K=2048) | 0.84 / 1.20 | 0.56 / 0.70 | p99 ≤ 1.20 | ❌ |
| T-skew | root | Q7 get in reach | P+A2(K=2048) | 0.26 / 0.40 | 0.26 / 0.30 | p99 ≤ 0.57 | ✅ |
| T-skew | mid-heavy | Q7 get in reach | P+A2(K=2048) | 1.49 / 2.67 | 0.26 / 0.30 | p99 ≤ 0.57 | ❌ |
| T-skew | mid-light | Q7 get in reach | P+A2(K=2048) | 0.66 / 0.94 | 0.26 / 0.30 | p99 ≤ 0.57 | ❌ |
| T-skew | leaf-max | Q7 get in reach | P+A2(K=2048) | 0.51 / 0.63 | 0.26 / 0.30 | p99 ≤ 0.57 | ❌ |
| T-skew | leaf-none | Q7 get in reach | P+A2(K=2048) | n/a | 0.26 / 0.30 |  |  |
| T-skew | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-skew | mid-heavy | Q7 get out of reach | P+A2(K=2048) | 1.47 / 2.65 | n/a |  |  |
| T-skew | mid-light | Q7 get out of reach | P+A2(K=2048) | 0.65 / 0.81 | n/a |  |  |
| T-skew | leaf-max | Q7 get out of reach | P+A2(K=2048) | 0.51 / 0.66 | n/a |  |  |
| T-skew | leaf-none | Q7 get out of reach | P+A2(K=2048) | 0.51 / 0.59 | n/a |  |  |
| T-skew | root | Q8 insert | P+A2(K=2048) | 0.30 / 0.43 | 0.26 / 0.47 | p99 ≤ 0.97 | ✅ |
| T-skew | mid-heavy | Q8 insert | P+A2(K=2048) | 1.65 / 2.88 | 0.26 / 0.47 | p99 ≤ 0.97 | ❌ |
| T-skew | mid-light | Q8 insert | P+A2(K=2048) | 0.66 / 0.86 | 0.26 / 0.47 | p99 ≤ 0.97 | ✅ |
| T-skew | leaf-max | Q8 insert | P+A2(K=2048) | 0.54 / 0.71 | 0.26 / 0.47 | p99 ≤ 0.97 | ✅ |
| T-skew | leaf-none | Q8 insert | P+A2(K=2048) | 0.54 / 0.72 | 0.26 / 0.47 | p99 ≤ 0.97 | ✅ |
| T-skew | root | Q8 update amount | P+A2(K=2048) | 0.57 / 0.79 | 0.50 / 0.68 | p99 ≤ 1.18 | ✅ |
| T-skew | mid-heavy | Q8 update amount | P+A2(K=2048) | 2.72 / 4.40 | 0.50 / 0.68 | p99 ≤ 1.18 | ❌ |
| T-skew | mid-light | Q8 update amount | P+A2(K=2048) | 1.05 / 1.68 | 0.50 / 0.68 | p99 ≤ 1.18 | ❌ |
| T-skew | leaf-max | Q8 update amount | P+A2(K=2048) | 0.83 / 1.06 | 0.50 / 0.68 | p99 ≤ 1.18 | ✅ |
| T-skew | leaf-none | Q8 update amount | P+A2(K=2048) | n/a | 0.50 / 0.68 |  |  |
| T-skew | root | Q8 update node | P+A2(K=2048) | 0.56 / 0.70 | 0.54 / 1.63 | p99 ≤ 2.13 | ✅ |
| T-skew | mid-heavy | Q8 update node | P+A2(K=2048) | 2.82 / 4.47 | 0.54 / 1.63 | p99 ≤ 2.13 | ❌ |
| T-skew | mid-light | Q8 update node | P+A2(K=2048) | 1.04 / 1.32 | 0.54 / 1.63 | p99 ≤ 2.13 | ✅ |
| T-skew | leaf-max | Q8 update node | P+A2(K=2048) | 0.83 / 0.97 | 0.54 / 1.63 | p99 ≤ 2.13 | ✅ |
| T-skew | leaf-none | Q8 update node | P+A2(K=2048) | n/a | 0.54 / 1.63 |  |  |
