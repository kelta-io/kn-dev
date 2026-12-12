# Round 2: E2 F2, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q1 page 20 | B | 2.51 / 3.68 | 2.51 / 3.68 |  |  |
| T-bal | root | Q3 filter | B | 39.35 / 49.19 | 39.35 / 49.19 |  |  |
| T-bal | root | Q4 count | B | 29.50 / 32.26 | 29.50 / 32.26 |  |  |
| T-bal | root | Q4 count filtered | B | 38.20 / 45.09 | 38.20 / 45.09 |  |  |
| T-bal | root | Q5 aggregate | B | 96.41 / 100.84 | 96.41 / 100.84 |  |  |
| T-bal | root | Q6 search S1 | B | 1850.06 / 1876.65 | 1850.06 / 1876.65 |  |  |
| T-bal | root | Q6 search S2 | B | 1838.68 / 1858.39 | 1838.68 / 1858.39 |  |  |
| T-bal | root | Q7 get in reach | B | 0.25 / 0.31 | 0.25 / 0.31 |  |  |
| T-skew | root | Q1 page 20 | B | 2.54 / 2.92 | 2.54 / 2.92 |  |  |
| T-skew | root | Q3 filter | B | 35.34 / 39.90 | 35.34 / 39.90 |  |  |
| T-skew | root | Q4 count | B | 29.27 / 34.33 | 29.27 / 34.33 |  |  |
| T-skew | root | Q4 count filtered | B | 34.37 / 39.47 | 34.37 / 39.47 |  |  |
| T-skew | root | Q5 aggregate | B | 94.32 / 100.37 | 94.32 / 100.37 |  |  |
| T-skew | root | Q6 search S1 | B | 1848.92 / 1873.86 | 1848.92 / 1873.86 |  |  |
| T-skew | root | Q6 search S2 | B | 2274.60 / 2309.10 | 2274.60 / 2309.10 |  |  |
| T-skew | root | Q7 get in reach | B | 0.25 / 0.37 | 0.25 / 0.37 |  |  |
| T-bal | root | Q1 page 20 | P+A2(K=2048) | 2.82 / 3.26 | 2.51 / 3.68 | p50 ≤ 2.97, p99 ≤ 4.92 | ✅ |
| T-bal | mid | Q1 page 20 | P+A2(K=2048) | 6.37 / 7.81 | 2.51 / 3.68 | p99 ≤ 8.68 | ✅ |
| T-bal | leaf | Q1 page 20 | P+A2(K=2048) | 1.38 / 1.63 | 2.51 / 3.68 | p99 ≤ 8.68 | ✅ |
| T-bal | root | Q3 filter | P+A2(K=2048) | 32.17 / 36.30 | 39.35 / 49.19 | p50 ≤ 43.49, p99 ≤ 59.52 | ✅ |
| T-bal | mid | Q3 filter | P+A2(K=2048) | 32.83 / 36.24 | 39.35 / 49.19 | p99 ≤ 73.78 | ✅ |
| T-bal | leaf | Q3 filter | P+A2(K=2048) | 1.26 / 1.70 | 39.35 / 49.19 | p99 ≤ 73.78 | ✅ |
| T-bal | root | Q4 count | P+A2(K=2048) | 42.94 / 47.50 | 29.50 / 32.26 | p50 ≤ 32.65, p99 ≤ 39.21 | ❌ |
| T-bal | mid | Q4 count | P+A2(K=2048) | 13.55 / 15.35 | 29.50 / 32.26 | p99 ≤ 40.33 | ✅ |
| T-bal | leaf | Q4 count | P+A2(K=2048) | 1.12 / 2.11 | 29.50 / 32.26 | p99 ≤ 40.33 | ✅ |
| T-bal | root | Q4 count filtered | P+A2(K=2048) | 35.10 / 39.55 | 38.20 / 45.09 | p50 ≤ 42.22, p99 ≤ 54.61 | ✅ |
| T-bal | mid | Q4 count filtered | P+A2(K=2048) | 36.39 / 41.52 | 38.20 / 45.09 | p99 ≤ 56.36 | ✅ |
| T-bal | leaf | Q4 count filtered | P+A2(K=2048) | 1.20 / 1.59 | 38.20 / 45.09 | p99 ≤ 56.36 | ✅ |
| T-bal | root | Q5 aggregate | P+A2(K=2048) | 116.81 / 133.67 | 96.41 / 100.84 | p50 ≤ 106.25, p99 ≤ 121.51 | ❌ |
| T-bal | mid | Q5 aggregate | P+A2(K=2048) | 49.97 / 54.52 | 96.41 / 100.84 | p99 ≤ 126.05 | ✅ |
| T-bal | leaf | Q5 aggregate | P+A2(K=2048) | 1.14 / 1.62 | 96.41 / 100.84 | p99 ≤ 126.05 | ✅ |
| T-bal | root | Q6 search S1 | P+A2(K=2048) | 2276.69 / 2311.69 | 1850.06 / 1876.65 | p50 ≤ 2035.27, p99 ≤ 2252.48 | ❌ |
| T-bal | mid | Q6 search S1 | P+A2(K=2048) | 551.02 / 573.49 | 1850.06 / 1876.65 | p99 ≤ 2814.97 | ✅ |
| T-bal | leaf | Q6 search S1 | P+A2(K=2048) | 2.06 / 3.48 | 1850.06 / 1876.65 | p99 ≤ 2814.97 | ✅ |
| T-bal | root | Q6 search S2 | P+A2(K=2048) | 2276.44 / 2306.49 | 1838.68 / 1858.39 | p50 ≤ 2022.75, p99 ≤ 2230.57 | ❌ |
| T-bal | mid | Q6 search S2 | P+A2(K=2048) | 431.22 / 450.16 | 1838.68 / 1858.39 | p99 ≤ 2787.59 | ✅ |
| T-bal | leaf | Q6 search S2 | P+A2(K=2048) | 150.80 / 174.90 | 1838.68 / 1858.39 | p99 ≤ 2787.59 | ✅ |
| T-bal | root | Q7 get in reach | P+A2(K=2048) | 0.27 / 0.36 | 0.25 / 0.31 | p99 ≤ 0.57 | ✅ |
| T-bal | mid | Q7 get in reach | P+A2(K=2048) | 0.39 / 0.49 | 0.25 / 0.31 | p99 ≤ 0.57 | ✅ |
| T-bal | leaf | Q7 get in reach | P+A2(K=2048) | 0.30 / 0.36 | 0.25 / 0.31 | p99 ≤ 0.57 | ✅ |
| T-skew | root | Q1 page 20 | P+A2(K=2048) | 2.92 / 3.46 | 2.54 / 2.92 | p50 ≤ 3.00, p99 ≤ 4.01 | ✅ |
| T-skew | mid-heavy | Q1 page 20 | P+A2(K=2048) | 5.43 / 6.82 | 2.54 / 2.92 | p99 ≤ 7.92 | ✅ |
| T-skew | mid-light | Q1 page 20 | P+A2(K=2048) | 47.97 / 57.99 | 2.54 / 2.92 | p99 ≤ 7.92 | ❌ |
| T-skew | leaf-max | Q1 page 20 | P+A2(K=2048) | 7.14 / 10.47 | 2.54 / 2.92 | p99 ≤ 7.92 | ❌ |
| T-skew | leaf-none | Q1 page 20 | P+A2(K=2048) | 0.86 / 1.39 | 2.54 / 2.92 | p99 ≤ 7.92 | ✅ |
| T-skew | root | Q3 filter | P+A2(K=2048) | 30.58 / 36.60 | 35.34 / 39.90 | p50 ≤ 39.08, p99 ≤ 48.38 | ✅ |
| T-skew | mid-heavy | Q3 filter | P+A2(K=2048) | 37.22 / 43.21 | 35.34 / 39.90 | p99 ≤ 59.85 | ✅ |
| T-skew | mid-light | Q3 filter | P+A2(K=2048) | 6.89 / 10.34 | 35.34 / 39.90 | p99 ≤ 59.85 | ✅ |
| T-skew | leaf-max | Q3 filter | P+A2(K=2048) | 25.86 / 30.70 | 35.34 / 39.90 | p99 ≤ 59.85 | ✅ |
| T-skew | leaf-none | Q3 filter | P+A2(K=2048) | 0.94 / 1.16 | 35.34 / 39.90 | p99 ≤ 59.85 | ✅ |
| T-skew | root | Q4 count | P+A2(K=2048) | 44.19 / 49.33 | 29.27 / 34.33 | p50 ≤ 32.40, p99 ≤ 41.70 | ❌ |
| T-skew | mid-heavy | Q4 count | P+A2(K=2048) | 118.95 / 123.20 | 29.27 / 34.33 | p99 ≤ 42.91 | ❌ |
| T-skew | mid-light | Q4 count | P+A2(K=2048) | 2.22 / 3.06 | 29.27 / 34.33 | p99 ≤ 42.91 | ✅ |
| T-skew | leaf-max | Q4 count | P+A2(K=2048) | 7.07 / 8.12 | 29.27 / 34.33 | p99 ≤ 42.91 | ✅ |
| T-skew | leaf-none | Q4 count | P+A2(K=2048) | 0.82 / 1.03 | 29.27 / 34.33 | p99 ≤ 42.91 | ✅ |
| T-skew | root | Q4 count filtered | P+A2(K=2048) | 29.48 / 34.47 | 34.37 / 39.47 | p50 ≤ 38.01, p99 ≤ 47.86 | ✅ |
| T-skew | mid-heavy | Q4 count filtered | P+A2(K=2048) | 36.07 / 41.51 | 34.37 / 39.47 | p99 ≤ 49.34 | ✅ |
| T-skew | mid-light | Q4 count filtered | P+A2(K=2048) | 6.77 / 10.08 | 34.37 / 39.47 | p99 ≤ 49.34 | ✅ |
| T-skew | leaf-max | Q4 count filtered | P+A2(K=2048) | 26.20 / 30.53 | 34.37 / 39.47 | p99 ≤ 49.34 | ✅ |
| T-skew | leaf-none | Q4 count filtered | P+A2(K=2048) | 0.91 / 1.18 | 34.37 / 39.47 | p99 ≤ 49.34 | ✅ |
| T-skew | root | Q5 aggregate | P+A2(K=2048) | 119.19 / 136.32 | 94.32 / 100.37 | p50 ≤ 103.95, p99 ≤ 120.95 | ❌ |
| T-skew | mid-heavy | Q5 aggregate | P+A2(K=2048) | 173.86 / 178.90 | 94.32 / 100.37 | p99 ≤ 125.46 | ❌ |
| T-skew | mid-light | Q5 aggregate | P+A2(K=2048) | 6.29 / 10.20 | 94.32 / 100.37 | p99 ≤ 125.46 | ✅ |
| T-skew | leaf-max | Q5 aggregate | P+A2(K=2048) | 32.16 / 37.77 | 94.32 / 100.37 | p99 ≤ 125.46 | ✅ |
| T-skew | leaf-none | Q5 aggregate | P+A2(K=2048) | 0.90 / 1.16 | 94.32 / 100.37 | p99 ≤ 125.46 | ✅ |
| T-skew | root | Q6 search S1 | P+A2(K=2048) | 2274.62 / 2301.47 | 1848.92 / 1873.86 | p50 ≤ 2034.01, p99 ≤ 2249.13 | ❌ |
| T-skew | mid-heavy | Q6 search S1 | P+A2(K=2048) | 3347.55 / 3410.06 | 1848.92 / 1873.86 | p99 ≤ 2810.79 | ❌ |
| T-skew | mid-light | Q6 search S1 | P+A2(K=2048) | 38.21 / 56.24 | 1848.92 / 1873.86 | p99 ≤ 2810.79 | ✅ |
| T-skew | leaf-max | Q6 search S1 | P+A2(K=2048) | 352.78 / 371.55 | 1848.92 / 1873.86 | p99 ≤ 2810.79 | ✅ |
| T-skew | leaf-none | Q6 search S1 | P+A2(K=2048) | 0.97 / 1.28 | 1848.92 / 1873.86 | p99 ≤ 2810.79 | ✅ |
| T-skew | root | Q6 search S2 | P+A2(K=2048) | 2275.93 / 2299.83 | 2274.60 / 2309.10 | p50 ≤ 2502.26, p99 ≤ 2771.42 | ✅ |
| T-skew | mid-heavy | Q6 search S2 | P+A2(K=2048) | 1718.45 / 1739.12 | 2274.60 / 2309.10 | p99 ≤ 3463.65 | ✅ |
| T-skew | mid-light | Q6 search S2 | P+A2(K=2048) | 198.48 / 230.22 | 2274.60 / 2309.10 | p99 ≤ 3463.65 | ✅ |
| T-skew | leaf-max | Q6 search S2 | P+A2(K=2048) | 310.86 / 334.51 | 2274.60 / 2309.10 | p99 ≤ 3463.65 | ✅ |
| T-skew | leaf-none | Q6 search S2 | P+A2(K=2048) | 146.24 / 154.65 | 2274.60 / 2309.10 | p99 ≤ 3463.65 | ✅ |
| T-skew | root | Q7 get in reach | P+A2(K=2048) | 0.27 / 0.46 | 0.25 / 0.37 | p99 ≤ 0.64 | ✅ |
| T-skew | mid-heavy | Q7 get in reach | P+A2(K=2048) | 0.80 / 1.02 | 0.25 / 0.37 | p99 ≤ 0.64 | ❌ |
| T-skew | mid-light | Q7 get in reach | P+A2(K=2048) | 0.32 / 0.40 | 0.25 / 0.37 | p99 ≤ 0.64 | ✅ |
| T-skew | leaf-max | Q7 get in reach | P+A2(K=2048) | 0.30 / 0.42 | 0.25 / 0.37 | p99 ≤ 0.64 | ✅ |
| T-skew | leaf-none | Q7 get in reach | P+A2(K=2048) | n/a | 0.25 / 0.37 |  |  |
