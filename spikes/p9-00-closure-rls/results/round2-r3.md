# Round 2: E2 F2, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q1 page 1 | B | 0.65 / 0.82 | 0.65 / 0.82 |  |  |
| T-bal | root | Q1 page 20 | B | 2.79 / 3.71 | 2.79 / 3.71 |  |  |
| T-bal | root | Q1 cursor | B | 0.67 / 0.85 | 0.67 / 0.85 |  |  |
| T-bal | root | Q2 -amount | B | 0.66 / 0.87 | 0.66 / 0.87 |  |  |
| T-bal | root | Q3 filter | B | 36.65 / 44.70 | 36.65 / 44.70 |  |  |
| T-bal | root | Q4 count | B | 40.45 / 42.76 | 40.45 / 42.76 |  |  |
| T-bal | root | Q4 count filtered | B | 35.39 / 39.00 | 35.39 / 39.00 |  |  |
| T-bal | root | Q5 aggregate | B | 117.37 / 123.86 | 117.37 / 123.86 |  |  |
| T-bal | root | Q6 search S1 | B | 2265.18 / 2291.48 | 2265.18 / 2291.48 |  |  |
| T-bal | root | Q6 search S2 | B | 2264.83 / 2303.39 | 2264.83 / 2303.39 |  |  |
| T-bal | root | Q7 get in reach | B | 0.27 / 0.31 | 0.27 / 0.31 |  |  |
| T-bal | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-bal | root | Q8 insert | B | 0.28 / 0.43 | 0.28 / 0.43 |  |  |
| T-bal | root | Q8 update amount | B | 0.53 / 0.64 | 0.53 / 0.64 |  |  |
| T-bal | root | Q8 update node | B | 0.53 / 0.67 | 0.53 / 0.67 |  |  |
| T-skew | root | Q1 page 1 | B | 0.64 / 0.84 | 0.64 / 0.84 |  |  |
| T-skew | root | Q1 page 20 | B | 2.81 / 3.14 | 2.81 / 3.14 |  |  |
| T-skew | root | Q1 cursor | B | 0.67 / 0.78 | 0.67 / 0.78 |  |  |
| T-skew | root | Q2 -amount | B | 0.66 / 0.84 | 0.66 / 0.84 |  |  |
| T-skew | root | Q3 filter | B | 35.27 / 39.63 | 35.27 / 39.63 |  |  |
| T-skew | root | Q4 count | B | 40.28 / 42.33 | 40.28 / 42.33 |  |  |
| T-skew | root | Q4 count filtered | B | 34.31 / 38.92 | 34.31 / 38.92 |  |  |
| T-skew | root | Q5 aggregate | B | 116.22 / 123.70 | 116.22 / 123.70 |  |  |
| T-skew | root | Q6 search S1 | B | 2264.64 / 2297.06 | 2264.64 / 2297.06 |  |  |
| T-skew | root | Q6 search S2 | B | 2276.07 / 2306.85 | 2276.07 / 2306.85 |  |  |
| T-skew | root | Q7 get in reach | B | 0.27 / 0.32 | 0.27 / 0.32 |  |  |
| T-skew | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-skew | root | Q8 insert | B | 0.27 / 0.35 | 0.27 / 0.35 |  |  |
| T-skew | root | Q8 update amount | B | 0.52 / 0.58 | 0.52 / 0.58 |  |  |
| T-skew | root | Q8 update node | B | 0.52 / 0.61 | 0.52 / 0.61 |  |  |
| T-bal | root | Q1 page 1 | P+A2(K=2048) | 0.65 / 0.92 | 0.65 / 0.82 | p50 ≤ 0.91, p99 ≤ 1.49 | ✅ |
| T-bal | mid | Q1 page 1 | P+A2(K=2048) | 1.81 / 2.65 | 0.65 / 0.82 | p99 ≤ 5.82 | ✅ |
| T-bal | leaf | Q1 page 1 | P+A2(K=2048) | 1.33 / 1.67 | 0.65 / 0.82 | p99 ≤ 5.82 | ✅ |
| T-bal | root | Q1 page 20 | P+A2(K=2048) | 2.84 / 3.34 | 2.79 / 3.71 | p50 ≤ 3.27, p99 ≤ 4.95 | ✅ |
| T-bal | mid | Q1 page 20 | P+A2(K=2048) | 6.37 / 8.46 | 2.79 / 3.71 | p99 ≤ 8.71 | ✅ |
| T-bal | leaf | Q1 page 20 | P+A2(K=2048) | 1.36 / 1.56 | 2.79 / 3.71 | p99 ≤ 8.71 | ✅ |
| T-bal | root | Q1 cursor | P+A2(K=2048) | 0.67 / 0.94 | 0.67 / 0.85 | p50 ≤ 0.94, p99 ≤ 1.52 | ✅ |
| T-bal | mid | Q1 cursor | P+A2(K=2048) | 1.83 / 2.68 | 0.67 / 0.85 | p99 ≤ 5.85 | ✅ |
| T-bal | leaf | Q1 cursor | P+A2(K=2048) | n/a | 0.67 / 0.85 |  |  |
| T-bal | root | Q2 -amount | P+A2(K=2048) | 0.66 / 0.98 | 0.66 / 0.87 | p50 ≤ 0.93, p99 ≤ 1.55 | ✅ |
| T-bal | mid | Q2 -amount | P+A2(K=2048) | 1.81 / 2.96 | 0.66 / 0.87 | p99 ≤ 5.87 | ✅ |
| T-bal | leaf | Q2 -amount | P+A2(K=2048) | 1.34 / 1.59 | 0.66 / 0.87 | p99 ≤ 5.87 | ✅ |
| T-bal | root | Q3 filter | P+A2(K=2048) | 35.87 / 40.03 | 36.65 / 44.70 | p50 ≤ 40.51, p99 ≤ 54.14 | ✅ |
| T-bal | mid | Q3 filter | P+A2(K=2048) | 36.28 / 40.87 | 36.65 / 44.70 | p99 ≤ 67.04 | ✅ |
| T-bal | leaf | Q3 filter | P+A2(K=2048) | 1.21 / 1.59 | 36.65 / 44.70 | p99 ≤ 67.04 | ✅ |
| T-bal | root | Q4 count | P+A2(K=2048) | 40.49 / 42.71 | 40.45 / 42.76 | p50 ≤ 44.70, p99 ≤ 51.81 | ✅ |
| T-bal | mid | Q4 count | P+A2(K=2048) | 13.00 / 14.13 | 40.45 / 42.76 | p99 ≤ 53.45 | ✅ |
| T-bal | leaf | Q4 count | P+A2(K=2048) | 1.03 / 1.24 | 40.45 / 42.76 | p99 ≤ 53.45 | ✅ |
| T-bal | root | Q4 count filtered | P+A2(K=2048) | 35.16 / 39.98 | 35.39 / 39.00 | p50 ≤ 39.13, p99 ≤ 47.30 | ✅ |
| T-bal | mid | Q4 count filtered | P+A2(K=2048) | 36.44 / 41.75 | 35.39 / 39.00 | p99 ≤ 48.75 | ✅ |
| T-bal | leaf | Q4 count filtered | P+A2(K=2048) | 1.16 / 1.55 | 35.39 / 39.00 | p99 ≤ 48.75 | ✅ |
| T-bal | root | Q5 aggregate | P+A2(K=2048) | 116.46 / 137.52 | 117.37 / 123.86 | p50 ≤ 129.31, p99 ≤ 149.14 | ✅ |
| T-bal | mid | Q5 aggregate | P+A2(K=2048) | 49.88 / 55.05 | 117.37 / 123.86 | p99 ≤ 154.83 | ✅ |
| T-bal | leaf | Q5 aggregate | P+A2(K=2048) | 1.13 / 1.65 | 117.37 / 123.86 | p99 ≤ 154.83 | ✅ |
| T-bal | root | Q6 search S1 | P+A2(K=2048) | 2281.47 / 2319.28 | 2265.18 / 2291.48 | p50 ≤ 2491.90, p99 ≤ 2750.28 | ✅ |
| T-bal | mid | Q6 search S1 | P+A2(K=2048) | 542.27 / 578.06 | 2265.18 / 2291.48 | p99 ≤ 3437.22 | ✅ |
| T-bal | leaf | Q6 search S1 | P+A2(K=2048) | 2.02 / 3.31 | 2265.18 / 2291.48 | p99 ≤ 3437.22 | ✅ |
| T-bal | root | Q6 search S2 | P+A2(K=2048) | 2276.70 / 2316.01 | 2264.83 / 2303.39 | p50 ≤ 2491.51, p99 ≤ 2764.57 | ✅ |
| T-bal | mid | Q6 search S2 | P+A2(K=2048) | 429.30 / 442.42 | 2264.83 / 2303.39 | p99 ≤ 3455.09 | ✅ |
| T-bal | leaf | Q6 search S2 | P+A2(K=2048) | 151.45 / 175.24 | 2264.83 / 2303.39 | p99 ≤ 3455.09 | ✅ |
| T-bal | root | Q7 get in reach | P+A2(K=2048) | 0.27 / 0.44 | 0.27 / 0.31 | p99 ≤ 0.58 | ✅ |
| T-bal | mid | Q7 get in reach | P+A2(K=2048) | 0.40 / 0.51 | 0.27 / 0.31 | p99 ≤ 0.58 | ✅ |
| T-bal | leaf | Q7 get in reach | P+A2(K=2048) | 0.30 / 0.40 | 0.27 / 0.31 | p99 ≤ 0.58 | ✅ |
| T-bal | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-bal | mid | Q7 get out of reach | P+A2(K=2048) | 0.38 / 0.42 | n/a |  |  |
| T-bal | leaf | Q7 get out of reach | P+A2(K=2048) | 0.28 / 0.32 | n/a |  |  |
| T-bal | root | Q8 insert | P+A2(K=2048) | 0.28 / 0.37 | 0.28 / 0.43 | p99 ≤ 0.93 | ✅ |
| T-bal | mid | Q8 insert | P+A2(K=2048) | 0.40 / 0.51 | 0.28 / 0.43 | p99 ≤ 0.93 | ✅ |
| T-bal | leaf | Q8 insert | P+A2(K=2048) | 0.31 / 0.43 | 0.28 / 0.43 | p99 ≤ 0.93 | ✅ |
| T-bal | root | Q8 update amount | P+A2(K=2048) | 0.56 / 0.67 | 0.53 / 0.64 | p99 ≤ 1.14 | ✅ |
| T-bal | mid | Q8 update amount | P+A2(K=2048) | 0.98 / 1.06 | 0.53 / 0.64 | p99 ≤ 1.14 | ✅ |
| T-bal | leaf | Q8 update amount | P+A2(K=2048) | 0.69 / 0.79 | 0.53 / 0.64 | p99 ≤ 1.14 | ✅ |
| T-bal | root | Q8 update node | P+A2(K=2048) | 0.58 / 1.41 | 0.53 / 0.67 | p99 ≤ 1.17 | ❌ |
| T-bal | mid | Q8 update node | P+A2(K=2048) | 0.99 / 1.42 | 0.53 / 0.67 | p99 ≤ 1.17 | ❌ |
| T-bal | leaf | Q8 update node | P+A2(K=2048) | 0.70 / 0.87 | 0.53 / 0.67 | p99 ≤ 1.17 | ✅ |
| T-skew | root | Q1 page 1 | P+A2(K=2048) | 0.66 / 0.89 | 0.64 / 0.84 | p50 ≤ 0.90, p99 ≤ 1.51 | ✅ |
| T-skew | mid-heavy | Q1 page 1 | P+A2(K=2048) | 2.04 / 3.42 | 0.64 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-skew | mid-light | Q1 page 1 | P+A2(K=2048) | 2.49 / 3.79 | 0.64 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-skew | leaf-max | Q1 page 1 | P+A2(K=2048) | 1.05 / 1.50 | 0.64 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-skew | leaf-none | Q1 page 1 | P+A2(K=2048) | 0.78 / 1.00 | 0.64 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-skew | root | Q1 page 20 | P+A2(K=2048) | 2.91 / 3.53 | 2.81 / 3.14 | p50 ≤ 3.29, p99 ≤ 4.27 | ✅ |
| T-skew | mid-heavy | Q1 page 20 | P+A2(K=2048) | 5.41 / 6.50 | 2.81 / 3.14 | p99 ≤ 8.14 | ✅ |
| T-skew | mid-light | Q1 page 20 | P+A2(K=2048) | 48.31 / 59.52 | 2.81 / 3.14 | p99 ≤ 8.14 | ❌ |
| T-skew | leaf-max | Q1 page 20 | P+A2(K=2048) | 7.11 / 11.10 | 2.81 / 3.14 | p99 ≤ 8.14 | ❌ |
| T-skew | leaf-none | Q1 page 20 | P+A2(K=2048) | 0.87 / 1.24 | 2.81 / 3.14 | p99 ≤ 8.14 | ✅ |
| T-skew | root | Q1 cursor | P+A2(K=2048) | 0.69 / 1.01 | 0.67 / 0.78 | p50 ≤ 0.94, p99 ≤ 1.44 | ✅ |
| T-skew | mid-heavy | Q1 cursor | P+A2(K=2048) | 2.08 / 3.20 | 0.67 / 0.78 | p99 ≤ 5.78 | ✅ |
| T-skew | mid-light | Q1 cursor | P+A2(K=2048) | 2.79 / 4.65 | 0.67 / 0.78 | p99 ≤ 5.78 | ✅ |
| T-skew | leaf-max | Q1 cursor | P+A2(K=2048) | 1.20 / 1.72 | 0.67 / 0.78 | p99 ≤ 5.78 | ✅ |
| T-skew | leaf-none | Q1 cursor | P+A2(K=2048) | n/a | 0.67 / 0.78 |  |  |
| T-skew | root | Q2 -amount | P+A2(K=2048) | 0.67 / 0.87 | 0.66 / 0.84 | p50 ≤ 0.93, p99 ≤ 1.51 | ✅ |
| T-skew | mid-heavy | Q2 -amount | P+A2(K=2048) | 2.06 / 3.60 | 0.66 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-skew | mid-light | Q2 -amount | P+A2(K=2048) | 2.63 / 4.11 | 0.66 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-skew | leaf-max | Q2 -amount | P+A2(K=2048) | 1.15 / 1.52 | 0.66 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-skew | leaf-none | Q2 -amount | P+A2(K=2048) | 0.78 / 0.86 | 0.66 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-skew | root | Q3 filter | P+A2(K=2048) | 30.95 / 36.41 | 35.27 / 39.63 | p50 ≤ 38.99, p99 ≤ 48.06 | ✅ |
| T-skew | mid-heavy | Q3 filter | P+A2(K=2048) | 37.45 / 43.32 | 35.27 / 39.63 | p99 ≤ 59.45 | ✅ |
| T-skew | mid-light | Q3 filter | P+A2(K=2048) | 6.40 / 9.99 | 35.27 / 39.63 | p99 ≤ 59.45 | ✅ |
| T-skew | leaf-max | Q3 filter | P+A2(K=2048) | 26.40 / 31.44 | 35.27 / 39.63 | p99 ≤ 59.45 | ✅ |
| T-skew | leaf-none | Q3 filter | P+A2(K=2048) | 0.94 / 1.31 | 35.27 / 39.63 | p99 ≤ 59.45 | ✅ |
| T-skew | root | Q4 count | P+A2(K=2048) | 40.69 / 42.68 | 40.28 / 42.33 | p50 ≤ 44.51, p99 ≤ 51.30 | ✅ |
| T-skew | mid-heavy | Q4 count | P+A2(K=2048) | 124.92 / 129.92 | 40.28 / 42.33 | p99 ≤ 52.92 | ❌ |
| T-skew | mid-light | Q4 count | P+A2(K=2048) | 2.24 / 2.99 | 40.28 / 42.33 | p99 ≤ 52.92 | ✅ |
| T-skew | leaf-max | Q4 count | P+A2(K=2048) | 7.58 / 9.49 | 40.28 / 42.33 | p99 ≤ 52.92 | ✅ |
| T-skew | leaf-none | Q4 count | P+A2(K=2048) | 0.82 / 1.05 | 40.28 / 42.33 | p99 ≤ 52.92 | ✅ |
| T-skew | root | Q4 count filtered | P+A2(K=2048) | 29.21 / 33.78 | 34.31 / 38.92 | p50 ≤ 37.94, p99 ≤ 47.20 | ✅ |
| T-skew | mid-heavy | Q4 count filtered | P+A2(K=2048) | 36.41 / 41.65 | 34.31 / 38.92 | p99 ≤ 48.65 | ✅ |
| T-skew | mid-light | Q4 count filtered | P+A2(K=2048) | 6.71 / 10.11 | 34.31 / 38.92 | p99 ≤ 48.65 | ✅ |
| T-skew | leaf-max | Q4 count filtered | P+A2(K=2048) | 25.74 / 30.13 | 34.31 / 38.92 | p99 ≤ 48.65 | ✅ |
| T-skew | leaf-none | Q4 count filtered | P+A2(K=2048) | 0.91 / 1.15 | 34.31 / 38.92 | p99 ≤ 48.65 | ✅ |
| T-skew | root | Q5 aggregate | P+A2(K=2048) | 119.21 / 136.85 | 116.22 / 123.70 | p50 ≤ 128.04, p99 ≤ 148.94 | ✅ |
| T-skew | mid-heavy | Q5 aggregate | P+A2(K=2048) | 174.03 / 179.74 | 116.22 / 123.70 | p99 ≤ 154.62 | ❌ |
| T-skew | mid-light | Q5 aggregate | P+A2(K=2048) | 6.21 / 10.20 | 116.22 / 123.70 | p99 ≤ 154.62 | ✅ |
| T-skew | leaf-max | Q5 aggregate | P+A2(K=2048) | 32.49 / 37.88 | 116.22 / 123.70 | p99 ≤ 154.62 | ✅ |
| T-skew | leaf-none | Q5 aggregate | P+A2(K=2048) | 0.90 / 1.15 | 116.22 / 123.70 | p99 ≤ 154.62 | ✅ |
| T-skew | root | Q6 search S1 | P+A2(K=2048) | 2273.48 / 2300.72 | 2264.64 / 2297.06 | p50 ≤ 2491.31, p99 ≤ 2756.98 | ✅ |
| T-skew | mid-heavy | Q6 search S1 | P+A2(K=2048) | 3340.47 / 3421.45 | 2264.64 / 2297.06 | p99 ≤ 3445.60 | ✅ |
| T-skew | mid-light | Q6 search S1 | P+A2(K=2048) | 38.00 / 52.97 | 2264.64 / 2297.06 | p99 ≤ 3445.60 | ✅ |
| T-skew | leaf-max | Q6 search S1 | P+A2(K=2048) | 345.82 / 370.61 | 2264.64 / 2297.06 | p99 ≤ 3445.60 | ✅ |
| T-skew | leaf-none | Q6 search S1 | P+A2(K=2048) | 0.98 / 1.24 | 2264.64 / 2297.06 | p99 ≤ 3445.60 | ✅ |
| T-skew | root | Q6 search S2 | P+A2(K=2048) | 2274.95 / 2305.69 | 2276.07 / 2306.85 | p50 ≤ 2503.87, p99 ≤ 2768.71 | ✅ |
| T-skew | mid-heavy | Q6 search S2 | P+A2(K=2048) | 1716.34 / 1758.70 | 2276.07 / 2306.85 | p99 ≤ 3460.27 | ✅ |
| T-skew | mid-light | Q6 search S2 | P+A2(K=2048) | 198.80 / 209.08 | 2276.07 / 2306.85 | p99 ≤ 3460.27 | ✅ |
| T-skew | leaf-max | Q6 search S2 | P+A2(K=2048) | 311.14 / 333.28 | 2276.07 / 2306.85 | p99 ≤ 3460.27 | ✅ |
| T-skew | leaf-none | Q6 search S2 | P+A2(K=2048) | 145.87 / 159.83 | 2276.07 / 2306.85 | p99 ≤ 3460.27 | ✅ |
| T-skew | root | Q7 get in reach | P+A2(K=2048) | 0.27 / 0.33 | 0.27 / 0.32 | p99 ≤ 0.59 | ✅ |
| T-skew | mid-heavy | Q7 get in reach | P+A2(K=2048) | 0.79 / 0.88 | 0.27 / 0.32 | p99 ≤ 0.59 | ❌ |
| T-skew | mid-light | Q7 get in reach | P+A2(K=2048) | 0.32 / 0.38 | 0.27 / 0.32 | p99 ≤ 0.59 | ✅ |
| T-skew | leaf-max | Q7 get in reach | P+A2(K=2048) | 0.30 / 0.39 | 0.27 / 0.32 | p99 ≤ 0.59 | ✅ |
| T-skew | leaf-none | Q7 get in reach | P+A2(K=2048) | n/a | 0.27 / 0.32 |  |  |
| T-skew | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-skew | mid-heavy | Q7 get out of reach | P+A2(K=2048) | 0.78 / 0.88 | n/a |  |  |
| T-skew | mid-light | Q7 get out of reach | P+A2(K=2048) | 0.31 / 0.35 | n/a |  |  |
| T-skew | leaf-max | Q7 get out of reach | P+A2(K=2048) | 0.29 / 0.34 | n/a |  |  |
| T-skew | leaf-none | Q7 get out of reach | P+A2(K=2048) | 0.29 / 0.33 | n/a |  |  |
| T-skew | root | Q8 insert | P+A2(K=2048) | 0.28 / 0.47 | 0.27 / 0.35 | p99 ≤ 0.85 | ✅ |
| T-skew | mid-heavy | Q8 insert | P+A2(K=2048) | 0.83 / 1.06 | 0.27 / 0.35 | p99 ≤ 0.85 | ❌ |
| T-skew | mid-light | Q8 insert | P+A2(K=2048) | 0.32 / 0.47 | 0.27 / 0.35 | p99 ≤ 0.85 | ✅ |
| T-skew | leaf-max | Q8 insert | P+A2(K=2048) | 0.30 / 0.44 | 0.27 / 0.35 | p99 ≤ 0.85 | ✅ |
| T-skew | leaf-none | Q8 insert | P+A2(K=2048) | 0.30 / 0.48 | 0.27 / 0.35 | p99 ≤ 0.85 | ✅ |
| T-skew | root | Q8 update amount | P+A2(K=2048) | 0.58 / 0.65 | 0.52 / 0.58 | p99 ≤ 1.08 | ✅ |
| T-skew | mid-heavy | Q8 update amount | P+A2(K=2048) | 2.19 / 2.39 | 0.52 / 0.58 | p99 ≤ 1.08 | ❌ |
| T-skew | mid-light | Q8 update amount | P+A2(K=2048) | 0.77 / 0.87 | 0.52 / 0.58 | p99 ≤ 1.08 | ✅ |
| T-skew | leaf-max | Q8 update amount | P+A2(K=2048) | 0.70 / 0.79 | 0.52 / 0.58 | p99 ≤ 1.08 | ✅ |
| T-skew | leaf-none | Q8 update amount | P+A2(K=2048) | n/a | 0.52 / 0.58 |  |  |
| T-skew | root | Q8 update node | P+A2(K=2048) | 0.57 / 0.68 | 0.52 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | mid-heavy | Q8 update node | P+A2(K=2048) | 2.16 / 2.36 | 0.52 / 0.61 | p99 ≤ 1.11 | ❌ |
| T-skew | mid-light | Q8 update node | P+A2(K=2048) | 0.77 / 0.99 | 0.52 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | leaf-max | Q8 update node | P+A2(K=2048) | 0.70 / 0.78 | 0.52 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | leaf-none | Q8 update node | P+A2(K=2048) | n/a | 0.52 / 0.61 |  |  |
