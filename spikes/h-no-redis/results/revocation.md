| run | listener | received | p50 ms | p90 ms | p99 ms | max ms |
|---|---|---|---|---|---|---|
| paced 100/s | L1.log | 3000/3000 | 0.33 | 0.38 | 0.44 | 0.82 |
| paced 100/s | L2.log | 3000/3000 | 0.33 | 0.39 | 0.45 | 0.74 |
| paced 100/s | L3.log | 3000/3000 | 0.31 | 0.37 | 0.42 | 0.73 |
| paced 100/s | **all listeners** | 9000 samples | 0.32 | 0.38 | 0.44 | 0.82 |
| paced 100/s | (writer put->ack) | 3000 acked, 0 retried | 0.26 | 0.31 | 0.37 | 0.65 |
| burst 2000, 64 in flight | L1.log | 2000/2000 | 2.94 | 4.26 | 7.03 | 7.14 |
| burst 2000, 64 in flight | L2.log | 2000/2000 | 3.03 | 4.34 | 5.91 | 6.53 |
| burst 2000, 64 in flight | L3.log | 2000/2000 | 3.11 | 4.76 | 5.74 | 6.55 |
| burst 2000, 64 in flight | **all listeners** | 6000 samples | 3.03 | 4.35 | 6.54 | 7.14 |
| burst 2000, 64 in flight | (writer put->ack) | 2000 acked, 0 retried | 2.95 | 4.02 | 5.92 | 6.17 |
