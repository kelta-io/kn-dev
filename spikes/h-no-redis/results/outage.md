### sessions (read + touch at 100/s, 1 s op timeout)
```
ops=11424 failed=979; readable_after 200 200
failure kinds: {"revision_conflict_on_u.tenant-o.o-10.724dbbc037bf4067bfa9f18": 3, "revision_conflict_on_u.tenant-o.o-101.50374d9342d04ea7b7133a": 1, "revision_conflict_on_u.tenant-o.o-145.7730df6fde8243228cd979": 1, "revision_conflict_on_u.tenant-o.o-154.36ca63a1dde2477e8df336": 1, "revision_conflict_on_u.tenant-o.o-165.997f79d687224567b54087": 1, "revision_conflict_on_u.tenant-o.o-27.8080067e90414c86824f688": 1, "revision_conflict_on_u.tenant-o.o-36.c024d84f0cd84b21a802c6d": 1, "revision_conflict_on_u.tenant-o.o-41.fa178bd87166471db50380d": 1, "revision_conflict_on_u.tenant-o.o-47.b7ff3132362a49e0a43ec99": 1, "revision_conflict_on_u.tenant-o.o-65.aca4fb282e93437c8e717c3": 1, "revision_conflict_on_u.tenant-o.o-82.74e0a2151e2d491499817ca": 1, "session_entry:_timed_out": 961, "session_read_timed_out_after_1000_ms": 5}
outage kill=1793441585331 start=1793441600334 (15003 ms down): first failure at kill+26 ms, last failure at start+1082 ms, first success at start+101 ms; latency before (p50/p90/p99/max ms) 0.44 / 0.49 / 0.58 / 2.16
```

### revocation during the outage (20/s, writer retries every 100 ms)
| run | listener | received | p50 ms | p90 ms | p99 ms | max ms |
|---|---|---|---|---|---|---|
| outage run | L1.log | 1600/1600 | 0.34 | 0.41 | 0.79 | 16035.51 |
| outage run | L2.log | 1600/1600 | 0.35 | 0.41 | 0.65 | 16035.02 |
| outage run | L3.log | 1600/1600 | 0.35 | 0.41 | 0.78 | 16035.33 |
| outage run | **all listeners** | 4800 samples | 0.35 | 0.41 | 0.78 | 16035.51 |
| outage run | (writer put->ack) | 1600 acked, 1 retried | 0.28 | 0.34 | 0.46 | 16028.98 |

markers whose first attempt fell in the outage window: 22; retried: 1
listener # end entries=1600 last_revision=1614 resubscribes=1
listener # end entries=1600 last_revision=1614 resubscribes=1
listener # end entries=1600 last_revision=1614 resubscribes=1

### caches during the outage (writer every 200 ms, TTL 2 s)
| run | reader | versions | staleness p50 / p90 / p99 / max ms (invalidation published) | invalidation lost | bounded by TTL | counters |
|---|---|---|---|---|---|---|
| outage run | cache-inv1.log | 595 | 2.0 / 2.0 / 2.0 / 262.0 | 31 commits, max 1802 ms | yes | reads=130000 loads=567 invalidations=626 flushes=1 |
| outage run | cache-inv2.log | 595 | 2.0 / 2.0 / 2.0 / 261.0 | 31 commits, max 1803 ms | yes | reads=129995 loads=565 invalidations=626 flushes=1 |
edge       6 # heartbeat_put_failures 16
edge       6 # watch_restarts 0
