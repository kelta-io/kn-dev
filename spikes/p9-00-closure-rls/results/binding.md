# The binding's cost

`begin_tenant`'s one message (`BEGIN` and the `set_config` calls), 10,000 each, interleaved, through PgBouncer, with E2 F2 in place (p50 / p99 ms; the rollback is not timed).

| Binding | p50 / p99 |
|---|---|
| tenant only (today) | 0.206 / 0.311 |
| tenant and a non-root node | 0.208 / 0.327 |
| tenant and the root node, taking the root role (C10) | 0.211 / 0.325 |
