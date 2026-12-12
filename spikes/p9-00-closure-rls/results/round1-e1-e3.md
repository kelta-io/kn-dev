# Round 1: the policy forms under P on T-bal

p50 / p99 in ms, client round trip through PgBouncer. `B`: the baseline at the tenant's root (no policy, no predicate).

| Tree | Point | Query | Config | p50 / p99 | B p50 / p99 | Target | Pass |
|---|---|---|---|---|---|---|---|
| T-bal | root | Q1 page 1 | B | 0.40 / 0.72 | 0.40 / 0.72 |  |  |
| T-bal | root | Q1 page 20 | B | 2.31 / 2.71 | 2.31 / 2.71 |  |  |
| T-bal | root | Q1 cursor | B | 0.41 / 0.66 | 0.41 / 0.66 |  |  |
| T-bal | root | Q4 count | B | 26.38 / 28.68 | 26.38 / 28.68 |  |  |
| T-bal | root | Q4 count filtered | B | 36.46 / 40.43 | 36.46 / 40.43 |  |  |
| T-bal | root | Q5 aggregate | B | 96.60 / 101.28 | 96.60 / 101.28 |  |  |
| T-bal | root | Q1 page 1 | P E1 F0 | 1.21 / 1.70 | 0.39 / 0.61 | p50 ≤ 0.63, p99 ≤ 1.23 | ❌ |
| T-bal | mid | Q1 page 1 | P E1 F0 | 0.66 / 1.14 | 0.39 / 0.61 | p99 ≤ 5.61 | ✅ |
| T-bal | leaf | Q1 page 1 | P E1 F0 | 163.83 / 212.39 | 0.39 / 0.61 | p99 ≤ 5.61 | ❌ |
| T-bal | root | Q1 page 20 | P E1 F0 | 3.59 / 4.56 | 2.34 / 2.86 | p50 ≤ 2.78, p99 ≤ 3.93 | ❌ |
| T-bal | mid | Q1 page 20 | P E1 F0 | 5.75 / 8.54 | 2.34 / 2.86 | p99 ≤ 7.86 | ❌ |
| T-bal | leaf | Q1 page 20 | P E1 F0 | 460.02 / 502.16 | 2.34 / 2.86 | p99 ≤ 7.86 | ❌ |
| T-bal | root | Q1 cursor | P E1 F0 | 1.24 / 1.68 | 0.40 / 0.63 | p50 ≤ 0.65, p99 ≤ 1.26 | ❌ |
| T-bal | mid | Q1 cursor | P E1 F0 | 0.67 / 1.07 | 0.40 / 0.63 | p99 ≤ 5.63 | ✅ |
| T-bal | leaf | Q1 cursor | P E1 F0 | n/a | 0.40 / 0.63 |  |  |
| T-bal | root | Q4 count | P E1 F0 | 287.37 / 313.83 | 26.52 / 29.76 | p50 ≤ 29.38, p99 ≤ 36.21 | ❌ |
| T-bal | mid | Q4 count | P E1 F0 | 129.17 / 152.74 | 26.52 / 29.76 | p99 ≤ 37.20 | ❌ |
| T-bal | leaf | Q4 count | P E1 F0 | 94.42 / 99.25 | 26.52 / 29.76 | p99 ≤ 37.20 | ❌ |
| T-bal | root | Q4 count filtered | P E1 F0 | 256.65 / 278.62 | 37.35 / 39.67 | p50 ≤ 41.28, p99 ≤ 48.10 | ❌ |
| T-bal | mid | Q4 count filtered | P E1 F0 | 88.76 / 93.11 | 37.35 / 39.67 | p99 ≤ 49.59 | ❌ |
| T-bal | leaf | Q4 count filtered | P E1 F0 | 82.45 / 90.32 | 37.35 / 39.67 | p99 ≤ 49.59 | ❌ |
| T-bal | root | Q5 aggregate | P E1 F0 | 503.10 / 533.45 | 96.11 / 103.73 | p50 ≤ 105.92, p99 ≤ 124.98 | ❌ |
| T-bal | mid | Q5 aggregate | P E1 F0 | 305.07 / 327.24 | 96.11 / 103.73 | p99 ≤ 129.67 | ❌ |
| T-bal | leaf | Q5 aggregate | P E1 F0 | 260.73 / 283.40 | 96.11 / 103.73 | p99 ≤ 129.67 | ❌ |
| T-bal | root | Q1 page 1 | P E1 F1 | 0.45 / 0.68 | 0.39 / 0.55 | p50 ≤ 0.63, p99 ≤ 1.16 | ✅ |
| T-bal | mid | Q1 page 1 | P E1 F1 | 0.66 / 1.09 | 0.39 / 0.55 | p99 ≤ 5.55 | ✅ |
| T-bal | leaf | Q1 page 1 | P E1 F1 | 160.88 / 184.99 | 0.39 / 0.55 | p99 ≤ 5.55 | ❌ |
| T-bal | root | Q1 page 20 | P E1 F1 | 2.61 / 3.22 | 2.34 / 2.98 | p50 ≤ 2.77, p99 ≤ 4.07 | ✅ |
| T-bal | mid | Q1 page 20 | P E1 F1 | 5.33 / 7.99 | 2.34 / 2.98 | p99 ≤ 7.98 | ❌ |
| T-bal | leaf | Q1 page 20 | P E1 F1 | 440.08 / 470.85 | 2.34 / 2.98 | p99 ≤ 7.98 | ❌ |
| T-bal | root | Q1 cursor | P E1 F1 | 0.46 / 0.66 | 0.41 / 0.69 | p50 ≤ 0.66, p99 ≤ 1.33 | ✅ |
| T-bal | mid | Q1 cursor | P E1 F1 | 0.65 / 0.86 | 0.41 / 0.69 | p99 ≤ 5.69 | ✅ |
| T-bal | leaf | Q1 cursor | P E1 F1 | n/a | 0.41 / 0.69 |  |  |
| T-bal | root | Q4 count | P E1 F1 | 246.64 / 266.97 | 26.29 / 28.31 | p50 ≤ 29.12, p99 ≤ 34.47 | ❌ |
| T-bal | mid | Q4 count | P E1 F1 | 136.21 / 158.78 | 26.29 / 28.31 | p99 ≤ 35.39 | ❌ |
| T-bal | leaf | Q4 count | P E1 F1 | 100.48 / 120.31 | 26.29 / 28.31 | p99 ≤ 35.39 | ❌ |
| T-bal | root | Q4 count filtered | P E1 F1 | 103.39 / 125.64 | 35.12 / 38.42 | p50 ≤ 38.84, p99 ≤ 46.61 | ❌ |
| T-bal | mid | Q4 count filtered | P E1 F1 | 87.34 / 92.46 | 35.12 / 38.42 | p99 ≤ 48.03 | ❌ |
| T-bal | leaf | Q4 count filtered | P E1 F1 | 81.33 / 86.90 | 35.12 / 38.42 | p99 ≤ 48.03 | ❌ |
| T-bal | root | Q5 aggregate | P E1 F1 | 445.42 / 456.92 | 94.69 / 99.08 | p50 ≤ 104.36, p99 ≤ 119.40 | ❌ |
| T-bal | mid | Q5 aggregate | P E1 F1 | 306.87 / 315.34 | 94.69 / 99.08 | p99 ≤ 123.86 | ❌ |
| T-bal | leaf | Q5 aggregate | P E1 F1 | 253.63 / 305.72 | 94.69 / 99.08 | p99 ≤ 123.86 | ❌ |
| T-bal | root | Q1 page 1 | P E2 F0 | 1.31 / 1.81 | 0.42 / 0.65 | p50 ≤ 0.66, p99 ≤ 1.28 | ❌ |
| T-bal | mid | Q1 page 1 | P E2 F0 | 0.67 / 1.20 | 0.42 / 0.65 | p99 ≤ 5.65 | ✅ |
| T-bal | leaf | Q1 page 1 | P E2 F0 | 163.49 / 191.63 | 0.42 / 0.65 | p99 ≤ 5.65 | ❌ |
| T-bal | root | Q1 page 20 | P E2 F0 | 3.93 / 5.07 | 2.56 / 3.08 | p50 ≤ 3.01, p99 ≤ 4.19 | ❌ |
| T-bal | mid | Q1 page 20 | P E2 F0 | 6.40 / 8.84 | 2.56 / 3.08 | p99 ≤ 8.08 | ❌ |
| T-bal | leaf | Q1 page 20 | P E2 F0 | 471.45 / 551.20 | 2.56 / 3.08 | p99 ≤ 8.08 | ❌ |
| T-bal | root | Q1 cursor | P E2 F0 | 1.33 / 1.78 | 0.42 / 0.66 | p50 ≤ 0.67, p99 ≤ 1.30 | ❌ |
| T-bal | mid | Q1 cursor | P E2 F0 | 0.67 / 1.05 | 0.42 / 0.66 | p99 ≤ 5.66 | ✅ |
| T-bal | leaf | Q1 cursor | P E2 F0 | n/a | 0.42 / 0.66 |  |  |
| T-bal | root | Q4 count | P E2 F0 | 254.37 / 265.14 | 34.11 / 38.02 | p50 ≤ 37.73, p99 ≤ 46.13 | ❌ |
| T-bal | mid | Q4 count | P E2 F0 | 91.36 / 95.67 | 34.11 / 38.02 | p99 ≤ 47.53 | ❌ |
| T-bal | leaf | Q4 count | P E2 F0 | 61.52 / 66.73 | 34.11 / 38.02 | p99 ≤ 47.53 | ❌ |
| T-bal | root | Q4 count filtered | P E2 F0 | 60.73 / 66.99 | 31.57 / 34.89 | p50 ≤ 34.93, p99 ≤ 42.37 | ❌ |
| T-bal | mid | Q4 count filtered | P E2 F0 | 34.15 / 41.55 | 31.57 / 34.89 | p99 ≤ 43.62 | ✅ |
| T-bal | leaf | Q4 count filtered | P E2 F0 | 32.10 / 35.36 | 31.57 / 34.89 | p99 ≤ 43.62 | ✅ |
| T-bal | root | Q5 aggregate | P E2 F0 | 318.76 / 327.22 | 107.65 / 124.40 | p50 ≤ 118.62, p99 ≤ 149.78 | ❌ |
| T-bal | mid | Q5 aggregate | P E2 F0 | 94.13 / 98.31 | 107.65 / 124.40 | p99 ≤ 155.50 | ✅ |
| T-bal | leaf | Q5 aggregate | P E2 F0 | 55.96 / 60.78 | 107.65 / 124.40 | p99 ≤ 155.50 | ✅ |
| T-bal | root | Q1 page 1 | P E2 F1 | 0.45 / 0.71 | 0.41 / 0.63 | p50 ≤ 0.65, p99 ≤ 1.26 | ✅ |
| T-bal | mid | Q1 page 1 | P E2 F1 | 0.67 / 1.18 | 0.41 / 0.63 | p99 ≤ 5.63 | ✅ |
| T-bal | leaf | Q1 page 1 | P E2 F1 | 176.50 / 199.65 | 0.41 / 0.63 | p99 ≤ 5.63 | ❌ |
| T-bal | root | Q1 page 20 | P E2 F1 | 2.87 / 3.69 | 2.56 / 3.17 | p50 ≤ 3.02, p99 ≤ 4.30 | ✅ |
| T-bal | mid | Q1 page 20 | P E2 F1 | 6.06 / 8.80 | 2.56 / 3.17 | p99 ≤ 8.17 | ❌ |
| T-bal | leaf | Q1 page 20 | P E2 F1 | 482.43 / 544.63 | 2.56 / 3.17 | p99 ≤ 8.17 | ❌ |
| T-bal | root | Q1 cursor | P E2 F1 | 0.47 / 0.74 | 0.43 / 0.64 | p50 ≤ 0.67, p99 ≤ 1.27 | ✅ |
| T-bal | mid | Q1 cursor | P E2 F1 | 0.67 / 0.97 | 0.43 / 0.64 | p99 ≤ 5.64 | ✅ |
| T-bal | leaf | Q1 cursor | P E2 F1 | n/a | 0.43 / 0.64 |  |  |
| T-bal | root | Q4 count | P E2 F1 | 210.26 / 218.34 | 34.52 / 36.05 | p50 ≤ 38.18, p99 ≤ 43.75 | ❌ |
| T-bal | mid | Q4 count | P E2 F1 | 94.22 / 98.09 | 34.52 / 36.05 | p99 ≤ 45.06 | ❌ |
| T-bal | leaf | Q4 count | P E2 F1 | 64.05 / 71.76 | 34.52 / 36.05 | p99 ≤ 45.06 | ❌ |
| T-bal | root | Q4 count filtered | P E2 F1 | 52.93 / 55.52 | 36.42 / 39.21 | p50 ≤ 40.27, p99 ≤ 47.56 | ❌ |
| T-bal | mid | Q4 count filtered | P E2 F1 | 33.01 / 35.54 | 36.42 / 39.21 | p99 ≤ 49.02 | ✅ |
| T-bal | leaf | Q4 count filtered | P E2 F1 | 27.34 / 29.94 | 36.42 / 39.21 | p99 ≤ 49.02 | ✅ |
| T-bal | root | Q5 aggregate | P E2 F1 | 267.57 / 276.40 | 111.62 / 123.01 | p50 ≤ 122.98, p99 ≤ 148.11 | ❌ |
| T-bal | mid | Q5 aggregate | P E2 F1 | 98.14 / 100.95 | 111.62 / 123.01 | p99 ≤ 153.76 | ✅ |
| T-bal | leaf | Q5 aggregate | P E2 F1 | 59.37 / 66.38 | 111.62 / 123.01 | p99 ≤ 153.76 | ✅ |
| T-bal | root | Q1 page 1 | P E3 F0 | 3023.53 / 3061.45 | 0.41 / 0.60 | p50 ≤ 0.65, p99 ≤ 1.22 | ❌ |
| T-bal | mid | Q1 page 1 | P E3 F0 | 339.23 / 345.22 | 0.41 / 0.60 | p99 ≤ 5.60 | ❌ |
| T-bal | leaf | Q1 page 1 | P E3 F0 | 0.72 / 1.08 | 0.41 / 0.60 | p99 ≤ 5.60 | ✅ |
| T-bal | root | Q1 page 20 | P E3 F0 | 2939.69 / 3054.41 | 2.58 / 3.39 | p50 ≤ 3.03, p99 ≤ 4.56 | ❌ |
| T-bal | mid | Q1 page 20 | P E3 F0 | 329.41 / 345.94 | 2.58 / 3.39 | p99 ≤ 8.39 | ❌ |
| T-bal | leaf | Q1 page 20 | P E3 F0 | 0.64 / 0.97 | 2.58 / 3.39 | p99 ≤ 8.39 | ✅ |
| T-bal | root | Q1 cursor | P E3 F0 | 2920.27 / 3013.94 | 0.42 / 0.61 | p50 ≤ 0.66, p99 ≤ 1.23 | ❌ |
| T-bal | mid | Q1 cursor | P E3 F0 | 324.53 / 350.32 | 0.42 / 0.61 | p99 ≤ 5.61 | ❌ |
| T-bal | leaf | Q1 cursor | P E3 F0 | n/a | 0.42 / 0.61 |  |  |
| T-bal | root | Q4 count | P E3 F0 | 206.47 / 217.88 | 34.27 / 35.45 | p50 ≤ 37.90, p99 ≤ 43.04 | ❌ |
| T-bal | mid | Q4 count | P E3 F0 | 23.56 / 25.17 | 34.27 / 35.45 | p99 ≤ 44.31 | ✅ |
| T-bal | leaf | Q4 count | P E3 F0 | 0.36 / 0.50 | 34.27 / 35.45 | p99 ≤ 44.31 | ✅ |
| T-bal | root | Q4 count filtered | P E3 F0 | 474.72 / 517.95 | 32.06 / 35.86 | p50 ≤ 35.47, p99 ≤ 43.53 | ❌ |
| T-bal | mid | Q4 count filtered | P E3 F0 | 54.97 / 66.75 | 32.06 / 35.86 | p99 ≤ 44.83 | ❌ |
| T-bal | leaf | Q4 count filtered | P E3 F0 | 0.34 / 0.60 | 32.06 / 35.86 | p99 ≤ 44.83 | ✅ |
| T-bal | root | Q5 aggregate | P E3 F0 | 706.23 / 753.32 | 113.22 / 123.87 | p50 ≤ 124.74, p99 ≤ 149.15 | ❌ |
| T-bal | mid | Q5 aggregate | P E3 F0 | 80.10 / 93.20 | 113.22 / 123.87 | p99 ≤ 154.84 | ✅ |
| T-bal | leaf | Q5 aggregate | P E3 F0 | 0.39 / 0.68 | 113.22 / 123.87 | p99 ≤ 154.84 | ✅ |
| T-bal | root | Q1 page 1 | P E3 F1 | 0.44 / 0.66 | 0.40 / 0.61 | p50 ≤ 0.64, p99 ≤ 1.23 | ✅ |
| T-bal | mid | Q1 page 1 | P E3 F1 | 1.25 / 1.69 | 0.40 / 0.61 | p99 ≤ 5.61 | ✅ |
| T-bal | leaf | Q1 page 1 | P E3 F1 | 156.32 / 182.61 | 0.40 / 0.61 | p99 ≤ 5.61 | ❌ |
| T-bal | root | Q1 page 20 | P E3 F1 | 2.90 / 3.52 | 2.53 / 3.04 | p50 ≤ 2.99, p99 ≤ 4.15 | ✅ |
| T-bal | mid | Q1 page 20 | P E3 F1 | 17.68 / 20.53 | 2.53 / 3.04 | p99 ≤ 8.04 | ❌ |
| T-bal | leaf | Q1 page 20 | P E3 F1 | 427.82 / 472.09 | 2.53 / 3.04 | p99 ≤ 8.04 | ❌ |
| T-bal | root | Q1 cursor | P E3 F1 | 0.46 / 0.75 | 0.42 / 0.58 | p50 ≤ 0.66, p99 ≤ 1.20 | ✅ |
| T-bal | mid | Q1 cursor | P E3 F1 | 1.13 / 1.38 | 0.42 / 0.58 | p99 ≤ 5.58 | ✅ |
| T-bal | leaf | Q1 cursor | P E3 F1 | n/a | 0.42 / 0.58 |  |  |
| T-bal | root | Q4 count | P E3 F1 | 207.73 / 215.34 | 33.96 / 36.10 | p50 ≤ 37.56, p99 ≤ 43.82 | ❌ |
| T-bal | mid | Q4 count | P E3 F1 | 1303.22 / 1320.30 | 33.96 / 36.10 | p99 ≤ 45.13 | ❌ |
| T-bal | leaf | Q4 count | P E3 F1 | 46.92 / 54.56 | 33.96 / 36.10 | p99 ≤ 45.13 | ❌ |
| T-bal | root | Q4 count filtered | P E3 F1 | 51.13 / 53.43 | 32.51 / 39.82 | p50 ≤ 35.97, p99 ≤ 48.29 | ❌ |
| T-bal | mid | Q4 count filtered | P E3 F1 | 185.33 / 191.99 | 32.51 / 39.82 | p99 ≤ 49.78 | ❌ |
| T-bal | leaf | Q4 count filtered | P E3 F1 | 24.06 / 27.22 | 32.51 / 39.82 | p99 ≤ 49.78 | ✅ |
| T-bal | root | Q5 aggregate | P E3 F1 | 264.52 / 272.08 | 112.60 / 117.36 | p50 ≤ 124.06, p99 ≤ 141.33 | ❌ |
| T-bal | mid | Q5 aggregate | P E3 F1 | 1305.66 / 1324.63 | 112.60 / 117.36 | p99 ≤ 146.70 | ❌ |
| T-bal | leaf | Q5 aggregate | P E3 F1 | 41.60 / 44.29 | 112.60 / 117.36 | p99 ≤ 146.70 | ✅ |
