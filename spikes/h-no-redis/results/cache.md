| run | reader | versions | staleness p50 / p90 / p99 / max ms (invalidation published) | invalidation lost | bounded by TTL | counters |
|---|---|---|---|---|---|---|
| steady | inv1.log | 151 | 2.0 / 2.0 / 3.0 / 3.0 | - | yes | reads=33001 loads=152 invalidations=151 flushes=0 |
| steady | inv2.log | 151 | 2.0 / 2.0 / 3.0 / 3.0 | - | yes | reads=33000 loads=152 invalidations=151 flushes=0 |
| steady | noinv.log | 151 | 1000.0 / 1801.0 / 2000.0 / 2001.0 | - | yes | reads=33001 loads=17 invalidations=0 flushes=0 |
