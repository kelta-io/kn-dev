# Round 2: E2 F1, K = 2048

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q1 page 1 | B | 0.65 / 0.87 | 0.65 / 0.87 |  |  |
| T-bal | root | Q1 page 20 | B | 2.62 / 3.34 | 2.62 / 3.34 |  |  |
| T-bal | root | Q1 cursor | B | 0.65 / 1.63 | 0.65 / 1.63 |  |  |
| T-bal | root | Q2 -amount | B | 0.64 / 0.84 | 0.64 / 0.84 |  |  |
| T-bal | root | Q3 filter | B | 41.14 / 46.44 | 41.14 / 46.44 |  |  |
| T-bal | root | Q4 count | B | 30.94 / 38.72 | 30.94 / 38.72 |  |  |
| T-bal | root | Q4 count filtered | B | 37.98 / 46.32 | 37.98 / 46.32 |  |  |
| T-bal | root | Q5 aggregate | B | 98.60 / 110.52 | 98.60 / 110.52 |  |  |
| T-bal | root | Q6 search S1 | B | 1854.86 / 1876.92 | 1854.86 / 1876.92 |  |  |
| T-bal | root | Q6 search S2 | B | 1847.48 / 1889.25 | 1847.48 / 1889.25 |  |  |
| T-bal | root | Q7 get in reach | B | 0.23 / 0.28 | 0.23 / 0.28 |  |  |
| T-bal | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-bal | root | Q8 insert | B | 0.26 / 0.32 | 0.26 / 0.32 |  |  |
| T-bal | root | Q8 update amount | B | 0.51 / 0.69 | 0.51 / 0.69 |  |  |
| T-bal | root | Q8 update node | B | 0.49 / 0.55 | 0.49 / 0.55 |  |  |
| T-skew | root | Q1 page 1 | B | 0.59 / 0.90 | 0.59 / 0.90 |  |  |
| T-skew | root | Q1 page 20 | B | 2.48 / 2.84 | 2.48 / 2.84 |  |  |
| T-skew | root | Q1 cursor | B | 0.61 / 0.91 | 0.61 / 0.91 |  |  |
| T-skew | root | Q2 -amount | B | 0.61 / 0.86 | 0.61 / 0.86 |  |  |
| T-skew | root | Q3 filter | B | 36.16 / 39.63 | 36.16 / 39.63 |  |  |
| T-skew | root | Q4 count | B | 29.60 / 32.81 | 29.60 / 32.81 |  |  |
| T-skew | root | Q4 count filtered | B | 34.87 / 41.17 | 34.87 / 41.17 |  |  |
| T-skew | root | Q5 aggregate | B | 95.18 / 101.48 | 95.18 / 101.48 |  |  |
| T-skew | root | Q6 search S1 | B | 1855.94 / 2294.40 | 1855.94 / 2294.40 |  |  |
| T-skew | root | Q6 search S2 | B | 2289.10 / 2316.61 | 2289.10 / 2316.61 |  |  |
| T-skew | root | Q7 get in reach | B | 0.25 / 0.29 | 0.25 / 0.29 |  |  |
| T-skew | root | Q7 get out of reach | B | n/a | n/a |  |  |
| T-skew | root | Q8 insert | B | 0.27 / 0.33 | 0.27 / 0.33 |  |  |
| T-skew | root | Q8 update amount | B | 0.53 / 0.61 | 0.53 / 0.61 |  |  |
| T-skew | root | Q8 update node | B | 0.54 / 0.61 | 0.54 / 0.61 |  |  |
| T-bal | root | Q1 page 1 | P+A2(K=2048) | 0.67 / 0.91 | 0.65 / 0.87 | p50 ≤ 0.91, p99 ≤ 1.55 | ✅ |
| T-bal | mid | Q1 page 1 | P+A2(K=2048) | 1.81 / 2.71 | 0.65 / 0.87 | p99 ≤ 5.87 | ✅ |
| T-bal | leaf | Q1 page 1 | P+A2(K=2048) | 1.27 / 1.47 | 0.65 / 0.87 | p99 ≤ 5.87 | ✅ |
| T-bal | root | Q1 page 20 | P+A2(K=2048) | 2.92 / 3.36 | 2.62 / 3.34 | p50 ≤ 3.08, p99 ≤ 4.51 | ✅ |
| T-bal | mid | Q1 page 20 | P+A2(K=2048) | 6.44 / 8.61 | 2.62 / 3.34 | p99 ≤ 8.34 | ❌ |
| T-bal | leaf | Q1 page 20 | P+A2(K=2048) | 1.30 / 1.55 | 2.62 / 3.34 | p99 ≤ 8.34 | ✅ |
| T-bal | root | Q1 cursor | P+A2(K=2048) | 0.69 / 0.98 | 0.65 / 1.63 | p50 ≤ 0.92, p99 ≤ 2.45 | ✅ |
| T-bal | mid | Q1 cursor | P+A2(K=2048) | 1.82 / 2.59 | 0.65 / 1.63 | p99 ≤ 6.63 | ✅ |
| T-bal | leaf | Q1 cursor | P+A2(K=2048) | n/a | 0.65 / 1.63 |  |  |
| T-bal | root | Q2 -amount | P+A2(K=2048) | 0.68 / 0.90 | 0.64 / 0.84 | p50 ≤ 0.91, p99 ≤ 1.51 | ✅ |
| T-bal | mid | Q2 -amount | P+A2(K=2048) | 1.81 / 2.71 | 0.64 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-bal | leaf | Q2 -amount | P+A2(K=2048) | 1.27 / 1.71 | 0.64 / 0.84 | p99 ≤ 5.84 | ✅ |
| T-bal | root | Q3 filter | P+A2(K=2048) | 36.95 / 42.20 | 41.14 / 46.44 | p50 ≤ 45.45, p99 ≤ 56.22 | ✅ |
| T-bal | mid | Q3 filter | P+A2(K=2048) | 36.66 / 40.39 | 41.14 / 46.44 | p99 ≤ 69.65 | ✅ |
| T-bal | leaf | Q3 filter | P+A2(K=2048) | 1.14 / 1.48 | 41.14 / 46.44 | p99 ≤ 69.65 | ✅ |
| T-bal | root | Q4 count | P+A2(K=2048) | 54.88 / 58.21 | 30.94 / 38.72 | p50 ≤ 34.23, p99 ≤ 46.97 | ❌ |
| T-bal | mid | Q4 count | P+A2(K=2048) | 14.07 / 16.91 | 30.94 / 38.72 | p99 ≤ 48.40 | ✅ |
| T-bal | leaf | Q4 count | P+A2(K=2048) | 1.01 / 1.37 | 30.94 / 38.72 | p99 ≤ 48.40 | ✅ |
| T-bal | root | Q4 count filtered | P+A2(K=2048) | 32.55 / 36.44 | 37.98 / 46.32 | p50 ≤ 41.98, p99 ≤ 56.08 | ✅ |
| T-bal | mid | Q4 count filtered | P+A2(K=2048) | 32.93 / 37.36 | 37.98 / 46.32 | p99 ≤ 57.90 | ✅ |
| T-bal | leaf | Q4 count filtered | P+A2(K=2048) | 1.14 / 1.40 | 37.98 / 46.32 | p99 ≤ 57.90 | ✅ |
| T-bal | root | Q5 aggregate | P+A2(K=2048) | 114.68 / 119.49 | 98.60 / 110.52 | p50 ≤ 108.65, p99 ≤ 133.13 | ❌ |
| T-bal | mid | Q5 aggregate | P+A2(K=2048) | 50.30 / 55.92 | 98.60 / 110.52 | p99 ≤ 138.15 | ✅ |
| T-bal | leaf | Q5 aggregate | P+A2(K=2048) | 1.06 / 1.50 | 98.60 / 110.52 | p99 ≤ 138.15 | ✅ |
| T-bal | root | Q6 search S1 | P+A2(K=2048) | 2286.29 / 2317.52 | 1854.86 / 1876.92 | p50 ≤ 2040.54, p99 ≤ 2252.80 | ❌ |
| T-bal | mid | Q6 search S1 | P+A2(K=2048) | 556.07 / 586.98 | 1854.86 / 1876.92 | p99 ≤ 2815.38 | ✅ |
| T-bal | leaf | Q6 search S1 | P+A2(K=2048) | 1.99 / 3.35 | 1854.86 / 1876.92 | p99 ≤ 2815.38 | ✅ |
| T-bal | root | Q6 search S2 | P+A2(K=2048) | 2298.88 / 2326.70 | 1847.48 / 1889.25 | p50 ≤ 2032.43, p99 ≤ 2267.60 | ❌ |
| T-bal | mid | Q6 search S2 | P+A2(K=2048) | 434.17 / 443.42 | 1847.48 / 1889.25 | p99 ≤ 2833.87 | ✅ |
| T-bal | leaf | Q6 search S2 | P+A2(K=2048) | 155.87 / 185.44 | 1847.48 / 1889.25 | p99 ≤ 2833.87 | ✅ |
| T-bal | root | Q7 get in reach | P+A2(K=2048) | 0.26 / 0.54 | 0.23 / 0.28 | p99 ≤ 0.54 | ❌ |
| T-bal | mid | Q7 get in reach | P+A2(K=2048) | 0.37 / 0.47 | 0.23 / 0.28 | p99 ≤ 0.54 | ✅ |
| T-bal | leaf | Q7 get in reach | P+A2(K=2048) | 0.27 / 0.41 | 0.23 / 0.28 | p99 ≤ 0.54 | ✅ |
| T-bal | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-bal | mid | Q7 get out of reach | P+A2(K=2048) | 0.35 / 0.59 | n/a |  |  |
| T-bal | leaf | Q7 get out of reach | P+A2(K=2048) | 0.26 / 0.42 | n/a |  |  |
| T-bal | root | Q8 insert | P+A2(K=2048) | 0.29 / 0.39 | 0.26 / 0.32 | p99 ≤ 0.82 | ✅ |
| T-bal | mid | Q8 insert | P+A2(K=2048) | 0.39 / 0.46 | 0.26 / 0.32 | p99 ≤ 0.82 | ✅ |
| T-bal | leaf | Q8 insert | P+A2(K=2048) | 0.30 / 0.36 | 0.26 / 0.32 | p99 ≤ 0.82 | ✅ |
| T-bal | root | Q8 update amount | P+A2(K=2048) | 0.67 / 1.13 | 0.51 / 0.69 | p99 ≤ 1.19 | ✅ |
| T-bal | mid | Q8 update amount | P+A2(K=2048) | 0.98 / 1.23 | 0.51 / 0.69 | p99 ≤ 1.19 | ❌ |
| T-bal | leaf | Q8 update amount | P+A2(K=2048) | 0.70 / 0.92 | 0.51 / 0.69 | p99 ≤ 1.19 | ✅ |
| T-bal | root | Q8 update node | P+A2(K=2048) | 0.68 / 0.89 | 0.49 / 0.55 | p99 ≤ 1.05 | ✅ |
| T-bal | mid | Q8 update node | P+A2(K=2048) | 0.99 / 1.20 | 0.49 / 0.55 | p99 ≤ 1.05 | ❌ |
| T-bal | leaf | Q8 update node | P+A2(K=2048) | 0.71 / 0.82 | 0.49 / 0.55 | p99 ≤ 1.05 | ✅ |
| T-skew | root | Q1 page 1 | P+A2(K=2048) | 0.68 / 0.98 | 0.59 / 0.90 | p50 ≤ 0.85, p99 ≤ 1.58 | ✅ |
| T-skew | mid-heavy | Q1 page 1 | P+A2(K=2048) | 2.04 / 3.38 | 0.59 / 0.90 | p99 ≤ 5.90 | ✅ |
| T-skew | mid-light | Q1 page 1 | P+A2(K=2048) | 2.48 / 3.46 | 0.59 / 0.90 | p99 ≤ 5.90 | ✅ |
| T-skew | leaf-max | Q1 page 1 | P+A2(K=2048) | 1.06 / 1.28 | 0.59 / 0.90 | p99 ≤ 5.90 | ✅ |
| T-skew | leaf-none | Q1 page 1 | P+A2(K=2048) | 0.79 / 0.99 | 0.59 / 0.90 | p99 ≤ 5.90 | ✅ |
| T-skew | root | Q1 page 20 | P+A2(K=2048) | 3.00 / 4.03 | 2.48 / 2.84 | p50 ≤ 2.93, p99 ≤ 3.91 | ❌ |
| T-skew | mid-heavy | Q1 page 20 | P+A2(K=2048) | 5.46 / 7.10 | 2.48 / 2.84 | p99 ≤ 7.84 | ✅ |
| T-skew | mid-light | Q1 page 20 | P+A2(K=2048) | 48.56 / 59.68 | 2.48 / 2.84 | p99 ≤ 7.84 | ❌ |
| T-skew | leaf-max | Q1 page 20 | P+A2(K=2048) | 7.35 / 11.07 | 2.48 / 2.84 | p99 ≤ 7.84 | ❌ |
| T-skew | leaf-none | Q1 page 20 | P+A2(K=2048) | 0.87 / 1.21 | 2.48 / 2.84 | p99 ≤ 7.84 | ✅ |
| T-skew | root | Q1 cursor | P+A2(K=2048) | 0.71 / 0.91 | 0.61 / 0.91 | p50 ≤ 0.87, p99 ≤ 1.59 | ✅ |
| T-skew | mid-heavy | Q1 cursor | P+A2(K=2048) | 2.07 / 3.52 | 0.61 / 0.91 | p99 ≤ 5.91 | ✅ |
| T-skew | mid-light | Q1 cursor | P+A2(K=2048) | 2.79 / 5.06 | 0.61 / 0.91 | p99 ≤ 5.91 | ✅ |
| T-skew | leaf-max | Q1 cursor | P+A2(K=2048) | 1.19 / 1.80 | 0.61 / 0.91 | p99 ≤ 5.91 | ✅ |
| T-skew | leaf-none | Q1 cursor | P+A2(K=2048) | n/a | 0.61 / 0.91 |  |  |
| T-skew | root | Q2 -amount | P+A2(K=2048) | 0.69 / 0.90 | 0.61 / 0.86 | p50 ≤ 0.87, p99 ≤ 1.54 | ✅ |
| T-skew | mid-heavy | Q2 -amount | P+A2(K=2048) | 2.05 / 3.58 | 0.61 / 0.86 | p99 ≤ 5.86 | ✅ |
| T-skew | mid-light | Q2 -amount | P+A2(K=2048) | 2.63 / 4.50 | 0.61 / 0.86 | p99 ≤ 5.86 | ✅ |
| T-skew | leaf-max | Q2 -amount | P+A2(K=2048) | 1.15 / 1.77 | 0.61 / 0.86 | p99 ≤ 5.86 | ✅ |
| T-skew | leaf-none | Q2 -amount | P+A2(K=2048) | 0.78 / 0.96 | 0.61 / 0.86 | p99 ≤ 5.86 | ✅ |
| T-skew | root | Q3 filter | P+A2(K=2048) | 31.72 / 36.00 | 36.16 / 39.63 | p50 ≤ 39.97, p99 ≤ 48.05 | ✅ |
| T-skew | mid-heavy | Q3 filter | P+A2(K=2048) | 37.44 / 42.12 | 36.16 / 39.63 | p99 ≤ 59.44 | ✅ |
| T-skew | mid-light | Q3 filter | P+A2(K=2048) | 6.95 / 10.63 | 36.16 / 39.63 | p99 ≤ 59.44 | ✅ |
| T-skew | leaf-max | Q3 filter | P+A2(K=2048) | 26.09 / 30.69 | 36.16 / 39.63 | p99 ≤ 59.44 | ✅ |
| T-skew | leaf-none | Q3 filter | P+A2(K=2048) | 0.94 / 1.26 | 36.16 / 39.63 | p99 ≤ 59.44 | ✅ |
| T-skew | root | Q4 count | P+A2(K=2048) | 54.52 / 59.27 | 29.60 / 32.81 | p50 ≤ 32.76, p99 ≤ 39.87 | ❌ |
| T-skew | mid-heavy | Q4 count | P+A2(K=2048) | 125.87 / 146.12 | 29.60 / 32.81 | p99 ≤ 41.01 | ❌ |
| T-skew | mid-light | Q4 count | P+A2(K=2048) | 2.35 / 3.39 | 29.60 / 32.81 | p99 ≤ 41.01 | ✅ |
| T-skew | leaf-max | Q4 count | P+A2(K=2048) | 8.11 / 10.41 | 29.60 / 32.81 | p99 ≤ 41.01 | ✅ |
| T-skew | leaf-none | Q4 count | P+A2(K=2048) | 0.83 / 1.05 | 29.60 / 32.81 | p99 ≤ 41.01 | ✅ |
| T-skew | root | Q4 count filtered | P+A2(K=2048) | 30.35 / 36.23 | 34.87 / 41.17 | p50 ≤ 38.56, p99 ≤ 49.91 | ✅ |
| T-skew | mid-heavy | Q4 count filtered | P+A2(K=2048) | 36.67 / 41.97 | 34.87 / 41.17 | p99 ≤ 51.47 | ✅ |
| T-skew | mid-light | Q4 count filtered | P+A2(K=2048) | 6.59 / 9.73 | 34.87 / 41.17 | p99 ≤ 51.47 | ✅ |
| T-skew | leaf-max | Q4 count filtered | P+A2(K=2048) | 25.99 / 30.28 | 34.87 / 41.17 | p99 ≤ 51.47 | ✅ |
| T-skew | leaf-none | Q4 count filtered | P+A2(K=2048) | 0.92 / 1.11 | 34.87 / 41.17 | p99 ≤ 51.47 | ✅ |
| T-skew | root | Q5 aggregate | P+A2(K=2048) | 117.78 / 125.04 | 95.18 / 101.48 | p50 ≤ 104.90, p99 ≤ 122.27 | ❌ |
| T-skew | mid-heavy | Q5 aggregate | P+A2(K=2048) | 176.12 / 181.25 | 95.18 / 101.48 | p99 ≤ 126.85 | ❌ |
| T-skew | mid-light | Q5 aggregate | P+A2(K=2048) | 6.09 / 10.56 | 95.18 / 101.48 | p99 ≤ 126.85 | ✅ |
| T-skew | leaf-max | Q5 aggregate | P+A2(K=2048) | 32.60 / 37.48 | 95.18 / 101.48 | p99 ≤ 126.85 | ✅ |
| T-skew | leaf-none | Q5 aggregate | P+A2(K=2048) | 0.90 / 1.15 | 95.18 / 101.48 | p99 ≤ 126.85 | ✅ |
| T-skew | root | Q6 search S1 | P+A2(K=2048) | 2269.85 / 2298.21 | 1855.94 / 2294.40 | p50 ≤ 2041.73, p99 ≤ 2753.79 | ❌ |
| T-skew | mid-heavy | Q6 search S1 | P+A2(K=2048) | 3364.11 / 3561.36 | 1855.94 / 2294.40 | p99 ≤ 3441.61 | ❌ |
| T-skew | mid-light | Q6 search S1 | P+A2(K=2048) | 45.43 / 61.21 | 1855.94 / 2294.40 | p99 ≤ 3441.61 | ✅ |
| T-skew | leaf-max | Q6 search S1 | P+A2(K=2048) | 353.86 / 373.26 | 1855.94 / 2294.40 | p99 ≤ 3441.61 | ✅ |
| T-skew | leaf-none | Q6 search S1 | P+A2(K=2048) | 0.99 / 1.27 | 1855.94 / 2294.40 | p99 ≤ 3441.61 | ✅ |
| T-skew | root | Q6 search S2 | P+A2(K=2048) | 2301.61 / 2327.97 | 2289.10 / 2316.61 | p50 ≤ 2518.22, p99 ≤ 2780.43 | ✅ |
| T-skew | mid-heavy | Q6 search S2 | P+A2(K=2048) | 1726.12 / 1743.79 | 2289.10 / 2316.61 | p99 ≤ 3474.91 | ✅ |
| T-skew | mid-light | Q6 search S2 | P+A2(K=2048) | 205.14 / 217.03 | 2289.10 / 2316.61 | p99 ≤ 3474.91 | ✅ |
| T-skew | leaf-max | Q6 search S2 | P+A2(K=2048) | 315.44 / 344.17 | 2289.10 / 2316.61 | p99 ≤ 3474.91 | ✅ |
| T-skew | leaf-none | Q6 search S2 | P+A2(K=2048) | 150.16 / 159.71 | 2289.10 / 2316.61 | p99 ≤ 3474.91 | ✅ |
| T-skew | root | Q7 get in reach | P+A2(K=2048) | 0.29 / 0.32 | 0.25 / 0.29 | p99 ≤ 0.55 | ✅ |
| T-skew | mid-heavy | Q7 get in reach | P+A2(K=2048) | 0.78 / 0.89 | 0.25 / 0.29 | p99 ≤ 0.55 | ❌ |
| T-skew | mid-light | Q7 get in reach | P+A2(K=2048) | 0.32 / 0.36 | 0.25 / 0.29 | p99 ≤ 0.55 | ✅ |
| T-skew | leaf-max | Q7 get in reach | P+A2(K=2048) | 0.30 / 0.35 | 0.25 / 0.29 | p99 ≤ 0.55 | ✅ |
| T-skew | leaf-none | Q7 get in reach | P+A2(K=2048) | n/a | 0.25 / 0.29 |  |  |
| T-skew | root | Q7 get out of reach | P+A2(K=2048) | n/a | n/a |  |  |
| T-skew | mid-heavy | Q7 get out of reach | P+A2(K=2048) | 0.78 / 0.99 | n/a |  |  |
| T-skew | mid-light | Q7 get out of reach | P+A2(K=2048) | 0.31 / 0.36 | n/a |  |  |
| T-skew | leaf-max | Q7 get out of reach | P+A2(K=2048) | 0.29 / 0.35 | n/a |  |  |
| T-skew | leaf-none | Q7 get out of reach | P+A2(K=2048) | 0.29 / 0.35 | n/a |  |  |
| T-skew | root | Q8 insert | P+A2(K=2048) | 0.28 / 0.33 | 0.27 / 0.33 | p99 ≤ 0.83 | ✅ |
| T-skew | mid-heavy | Q8 insert | P+A2(K=2048) | 0.80 / 0.90 | 0.27 / 0.33 | p99 ≤ 0.83 | ❌ |
| T-skew | mid-light | Q8 insert | P+A2(K=2048) | 0.31 / 0.41 | 0.27 / 0.33 | p99 ≤ 0.83 | ✅ |
| T-skew | leaf-max | Q8 insert | P+A2(K=2048) | 0.29 / 0.38 | 0.27 / 0.33 | p99 ≤ 0.83 | ✅ |
| T-skew | leaf-none | Q8 insert | P+A2(K=2048) | 0.29 / 0.35 | 0.27 / 0.33 | p99 ≤ 0.83 | ✅ |
| T-skew | root | Q8 update amount | P+A2(K=2048) | 0.56 / 0.68 | 0.53 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | mid-heavy | Q8 update amount | P+A2(K=2048) | 2.09 / 2.53 | 0.53 / 0.61 | p99 ≤ 1.11 | ❌ |
| T-skew | mid-light | Q8 update amount | P+A2(K=2048) | 0.64 / 0.76 | 0.53 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | leaf-max | Q8 update amount | P+A2(K=2048) | 0.58 / 0.76 | 0.53 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | leaf-none | Q8 update amount | P+A2(K=2048) | n/a | 0.53 / 0.61 |  |  |
| T-skew | root | Q8 update node | P+A2(K=2048) | 0.65 / 0.82 | 0.54 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | mid-heavy | Q8 update node | P+A2(K=2048) | 2.18 / 2.44 | 0.54 / 0.61 | p99 ≤ 1.11 | ❌ |
| T-skew | mid-light | Q8 update node | P+A2(K=2048) | 0.74 / 0.89 | 0.54 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | leaf-max | Q8 update node | P+A2(K=2048) | 0.68 / 0.76 | 0.54 / 0.61 | p99 ≤ 1.11 | ✅ |
| T-skew | leaf-none | Q8 update node | P+A2(K=2048) | n/a | 0.54 / 0.61 |  |  |
