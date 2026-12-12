# Round 1: the policy forms under P on T-bal

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q1 page 1 | P E2 F1 | 0.41 / 0.62 | 0.41 / 0.62 |  |  |
| T-bal | root | Q1 page 20 | P E2 F1 | 2.33 / 2.89 | 2.33 / 2.89 |  |  |
| T-bal | root | Q1 cursor | P E2 F1 | 0.43 / 0.58 | 0.43 / 0.58 |  |  |
| T-bal | root | Q4 count | P E2 F1 | 26.42 / 27.35 | 26.42 / 27.35 |  |  |
| T-bal | root | Q4 count filtered | P E2 F1 | 38.63 / 42.39 | 38.63 / 42.39 |  |  |
| T-bal | root | Q5 aggregate | P E2 F1 | 100.88 / 105.56 | 100.88 / 105.56 |  |  |
| T-bal | root | Q1 page 1 | P E2 F1 | 0.43 / 0.70 | 0.41 / 0.62 | p50 ≤ 0.65, p99 ≤ 1.25 | ✅ |
| T-bal | mid | Q1 page 1 | P E2 F1 | 0.65 / 1.19 | 0.41 / 0.62 | p99 ≤ 5.62 | ✅ |
| T-bal | leaf | Q1 page 1 | P E2 F1 | 175.63 / 192.71 | 0.41 / 0.62 | p99 ≤ 5.62 | ❌ |
| T-bal | root | Q1 page 20 | P E2 F1 | 2.48 / 3.20 | 2.33 / 2.89 | p50 ≤ 2.76, p99 ≤ 3.97 | ✅ |
| T-bal | mid | Q1 page 20 | P E2 F1 | 5.70 / 8.66 | 2.33 / 2.89 | p99 ≤ 7.89 | ❌ |
| T-bal | leaf | Q1 page 20 | P E2 F1 | 473.71 / 503.60 | 2.33 / 2.89 | p99 ≤ 7.89 | ❌ |
| T-bal | root | Q1 cursor | P E2 F1 | 0.45 / 0.69 | 0.43 / 0.58 | p50 ≤ 0.67, p99 ≤ 1.20 | ✅ |
| T-bal | mid | Q1 cursor | P E2 F1 | 0.64 / 0.97 | 0.43 / 0.58 | p99 ≤ 5.58 | ✅ |
| T-bal | leaf | Q1 cursor | P E2 F1 | n/a | 0.43 / 0.58 |  |  |
| T-bal | root | Q4 count | P E2 F1 | 53.84 / 57.79 | 26.42 / 27.35 | p50 ≤ 29.26, p99 ≤ 33.32 | ❌ |
| T-bal | mid | Q4 count | P E2 F1 | 74.48 / 83.03 | 26.42 / 27.35 | p99 ≤ 34.19 | ❌ |
| T-bal | leaf | Q4 count | P E2 F1 | 56.37 / 59.85 | 26.42 / 27.35 | p99 ≤ 34.19 | ❌ |
| T-bal | root | Q4 count filtered | P E2 F1 | 32.32 / 36.64 | 38.63 / 42.39 | p50 ≤ 42.70, p99 ≤ 51.37 | ✅ |
| T-bal | mid | Q4 count filtered | P E2 F1 | 31.62 / 35.44 | 38.63 / 42.39 | p99 ≤ 52.98 | ✅ |
| T-bal | leaf | Q4 count filtered | P E2 F1 | 27.92 / 31.61 | 38.63 / 42.39 | p99 ≤ 52.98 | ✅ |
| T-bal | root | Q5 aggregate | P E2 F1 | 101.28 / 108.88 | 100.88 / 105.56 | p50 ≤ 111.17, p99 ≤ 127.17 | ✅ |
| T-bal | mid | Q5 aggregate | P E2 F1 | 77.55 / 81.60 | 100.88 / 105.56 | p99 ≤ 131.95 | ✅ |
| T-bal | leaf | Q5 aggregate | P E2 F1 | 49.86 / 55.53 | 100.88 / 105.56 | p99 ≤ 131.95 | ✅ |
| T-bal | root | Q1 page 1 | P E4 F1 | 0.44 / 0.81 | 0.40 / 0.64 | p50 ≤ 0.64, p99 ≤ 1.27 | ✅ |
| T-bal | mid | Q1 page 1 | P E4 F1 | 1.25 / 1.83 | 0.40 / 0.64 | p99 ≤ 5.64 | ✅ |
| T-bal | leaf | Q1 page 1 | P E4 F1 | 162.79 / 241.66 | 0.40 / 0.64 | p99 ≤ 5.64 | ❌ |
| T-bal | root | Q1 page 20 | P E4 F1 | 2.51 / 3.14 | 2.31 / 2.82 | p50 ≤ 2.74, p99 ≤ 3.89 | ✅ |
| T-bal | mid | Q1 page 20 | P E4 F1 | 16.85 / 20.58 | 2.31 / 2.82 | p99 ≤ 7.82 | ❌ |
| T-bal | leaf | Q1 page 20 | P E4 F1 | 419.76 / 479.36 | 2.31 / 2.82 | p99 ≤ 7.82 | ❌ |
| T-bal | root | Q1 cursor | P E4 F1 | 0.44 / 0.52 | 0.41 / 0.68 | p50 ≤ 0.66, p99 ≤ 1.31 | ✅ |
| T-bal | mid | Q1 cursor | P E4 F1 | 1.08 / 1.40 | 0.41 / 0.68 | p99 ≤ 5.68 | ✅ |
| T-bal | leaf | Q1 cursor | P E4 F1 | n/a | 0.41 / 0.68 |  |  |
| T-bal | root | Q4 count | P E4 F1 | 52.42 / 56.95 | 26.32 / 27.48 | p50 ≤ 29.15, p99 ≤ 33.48 | ❌ |
| T-bal | mid | Q4 count | P E4 F1 | 1280.13 / 1356.38 | 26.32 / 27.48 | p99 ≤ 34.35 | ❌ |
| T-bal | leaf | Q4 count | P E4 F1 | 51.74 / 53.78 | 26.32 / 27.48 | p99 ≤ 34.35 | ❌ |
| T-bal | root | Q4 count filtered | P E4 F1 | 32.72 / 35.45 | 37.93 / 40.79 | p50 ≤ 41.92, p99 ≤ 49.45 | ✅ |
| T-bal | mid | Q4 count filtered | P E4 F1 | 186.39 / 191.98 | 37.93 / 40.79 | p99 ≤ 50.99 | ❌ |
| T-bal | leaf | Q4 count filtered | P E4 F1 | 27.69 / 31.45 | 37.93 / 40.79 | p99 ≤ 50.99 | ✅ |
| T-bal | root | Q5 aggregate | P E4 F1 | 98.53 / 107.11 | 98.05 / 102.30 | p50 ≤ 108.05, p99 ≤ 123.27 | ✅ |
| T-bal | mid | Q5 aggregate | P E4 F1 | 1282.21 / 1305.00 | 98.05 / 102.30 | p99 ≤ 127.88 | ❌ |
| T-bal | leaf | Q5 aggregate | P E4 F1 | 45.93 / 51.52 | 98.05 / 102.30 | p99 ≤ 127.88 | ✅ |
