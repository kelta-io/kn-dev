binding overhead, 10000 sequential tx per variant, 1 connection, direct
| variant | p50 µs | p99 µs | mean µs | p50 over raw µs | p99 over raw µs |
|---|---|---|---|---|---|
| Raw | 235.3 | 374.3 | 240.6 | +0.0 | +0.0 |
| TenantPipelined | 273.5 | 431.1 | 286.5 | +38.3 | +56.8 |
| TenantParameterized | 325.4 | 465.3 | 320.1 | +90.1 | +91.0 |
| Platform | 286.0 | 489.5 | 298.6 | +50.7 | +115.2 |

whole tenant transaction: begin_tenant + SELECT page + SELECT COUNT + COMMIT
| read | n | p50 µs | p99 µs |
|---|---|---|---|
| page read, reference policies, RLS only | 2000 | 6603.4 | 6848.0 |
| page read, reference policies + tenant predicate (kn_db::query) | 2000 | 1430.7 | 1519.8 |
| page read, role-split policy, RLS only | 2000 | 2088.1 | 2230.5 |
| page read, role-split policy + tenant predicate | 2000 | 1198.8 | 1243.0 |
