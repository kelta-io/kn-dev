binding overhead, 10000 sequential tx per variant, 1 connection, via PgBouncer
| variant | p50 µs | p99 µs | mean µs | p50 over raw µs | p99 over raw µs |
|---|---|---|---|---|---|
| Raw | 547.8 | 774.4 | 563.5 | +0.0 | +0.0 |
| TenantPipelined | 599.2 | 784.2 | 621.0 | +51.4 | +9.8 |
| TenantParameterized | 700.0 | 880.5 | 720.6 | +152.2 | +106.1 |
| Platform | 599.0 | 851.1 | 612.4 | +51.2 | +76.8 |

whole tenant transaction: begin_tenant + SELECT page + SELECT COUNT + COMMIT
| read | n | p50 µs | p99 µs |
|---|---|---|---|
| page read, reference policies, RLS only | 2000 | 6542.4 | 6977.3 |
| page read, reference policies + tenant predicate (kn_db::query) | 2000 | 1214.6 | 1785.0 |
| page read, role-split policy, RLS only | 2000 | 2414.8 | 2644.7 |
| page read, role-split policy + tenant predicate | 2000 | 1498.6 | 1755.5 |
