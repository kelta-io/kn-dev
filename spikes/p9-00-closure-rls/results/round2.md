# Round 2: E2 F1, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q1 page 1 | B | 0.39 / 0.64 | 0.39 / 0.64 |  |  |
| T-bal | root | Q1 page 20 | B | 2.30 / 2.63 | 2.30 / 2.63 |  |  |
| T-bal | root | Q1 cursor | B | 0.41 / 0.59 | 0.41 / 0.59 |  |  |
| T-bal | root | Q2 -amount | B | 0.41 / 0.68 | 0.41 / 0.68 |  |  |
| T-bal | root | Q3 filter | B | 57.79 / 86.30 | 57.79 / 86.30 |  |  |
| T-bal | root | Q4 count | B | 26.14 / 27.94 | 26.14 / 27.94 |  |  |
| T-bal | root | Q4 count filtered | B | 37.57 / 41.18 | 37.57 / 41.18 |  |  |
| T-bal | root | Q5 aggregate | B | 96.32 / 99.71 | 96.32 / 99.71 |  |  |
| T-bal | root | Q6 search S1 | B | 1850.37 / 1865.08 | 1850.37 / 1865.08 |  |  |
| T-bal | root | Q6 search S2 | B | 1848.12 / 1869.84 | 1848.12 / 1869.84 |  |  |
| T-bal | root | Q7 get in reach | B | 0.25 / 0.39 | 0.25 / 0.39 |  |  |
| T-bal | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-bal | root | Q8 insert | B | 0.27 / 0.38 | 0.27 / 0.38 |  |  |
| T-bal | root | Q8 update amount | B | 0.54 / 0.62 | 0.54 / 0.62 |  |  |
| T-bal | root | Q8 update node | B | 0.54 / 0.76 | 0.54 / 0.76 |  |  |
| T-skew | root | Q1 page 1 | B | 0.39 / 0.64 | 0.39 / 0.64 |  |  |
| T-skew | root | Q1 page 20 | B | 2.27 / 2.58 | 2.27 / 2.58 |  |  |
| T-skew | root | Q1 cursor | B | 0.41 / 0.61 | 0.41 / 0.61 |  |  |
| T-skew | root | Q2 -amount | B | 0.40 / 0.62 | 0.40 / 0.62 |  |  |
| T-skew | root | Q3 filter | B | 57.66 / 84.02 | 57.66 / 84.02 |  |  |
| T-skew | root | Q4 count | B | 40.36 / 41.97 | 40.36 / 41.97 |  |  |
| T-skew | root | Q4 count filtered | B | 34.44 / 37.96 | 34.44 / 37.96 |  |  |
| T-skew | root | Q5 aggregate | B | 118.82 / 124.04 | 118.82 / 124.04 |  |  |
| T-skew | root | Q6 search S1 | B | 2290.40 / 2296.83 | 2290.40 / 2296.83 |  |  |
| T-skew | root | Q6 search S2 | B | 2286.65 / 2307.54 | 2286.65 / 2307.54 |  |  |
| T-skew | root | Q7 get in reach | B | 0.25 / 0.30 | 0.25 / 0.30 |  |  |
| T-skew | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-skew | root | Q8 insert | B | 0.27 / 0.32 | 0.27 / 0.32 |  |  |
| T-skew | root | Q8 update amount | B | 0.52 / 0.64 | 0.52 / 0.64 |  |  |
| T-skew | root | Q8 update node | B | 0.53 / 0.64 | 0.53 / 0.64 |  |  |
| T-bal | root | Q1 page 1 | P+A2(K=2048) | 0.44 / 0.75 | 0.39 / 0.64 | p50 ≤ 0.63, p99 ≤ 1.27 | ✅ |
| T-bal | mid | Q1 page 1 | P+A2(K=2048) | 1.56 / 2.27 | 0.39 / 0.64 | p99 ≤ 5.64 | ✅ |
| T-bal | leaf | Q1 page 1 | P+A2(K=2048) | 0.93 / 1.24 | 0.39 / 0.64 | p99 ≤ 5.64 | ✅ |
| T-bal | root | Q1 page 20 | P+A2(K=2048) | 2.66 / 3.16 | 2.30 / 2.63 | p50 ≤ 2.73, p99 ≤ 3.65 | ✅ |
| T-bal | mid | Q1 page 20 | P+A2(K=2048) | 6.33 / 10.17 | 2.30 / 2.63 | p99 ≤ 7.63 | ❌ |
| T-bal | leaf | Q1 page 20 | P+A2(K=2048) | 0.95 / 1.24 | 2.30 / 2.63 | p99 ≤ 7.63 | ✅ |
| T-bal | root | Q1 cursor | P+A2(K=2048) | 0.45 / 0.73 | 0.41 / 0.59 | p50 ≤ 0.65, p99 ≤ 1.20 | ✅ |
| T-bal | mid | Q1 cursor | P+A2(K=2048) | 1.54 / 2.36 | 0.41 / 0.59 | p99 ≤ 5.59 | ✅ |
| T-bal | leaf | Q1 cursor | P+A2(K=2048) | n/a | 0.41 / 0.59 |  |  |
| T-bal | root | Q2 -amount | P+A2(K=2048) | 0.45 / 0.63 | 0.41 / 0.68 | p50 ≤ 0.65, p99 ≤ 1.32 | ✅ |
| T-bal | mid | Q2 -amount | P+A2(K=2048) | 1.54 / 2.41 | 0.41 / 0.68 | p99 ≤ 5.68 | ✅ |
| T-bal | leaf | Q2 -amount | P+A2(K=2048) | 0.93 / 1.21 | 0.41 / 0.68 | p99 ≤ 5.68 | ✅ |
| T-bal | root | Q3 filter | P+A2(K=2048) | 59.67 / 86.25 | 57.79 / 86.30 | p50 ≤ 63.77, p99 ≤ 104.06 | ✅ |
| T-bal | mid | Q3 filter | P+A2(K=2048) | 59.35 / 72.34 | 57.79 / 86.30 | p99 ≤ 129.45 | ✅ |
| T-bal | leaf | Q3 filter | P+A2(K=2048) | 0.61 / 0.87 | 57.79 / 86.30 | p99 ≤ 129.45 | ✅ |
| T-bal | root | Q4 count | P+A2(K=2048) | 60.15 / 63.60 | 26.14 / 27.94 | p50 ≤ 28.95, p99 ≤ 34.03 | ❌ |
| T-bal | mid | Q4 count | P+A2(K=2048) | 13.31 / 15.87 | 26.14 / 27.94 | p99 ≤ 34.92 | ✅ |
| T-bal | leaf | Q4 count | P+A2(K=2048) | 0.59 / 1.02 | 26.14 / 27.94 | p99 ≤ 34.92 | ✅ |
| T-bal | root | Q4 count filtered | P+A2(K=2048) | 31.31 / 40.59 | 37.57 / 41.18 | p50 ≤ 41.52, p99 ≤ 49.91 | ✅ |
| T-bal | mid | Q4 count filtered | P+A2(K=2048) | 59.53 / 72.29 | 37.57 / 41.18 | p99 ≤ 51.47 | ❌ |
| T-bal | leaf | Q4 count filtered | P+A2(K=2048) | 0.70 / 0.99 | 37.57 / 41.18 | p99 ≤ 51.47 | ✅ |
| T-bal | root | Q5 aggregate | P+A2(K=2048) | 123.08 / 127.60 | 96.32 / 99.71 | p50 ≤ 106.16, p99 ≤ 120.15 | ❌ |
| T-bal | mid | Q5 aggregate | P+A2(K=2048) | 67.96 / 82.72 | 96.32 / 99.71 | p99 ≤ 124.64 | ✅ |
| T-bal | leaf | Q5 aggregate | P+A2(K=2048) | 0.60 / 0.94 | 96.32 / 99.71 | p99 ≤ 124.64 | ✅ |
| T-bal | root | Q6 search S1 | P+A2(K=2048) | 2286.32 / 2302.11 | 1850.37 / 1865.08 | p50 ≤ 2035.60, p99 ≤ 2238.60 | ❌ |
| T-bal | mid | Q6 search S1 | P+A2(K=2048) | 564.77 / 618.40 | 1850.37 / 1865.08 | p99 ≤ 2797.62 | ✅ |
| T-bal | leaf | Q6 search S1 | P+A2(K=2048) | 1.24 / 1.98 | 1850.37 / 1865.08 | p99 ≤ 2797.62 | ✅ |
| T-bal | root | Q6 search S2 | P+A2(K=2048) | 2313.55 / 2333.98 | 1848.12 / 1869.84 | p50 ≤ 2033.13, p99 ≤ 2244.30 | ❌ |
| T-bal | mid | Q6 search S2 | P+A2(K=2048) | 464.42 / 473.16 | 1848.12 / 1869.84 | p99 ≤ 2804.75 | ✅ |
| T-bal | leaf | Q6 search S2 | P+A2(K=2048) | 124.70 / 132.54 | 1848.12 / 1869.84 | p99 ≤ 2804.75 | ✅ |
| T-bal | root | Q7 get in reach | P+A2(K=2048) | 0.27 / 0.36 | 0.25 / 0.39 | p99 ≤ 0.67 | ✅ |
| T-bal | mid | Q7 get in reach | P+A2(K=2048) | 1.03 / 1.82 | 0.25 / 0.39 | p99 ≤ 0.67 | ❌ |
| T-bal | leaf | Q7 get in reach | P+A2(K=2048) | 0.51 / 0.73 | 0.25 / 0.39 | p99 ≤ 0.67 | ❌ |
| T-bal | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-bal | mid | Q7 get out of reach | P+A2(K=2048) | 1.01 / 1.87 | n/a |  |  |
| T-bal | leaf | Q7 get out of reach | P+A2(K=2048) | 0.50 / 0.66 | n/a |  |  |
| T-bal | root | Q8 insert | P+A2(K=2048) | 1.18 / 1.36 | 0.27 / 0.38 | p99 ≤ 0.88 | ❌ |
| T-bal | mid | Q8 insert | P+A2(K=2048) | 1.01 / 1.30 | 0.27 / 0.38 | p99 ≤ 0.88 | ❌ |
| T-bal | leaf | Q8 insert | P+A2(K=2048) | 0.53 / 0.76 | 0.27 / 0.38 | p99 ≤ 0.88 | ✅ |
| T-bal | root | Q8 update amount | P+A2(K=2048) | 1.45 / 1.71 | 0.54 / 0.62 | p99 ≤ 1.12 | ❌ |
| T-bal | mid | Q8 update amount | P+A2(K=2048) | 1.76 / 2.72 | 0.54 / 0.62 | p99 ≤ 1.12 | ❌ |
| T-bal | leaf | Q8 update amount | P+A2(K=2048) | 0.82 / 1.08 | 0.54 / 0.62 | p99 ≤ 1.12 | ✅ |
| T-bal | root | Q8 update node | P+A2(K=2048) | 1.43 / 1.69 | 0.54 / 0.76 | p99 ≤ 1.26 | ❌ |
| T-bal | mid | Q8 update node | P+A2(K=2048) | 1.77 / 2.74 | 0.54 / 0.76 | p99 ≤ 1.26 | ❌ |
| T-bal | leaf | Q8 update node | P+A2(K=2048) | 0.83 / 1.07 | 0.54 / 0.76 | p99 ≤ 1.26 | ✅ |
| T-skew | root | Q1 page 1 | P+A2(K=2048) | 0.44 / 0.72 | 0.39 / 0.64 | p50 ≤ 0.63, p99 ≤ 1.27 | ✅ |
| T-skew | mid-heavy | Q1 page 1 | P+A2(K=2048) | 1.81 / 3.26 | 0.39 / 0.64 | p99 ≤ 5.64 | ✅ |
| T-skew | mid-light | Q1 page 1 | P+A2(K=2048) | 2.31 / 4.03 | 0.39 / 0.64 | p99 ≤ 5.64 | ✅ |
| T-skew | leaf-max | Q1 page 1 | P+A2(K=2048) | 0.81 / 1.77 | 0.39 / 0.64 | p99 ≤ 5.64 | ✅ |
| T-skew | leaf-none | Q1 page 1 | P+A2(K=2048) | 0.54 / 0.67 | 0.39 / 0.64 | p99 ≤ 5.64 | ✅ |
| T-skew | root | Q1 page 20 | P+A2(K=2048) | 2.72 / 3.30 | 2.27 / 2.58 | p50 ≤ 2.69, p99 ≤ 3.60 | ❌ |
| T-skew | mid-heavy | Q1 page 20 | P+A2(K=2048) | 5.08 / 6.73 | 2.27 / 2.58 | p99 ≤ 7.58 | ✅ |
| T-skew | mid-light | Q1 page 20 | P+A2(K=2048) | 50.96 / 65.89 | 2.27 / 2.58 | p99 ≤ 7.58 | ❌ |
| T-skew | leaf-max | Q1 page 20 | P+A2(K=2048) | 8.00 / 10.95 | 2.27 / 2.58 | p99 ≤ 7.58 | ❌ |
| T-skew | leaf-none | Q1 page 20 | P+A2(K=2048) | 0.60 / 0.80 | 2.27 / 2.58 | p99 ≤ 7.58 | ✅ |
| T-skew | root | Q1 cursor | P+A2(K=2048) | 0.46 / 0.70 | 0.41 / 0.61 | p50 ≤ 0.65, p99 ≤ 1.24 | ✅ |
| T-skew | mid-heavy | Q1 cursor | P+A2(K=2048) | 1.78 / 2.92 | 0.41 / 0.61 | p99 ≤ 5.61 | ✅ |
| T-skew | mid-light | Q1 cursor | P+A2(K=2048) | 2.80 / 4.98 | 0.41 / 0.61 | p99 ≤ 5.61 | ✅ |
| T-skew | leaf-max | Q1 cursor | P+A2(K=2048) | 0.98 / 1.62 | 0.41 / 0.61 | p99 ≤ 5.61 | ✅ |
| T-skew | leaf-none | Q1 cursor | P+A2(K=2048) | n/a | 0.41 / 0.61 |  |  |
| T-skew | root | Q2 -amount | P+A2(K=2048) | 0.46 / 0.69 | 0.40 / 0.62 | p50 ≤ 0.64, p99 ≤ 1.24 | ✅ |
| T-skew | mid-heavy | Q2 -amount | P+A2(K=2048) | 1.78 / 3.22 | 0.40 / 0.62 | p99 ≤ 5.62 | ✅ |
| T-skew | mid-light | Q2 -amount | P+A2(K=2048) | 2.71 / 4.61 | 0.40 / 0.62 | p99 ≤ 5.62 | ✅ |
| T-skew | leaf-max | Q2 -amount | P+A2(K=2048) | 0.93 / 1.52 | 0.40 / 0.62 | p99 ≤ 5.62 | ✅ |
| T-skew | leaf-none | Q2 -amount | P+A2(K=2048) | 0.53 / 0.77 | 0.40 / 0.62 | p99 ≤ 5.62 | ✅ |
| T-skew | root | Q3 filter | P+A2(K=2048) | 64.52 / 90.07 | 57.66 / 84.02 | p50 ≤ 63.62, p99 ≤ 101.33 | ❌ |
| T-skew | mid-heavy | Q3 filter | P+A2(K=2048) | 391.44 / 433.25 | 57.66 / 84.02 | p99 ≤ 126.03 | ❌ |
| T-skew | mid-light | Q3 filter | P+A2(K=2048) | 5.34 / 8.82 | 57.66 / 84.02 | p99 ≤ 126.03 | ✅ |
| T-skew | leaf-max | Q3 filter | P+A2(K=2048) | 38.13 / 47.05 | 57.66 / 84.02 | p99 ≤ 126.03 | ✅ |
| T-skew | leaf-none | Q3 filter | P+A2(K=2048) | 0.57 / 0.86 | 57.66 / 84.02 | p99 ≤ 126.03 | ✅ |
| T-skew | root | Q4 count | P+A2(K=2048) | 61.25 / 64.22 | 40.36 / 41.97 | p50 ≤ 44.60, p99 ≤ 50.87 | ❌ |
| T-skew | mid-heavy | Q4 count | P+A2(K=2048) | 83.76 / 129.06 | 40.36 / 41.97 | p99 ≤ 52.46 | ❌ |
| T-skew | mid-light | Q4 count | P+A2(K=2048) | 1.95 / 2.61 | 40.36 / 41.97 | p99 ≤ 52.46 | ✅ |
| T-skew | leaf-max | Q4 count | P+A2(K=2048) | 7.69 / 8.71 | 40.36 / 41.97 | p99 ≤ 52.46 | ✅ |
| T-skew | leaf-none | Q4 count | P+A2(K=2048) | 0.53 / 0.79 | 40.36 / 41.97 | p99 ≤ 52.46 | ✅ |
| T-skew | root | Q4 count filtered | P+A2(K=2048) | 30.93 / 36.59 | 34.44 / 37.96 | p50 ≤ 38.09, p99 ≤ 46.05 | ✅ |
| T-skew | mid-heavy | Q4 count filtered | P+A2(K=2048) | 371.56 / 447.76 | 34.44 / 37.96 | p99 ≤ 47.45 | ❌ |
| T-skew | mid-light | Q4 count filtered | P+A2(K=2048) | 6.12 / 8.15 | 34.44 / 37.96 | p99 ≤ 47.45 | ✅ |
| T-skew | leaf-max | Q4 count filtered | P+A2(K=2048) | 36.65 / 46.46 | 34.44 / 37.96 | p99 ≤ 47.45 | ✅ |
| T-skew | leaf-none | Q4 count filtered | P+A2(K=2048) | 0.59 / 0.75 | 34.44 / 37.96 | p99 ≤ 47.45 | ✅ |
| T-skew | root | Q5 aggregate | P+A2(K=2048) | 121.25 / 126.74 | 118.82 / 124.04 | p50 ≤ 130.90, p99 ≤ 149.34 | ✅ |
| T-skew | mid-heavy | Q5 aggregate | P+A2(K=2048) | 482.63 / 565.57 | 118.82 / 124.04 | p99 ≤ 155.04 | ❌ |
| T-skew | mid-light | Q5 aggregate | P+A2(K=2048) | 5.31 / 9.40 | 118.82 / 124.04 | p99 ≤ 155.04 | ✅ |
| T-skew | leaf-max | Q5 aggregate | P+A2(K=2048) | 42.03 / 56.54 | 118.82 / 124.04 | p99 ≤ 155.04 | ✅ |
| T-skew | leaf-none | Q5 aggregate | P+A2(K=2048) | 0.56 / 0.76 | 118.82 / 124.04 | p99 ≤ 155.04 | ✅ |
| T-skew | root | Q6 search S1 | P+A2(K=2048) | 2284.58 / 2315.78 | 2290.40 / 2296.83 | p50 ≤ 2519.64, p99 ≤ 2756.70 | ✅ |
| T-skew | mid-heavy | Q6 search S1 | P+A2(K=2048) | 3559.07 / 3739.87 | 2290.40 / 2296.83 | p99 ≤ 3445.25 | ❌ |
| T-skew | mid-light | Q6 search S1 | P+A2(K=2048) | 37.55 / 52.74 | 2290.40 / 2296.83 | p99 ≤ 3445.25 | ✅ |
| T-skew | leaf-max | Q6 search S1 | P+A2(K=2048) | 347.52 / 376.65 | 2290.40 / 2296.83 | p99 ≤ 3445.25 | ✅ |
| T-skew | leaf-none | Q6 search S1 | P+A2(K=2048) | 0.56 / 0.74 | 2290.40 / 2296.83 | p99 ≤ 3445.25 | ✅ |
| T-skew | root | Q6 search S2 | P+A2(K=2048) | 2301.86 / 2340.47 | 2286.65 / 2307.54 | p50 ≤ 2515.52, p99 ≤ 2769.55 | ✅ |
| T-skew | mid-heavy | Q6 search S2 | P+A2(K=2048) | 1951.41 / 1977.88 | 2286.65 / 2307.54 | p99 ≤ 3461.31 | ✅ |
| T-skew | mid-light | Q6 search S2 | P+A2(K=2048) | 151.27 / 178.48 | 2286.65 / 2307.54 | p99 ≤ 3461.31 | ✅ |
| T-skew | leaf-max | Q6 search S2 | P+A2(K=2048) | 285.94 / 294.86 | 2286.65 / 2307.54 | p99 ≤ 3461.31 | ✅ |
| T-skew | leaf-none | Q6 search S2 | P+A2(K=2048) | 122.47 / 138.28 | 2286.65 / 2307.54 | p99 ≤ 3461.31 | ✅ |
| T-skew | root | Q7 get in reach | P+A2(K=2048) | 0.26 / 0.36 | 0.25 / 0.30 | p99 ≤ 0.56 | ✅ |
| T-skew | mid-heavy | Q7 get in reach | P+A2(K=2048) | 1.53 / 2.60 | 0.25 / 0.30 | p99 ≤ 0.56 | ❌ |
| T-skew | mid-light | Q7 get in reach | P+A2(K=2048) | 0.65 / 0.77 | 0.25 / 0.30 | p99 ≤ 0.56 | ❌ |
| T-skew | leaf-max | Q7 get in reach | P+A2(K=2048) | 0.51 / 0.74 | 0.25 / 0.30 | p99 ≤ 0.56 | ❌ |
| T-skew | leaf-none | Q7 get in reach | P+A2(K=2048) | n/a | 0.25 / 0.30 |  |  |
| T-skew | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-skew | mid-heavy | Q7 get out of reach | P+A2(K=2048) | 1.51 / 2.56 | n/a |  |  |
| T-skew | mid-light | Q7 get out of reach | P+A2(K=2048) | 0.64 / 0.77 | n/a |  |  |
| T-skew | leaf-max | Q7 get out of reach | P+A2(K=2048) | 0.49 / 0.63 | n/a |  |  |
| T-skew | leaf-none | Q7 get out of reach | P+A2(K=2048) | 0.49 / 0.58 | n/a |  |  |
| T-skew | root | Q8 insert | P+A2(K=2048) | 1.19 / 1.42 | 0.27 / 0.32 | p99 ≤ 0.82 | ❌ |
| T-skew | mid-heavy | Q8 insert | P+A2(K=2048) | 2.10 / 3.27 | 0.27 / 0.32 | p99 ≤ 0.82 | ❌ |
| T-skew | mid-light | Q8 insert | P+A2(K=2048) | 0.68 / 0.90 | 0.27 / 0.32 | p99 ≤ 0.82 | ❌ |
| T-skew | leaf-max | Q8 insert | P+A2(K=2048) | 0.54 / 0.73 | 0.27 / 0.32 | p99 ≤ 0.82 | ✅ |
| T-skew | leaf-none | Q8 insert | P+A2(K=2048) | 0.53 / 0.70 | 0.27 / 0.32 | p99 ≤ 0.82 | ✅ |
| T-skew | root | Q8 update amount | P+A2(K=2048) | 1.43 / 1.66 | 0.52 / 0.64 | p99 ≤ 1.14 | ❌ |
| T-skew | mid-heavy | Q8 update amount | P+A2(K=2048) | 3.39 / 4.81 | 0.52 / 0.64 | p99 ≤ 1.14 | ❌ |
| T-skew | mid-light | Q8 update amount | P+A2(K=2048) | 1.08 / 1.33 | 0.52 / 0.64 | p99 ≤ 1.14 | ❌ |
| T-skew | leaf-max | Q8 update amount | P+A2(K=2048) | 0.83 / 0.92 | 0.52 / 0.64 | p99 ≤ 1.14 | ✅ |
| T-skew | leaf-none | Q8 update amount | P+A2(K=2048) | n/a | 0.52 / 0.64 |  |  |
| T-skew | root | Q8 update node | P+A2(K=2048) | 1.42 / 1.62 | 0.53 / 0.64 | p99 ≤ 1.14 | ❌ |
| T-skew | mid-heavy | Q8 update node | P+A2(K=2048) | 3.38 / 4.82 | 0.53 / 0.64 | p99 ≤ 1.14 | ❌ |
| T-skew | mid-light | Q8 update node | P+A2(K=2048) | 1.08 / 1.38 | 0.53 / 0.64 | p99 ≤ 1.14 | ❌ |
| T-skew | leaf-max | Q8 update node | P+A2(K=2048) | 0.82 / 0.95 | 0.53 / 0.64 | p99 ≤ 1.14 | ✅ |
| T-skew | leaf-none | Q8 update node | P+A2(K=2048) | n/a | 0.53 / 0.64 |  |  |
