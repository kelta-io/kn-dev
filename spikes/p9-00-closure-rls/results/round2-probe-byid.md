# Round 2: E2 F1, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q7 get in reach | B | 0.27 / 0.38 | 0.27 / 0.38 |  |  |
| T-bal | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-bal | root | Q8 insert | B | 0.28 / 0.33 | 0.28 / 0.33 |  |  |
| T-bal | root | Q8 update amount | B | 0.54 / 0.65 | 0.54 / 0.65 |  |  |
| T-bal | root | Q8 update node | B | 0.53 / 0.67 | 0.53 / 0.67 |  |  |
| T-skew | root | Q7 get in reach | B | 0.25 / 0.34 | 0.25 / 0.34 |  |  |
| T-skew | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-skew | root | Q8 insert | B | 0.28 / 0.35 | 0.28 / 0.35 |  |  |
| T-skew | root | Q8 update amount | B | 0.55 / 0.90 | 0.55 / 0.90 |  |  |
| T-skew | root | Q8 update node | B | 0.53 / 0.61 | 0.53 / 0.61 |  |  |
| T-bal | root | Q7 get in reach | P+A2(K=2048) | 0.26 / 0.36 | 0.27 / 0.38 | p99 ≤ 0.66 | ✅ |
| T-bal | mid | Q7 get in reach | P+A2(K=2048) | 0.36 / 0.43 | 0.27 / 0.38 | p99 ≤ 0.66 | ✅ |
| T-bal | leaf | Q7 get in reach | P+A2(K=2048) | 0.27 / 0.34 | 0.27 / 0.38 | p99 ≤ 0.66 | ✅ |
| T-bal | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-bal | mid | Q7 get out of reach | P+A2(K=2048) | 0.35 / 0.41 | n/a |  |  |
| T-bal | leaf | Q7 get out of reach | P+A2(K=2048) | 0.26 / 0.33 | n/a |  |  |
| T-bal | root | Q8 insert | P+A2(K=2048) | 0.29 / 0.38 | 0.28 / 0.33 | p99 ≤ 0.83 | ✅ |
| T-bal | mid | Q8 insert | P+A2(K=2048) | 0.40 / 0.47 | 0.28 / 0.33 | p99 ≤ 0.83 | ✅ |
| T-bal | leaf | Q8 insert | P+A2(K=2048) | 0.30 / 0.37 | 0.28 / 0.33 | p99 ≤ 0.83 | ✅ |
| T-bal | root | Q8 update amount | P+A2(K=2048) | 0.56 / 1.23 | 0.54 / 0.65 | p99 ≤ 1.15 | ❌ |
| T-bal | mid | Q8 update amount | P+A2(K=2048) | 0.87 / 1.51 | 0.54 / 0.65 | p99 ≤ 1.15 | ❌ |
| T-bal | leaf | Q8 update amount | P+A2(K=2048) | 0.59 / 1.10 | 0.54 / 0.65 | p99 ≤ 1.15 | ✅ |
| T-bal | root | Q8 update node | P+A2(K=2048) | 0.53 / 0.91 | 0.53 / 0.67 | p99 ≤ 1.17 | ✅ |
| T-bal | mid | Q8 update node | P+A2(K=2048) | 0.84 / 1.41 | 0.53 / 0.67 | p99 ≤ 1.17 | ❌ |
| T-bal | leaf | Q8 update node | P+A2(K=2048) | 0.56 / 1.10 | 0.53 / 0.67 | p99 ≤ 1.17 | ✅ |
| T-skew | root | Q7 get in reach | P+A2(K=2048) | 0.24 / 0.42 | 0.25 / 0.34 | p99 ≤ 0.60 | ✅ |
| T-skew | mid-heavy | Q7 get in reach | P+A2(K=2048) | 0.76 / 1.02 | 0.25 / 0.34 | p99 ≤ 0.60 | ❌ |
| T-skew | mid-light | Q7 get in reach | P+A2(K=2048) | 0.27 / 0.53 | 0.25 / 0.34 | p99 ≤ 0.60 | ✅ |
| T-skew | leaf-max | Q7 get in reach | P+A2(K=2048) | 0.25 / 0.40 | 0.25 / 0.34 | p99 ≤ 0.60 | ✅ |
| T-skew | leaf-none | Q7 get in reach | P+A2(K=2048) | n/a | 0.25 / 0.34 |  |  |
| T-skew | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-skew | mid-heavy | Q7 get out of reach | P+A2(K=2048) | 0.74 / 0.97 | n/a |  |  |
| T-skew | mid-light | Q7 get out of reach | P+A2(K=2048) | 0.26 / 0.44 | n/a |  |  |
| T-skew | leaf-max | Q7 get out of reach | P+A2(K=2048) | 0.24 / 0.35 | n/a |  |  |
| T-skew | leaf-none | Q7 get out of reach | P+A2(K=2048) | 0.24 / 0.34 | n/a |  |  |
| T-skew | root | Q8 insert | P+A2(K=2048) | 0.30 / 0.57 | 0.28 / 0.35 | p99 ≤ 0.85 | ✅ |
| T-skew | mid-heavy | Q8 insert | P+A2(K=2048) | 0.82 / 1.32 | 0.28 / 0.35 | p99 ≤ 0.85 | ❌ |
| T-skew | mid-light | Q8 insert | P+A2(K=2048) | 0.33 / 0.55 | 0.28 / 0.35 | p99 ≤ 0.85 | ✅ |
| T-skew | leaf-max | Q8 insert | P+A2(K=2048) | 0.31 / 0.65 | 0.28 / 0.35 | p99 ≤ 0.85 | ✅ |
| T-skew | leaf-none | Q8 insert | P+A2(K=2048) | 0.31 / 0.73 | 0.28 / 0.35 | p99 ≤ 0.85 | ✅ |
| T-skew | root | Q8 update amount | P+A2(K=2048) | 0.56 / 1.03 | 0.55 / 0.90 | p99 ≤ 1.40 | ✅ |
| T-skew | mid-heavy | Q8 update amount | P+A2(K=2048) | 2.07 / 2.94 | 0.55 / 0.90 | p99 ≤ 1.40 | ❌ |
| T-skew | mid-light | Q8 update amount | P+A2(K=2048) | 0.65 / 0.86 | 0.55 / 0.90 | p99 ≤ 1.40 | ✅ |
| T-skew | leaf-max | Q8 update amount | P+A2(K=2048) | 0.59 / 0.85 | 0.55 / 0.90 | p99 ≤ 1.40 | ✅ |
| T-skew | leaf-none | Q8 update amount | P+A2(K=2048) | n/a | 0.55 / 0.90 |  |  |
| T-skew | root | Q8 update node | P+A2(K=2048) | 0.66 / 0.82 | 0.53 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | mid-heavy | Q8 update node | P+A2(K=2048) | 2.12 / 2.66 | 0.53 / 0.61 | p99 ≤ 1.11 | ❌ |
| T-skew | mid-light | Q8 update node | P+A2(K=2048) | 0.74 / 1.30 | 0.53 / 0.61 | p99 ≤ 1.11 | ❌ |
| T-skew | leaf-max | Q8 update node | P+A2(K=2048) | 0.68 / 0.90 | 0.53 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | leaf-none | Q8 update node | P+A2(K=2048) | n/a | 0.53 / 0.61 |  |  |
