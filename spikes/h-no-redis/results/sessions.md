| run | op | n | p50 µs | p90 µs | p99 µs | max µs | ops/s | errors |
|---|---|---|---|---|---|---|---|---|
| 2.10 bucket, c=1, 10k stored | create (anonymous) | 2000 | 203 | 246 | 298 | 823 | 4843 | 0 |
| 2.10 bucket, c=1, 10k stored | sign-in (create + delete anon) | 2000 | 455 | 521 | 623 | 1644 | 2184 | 0 |
| 2.10 bucket, c=1, 10k stored | read | 2000 | 187 | 226 | 265 | 3836 | 5135 | 0 |
| 2.10 bucket, c=1, 10k stored | touch (CAS update, slides expiry) | 2000 | 237 | 276 | 333 | 1596 | 4240 | 0 |
| 2.10 bucket, c=1, 10k stored | list user's sessions (subject filter) | 200 | 1334 | 1645 | 3258 | 3960 | 742 | 0 |
| 2.10 bucket, c=1, 10k stored | revoke (delete) | 1000 | 243 | 304 | 343 | 399 | 4028 | 0 |
| 2.10 bucket, c=1, 10k stored | sign out everywhere (list + delete) | 200 | 2417 | 2714 | 5270 | 9056 | 401 | 0 |
| 2.10 bucket, c=32, 10k stored | create (anonymous) | 5000 | 1113 | 1443 | 2396 | 2654 | 27044 | 0 |
| 2.10 bucket, c=32, 10k stored | sign-in (create + delete anon) | 5000 | 1725 | 2417 | 3161 | 7793 | 17137 | 0 |
| 2.10 bucket, c=32, 10k stored | read | 5000 | 543 | 703 | 1632 | 7250 | 49459 | 0 |
| 2.10 bucket, c=32, 10k stored | touch (CAS update, slides expiry) | 5000 | 1213 | 1597 | 2423 | 2936 | 23986 | 0 |
| 2.10 bucket, c=32, 10k stored | list user's sessions (subject filter) | 200 | 54607 | 61141 | 65342 | 66796 | 591 | 0 |
| 2.10 bucket, c=32, 10k stored | revoke (delete) | 2500 | 710 | 845 | 1158 | 1250 | 43892 | 0 |
| 2.10 bucket, c=32, 10k stored | sign out everywhere (list + delete) | 200 | 72224 | 82284 | 82949 | 83757 | 454 | 0 |
| 2.11 per-key TTL, c=1, 10k stored | create (anonymous) | 2000 | 217 | 237 | 276 | 1468 | 4552 | 0 |
| 2.11 per-key TTL, c=1, 10k stored | sign-in (create + delete anon) | 2000 | 484 | 520 | 561 | 5705 | 2048 | 0 |
| 2.11 per-key TTL, c=1, 10k stored | read | 2000 | 187 | 218 | 250 | 2375 | 5138 | 0 |
| 2.11 per-key TTL, c=1, 10k stored | touch (CAS update, slides expiry) | 2000 | 243 | 270 | 303 | 1414 | 3995 | 0 |
| 2.11 per-key TTL, c=1, 10k stored | list user's sessions (subject filter) | 200 | 1389 | 1567 | 3937 | 4167 | 680 | 0 |
| 2.11 per-key TTL, c=1, 10k stored | revoke (delete) | 1000 | 212 | 236 | 275 | 1148 | 4697 | 0 |
| 2.11 per-key TTL, c=1, 10k stored | sign out everywhere (list + delete) | 200 | 2437 | 2708 | 3665 | 6884 | 415 | 0 |
