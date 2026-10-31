# Conversion runs

| run | public s | tenant s | WAL public MB | WAL tenant MB | db MB before | peak extra disk MB | pg_wal MB start / peak |
|---|---|---|---|---|---|---|---|
| Aplain-r1 | 76.6 | 19.0 | 5906 | 466 | 7129 | 5815 | 7184 / 7184 |
| A-r1 | 76.7 | 18.7 | 5906 | 466 | 7129 | 5835 | 7184 / 7184 |
| A-r2 | 76.0 | 18.6 | 5907 | 466 | 7129 | 5838 | 7184 / 7184 |
| B-r1 | 79.9 | 39.6 | 5920 | 567 | 7129 | 6502 | 7184 / 7184 |
| B-r2 | 79.6 | 39.7 | 5920 | 566 | 7129 | 6501 | 7184 / 7184 |

Longest single-table exclusive lock (ALTER for A, swap for B; per phase):

| run | phase | step | table | ms | WAL MB |
|---|---|---|---|---|---|
| Aplain-r1 | public | alter table | public.flow_step_log | 57742.5 | 5278 |
| Aplain-r1 | tenant | alter table | tn_01.obj_001 | 187.0 | 15 |
| A-r1 | public | alter table | public.flow_step_log | 57894.5 | 5287 |
| A-r1 | tenant | alter table | tn_01.obj_001 | 141.6 | 15 |
| A-r2 | public | alter table | public.flow_step_log | 57044.3 | 5274 |
| A-r2 | tenant | alter table | tn_01.obj_001 | 141.1 | 17 |
| B-r1 | public | swap | public.ai_agent | 10.7 | 0 |
| B-r1 | tenant | swap | tn_02.obj_072 | 7.0 | 0 |
| B-r2 | public | swap | public.ai_agent | 9.7 | 0 |
| B-r2 | tenant | swap | tn_01.obj_001 | 5.2 | 0 |

Step totals (ms, WAL MB):

| run | phase | step | ms | WAL MB |
|---|---|---|---|---|
| B-r1 | public | plan+preflight scan (538 cols) | 6236.1 | 0 |
| B-r1 | public | save legacy actor values | 9.7 | 0 |
| B-r1 | public | drop policies | 23.7 | 0 |
| B-r1 | public | drop FKs | 64.6 | 0 |
| B-r1 | public | copy + indexes (all) | 69755.4 | 5909 |
| B-r1 | public | swap (all) | 1184.2 | 6 |
| B-r1 | public | add FKs NOT VALID | 52.7 | 0 |
| B-r1 | public | validate FKs (all) | 439.7 | 0 |
| B-r1 | public | create policies (rewrite) | 37.0 | 0 |
| B-r1 | public | analyze converted tables | 2007.7 | 1 |
| B-r1 | tenant | plan+preflight scan (5280 cols) | 3699.3 | 1 |
| B-r1 | tenant | save legacy actor values | 1.0 | 0 |
| B-r1 | tenant | drop policies | 6.1 | 0 |
| B-r1 | tenant | drop FKs | 119.4 | 0 |
| B-r1 | tenant | copy + indexes (all) | 24056.6 | 364 |
| B-r1 | tenant | swap (all) | 8937.0 | 109 |
| B-r1 | tenant | add FKs NOT VALID | 59.9 | 0 |
| B-r1 | tenant | validate FKs (all) | 275.9 | 0 |
| B-r1 | tenant | create policies (rewrite) | 0.2 | 0 |
| B-r1 | tenant | analyze converted tables | 2298.1 | 76 |
| A-r1 | public | plan+preflight scan (538 cols) | 6135.6 | 0 |
| A-r1 | public | save legacy actor values | 6.4 | 0 |
| A-r1 | public | drop policies | 21.3 | 0 |
| A-r1 | public | drop FKs | 65.8 | 0 |
| A-r1 | public | alter tables (all) | 67545.5 | 5901 |
| A-r1 | public | add FKs NOT VALID | 55.2 | 0 |
| A-r1 | public | validate FKs (all) | 459.2 | 0 |
| A-r1 | public | create policies (rewrite) | 37.5 | 0 |
| A-r1 | public | analyze converted tables | 2282.4 | 2 |
| A-r1 | tenant | plan+preflight scan (5280 cols) | 3763.0 | 1 |
| A-r1 | tenant | save legacy actor values | 1.0 | 0 |
| A-r1 | tenant | drop policies | 4.9 | 0 |
| A-r1 | tenant | drop FKs | 118.5 | 0 |
| A-r1 | tenant | alter tables (all) | 11576.4 | 297 |
| A-r1 | tenant | add FKs NOT VALID | 54.2 | 1 |
| A-r1 | tenant | validate FKs (all) | 260.0 | 0 |
| A-r1 | tenant | create policies (rewrite) | 0.2 | 0 |
| A-r1 | tenant | analyze converted tables | 2806.1 | 149 |
| B-r2 | public | plan+preflight scan (538 cols) | 6264.8 | 0 |
| B-r2 | public | save legacy actor values | 10.7 | 0 |
| B-r2 | public | drop policies | 24.0 | 0 |
| B-r2 | public | drop FKs | 65.5 | 0 |
| B-r2 | public | copy + indexes (all) | 69385.5 | 5909 |
| B-r2 | public | swap (all) | 1177.0 | 6 |
| B-r2 | public | add FKs NOT VALID | 53.3 | 0 |
| B-r2 | public | validate FKs (all) | 463.4 | 0 |
| B-r2 | public | create policies (rewrite) | 36.7 | 0 |
| B-r2 | public | analyze converted tables | 1984.7 | 2 |
| B-r2 | tenant | plan+preflight scan (5280 cols) | 3656.2 | 1 |
| B-r2 | tenant | save legacy actor values | 1.0 | 0 |
| B-r2 | tenant | drop policies | 5.9 | 0 |
| B-r2 | tenant | drop FKs | 116.7 | 0 |
| B-r2 | tenant | copy + indexes (all) | 24386.9 | 364 |
| B-r2 | tenant | swap (all) | 8776.7 | 108 |
| B-r2 | tenant | add FKs NOT VALID | 55.4 | 0 |
| B-r2 | tenant | validate FKs (all) | 257.6 | 0 |
| B-r2 | tenant | create policies (rewrite) | 0.2 | 0 |
| B-r2 | tenant | analyze converted tables | 2277.0 | 81 |
| A-r2 | public | plan+preflight scan (538 cols) | 6286.9 | 0 |
| A-r2 | public | save legacy actor values | 18.4 | 0 |
| A-r2 | public | drop policies | 24.5 | 0 |
| A-r2 | public | drop FKs | 66.1 | 0 |
| A-r2 | public | alter tables (all) | 66825.7 | 5901 |
| A-r2 | public | add FKs NOT VALID | 54.3 | 0 |
| A-r2 | public | validate FKs (all) | 499.6 | 0 |
| A-r2 | public | create policies (rewrite) | 37.6 | 1 |
| A-r2 | public | analyze converted tables | 2023.4 | 2 |
| A-r2 | tenant | plan+preflight scan (5280 cols) | 3635.2 | 1 |
| A-r2 | tenant | save legacy actor values | 1.0 | 0 |
| A-r2 | tenant | drop policies | 4.6 | 0 |
| A-r2 | tenant | drop FKs | 119.3 | 0 |
| A-r2 | tenant | alter tables (all) | 11686.2 | 297 |
| A-r2 | tenant | add FKs NOT VALID | 55.3 | 0 |
| A-r2 | tenant | validate FKs (all) | 269.4 | 0 |
| A-r2 | tenant | create policies (rewrite) | 0.2 | 0 |
| A-r2 | tenant | analyze converted tables | 2771.9 | 152 |
| Aplain-r1 | public | plan+preflight scan (538 cols) | 6279.7 | 0 |
| Aplain-r1 | public | save legacy actor values | 28.3 | 0 |
| Aplain-r1 | public | drop policies | 24.3 | 0 |
| Aplain-r1 | public | drop FKs | 65.7 | 0 |
| Aplain-r1 | public | alter tables (all) | 67496.5 | 5901 |
| Aplain-r1 | public | add FKs plain (all) | 504.4 | 1 |
| Aplain-r1 | public | create policies (rewrite) | 37.0 | 0 |
| Aplain-r1 | public | analyze converted tables | 2000.9 | 2 |
| Aplain-r1 | tenant | plan+preflight scan (5280 cols) | 3687.3 | 1 |
| Aplain-r1 | tenant | save legacy actor values | 1.0 | 0 |
| Aplain-r1 | tenant | drop policies | 4.6 | 0 |
| Aplain-r1 | tenant | drop FKs | 120.3 | 0 |
| Aplain-r1 | tenant | alter tables (all) | 11992.6 | 297 |
| Aplain-r1 | tenant | add FKs plain (all) | 292.5 | 1 |
| Aplain-r1 | tenant | create policies (rewrite) | 0.2 | 0 |
| Aplain-r1 | tenant | analyze converted tables | 2777.7 | 149 |

Longest FK VALIDATE / plain ADD per run (ms; VALIDATE holds SHARE UPDATE EXCLUSIVE, plain ADD holds SHARE ROW EXCLUSIVE on both tables):

| run | phase | step | constraint | ms |
|---|---|---|---|---|
| Aplain-r1 | public | add FK plain | public.flow_step_log.flow_step_log_execution_id_fkey | 110.1 |
| Aplain-r1 | tenant | add FK plain | tn_01.obj_005.obj_005_ref_a_fkey | 4.3 |
| A-r1 | public | validate FK | public.flow_step_log.flow_step_log_execution_id_fkey | 109.3 |
| A-r1 | tenant | validate FK | tn_01.obj_005.obj_005_ref_a_fkey | 4.1 |
| A-r2 | public | validate FK | public.flow_step_log.flow_step_log_execution_id_fkey | 143.9 |
| A-r2 | tenant | validate FK | tn_01.obj_005.obj_005_ref_a_fkey | 3.8 |
| B-r1 | public | validate FK | public.flow_step_log.flow_step_log_execution_id_fkey | 98.0 |
| B-r1 | tenant | validate FK | tn_01.obj_005.obj_005_ref_a_fkey | 3.7 |
| B-r2 | public | validate FK | public.flow_step_log.flow_step_log_execution_id_fkey | 98.8 |
| B-r2 | tenant | validate FK | tn_01.obj_005.obj_005_ref_a_fkey | 3.6 |

Five slowest tables per run (A: alter; B: copy + build indexes + swap):

| run | table | ms |
|---|---|---|
| Aplain-r1 | public.flow_step_log | 57742 |
| Aplain-r1 | public.flow_execution | 2560 |
| Aplain-r1 | public.setup_audit_trail | 1808 |
| Aplain-r1 | public.record_version | 1466 |
| Aplain-r1 | public.kelta_migrations | 748 |
| A-r1 | public.flow_step_log | 57894 |
| A-r1 | public.flow_execution | 2616 |
| A-r1 | public.setup_audit_trail | 1789 |
| A-r1 | public.record_version | 1342 |
| A-r1 | public.kelta_migrations | 756 |
| A-r2 | public.flow_step_log | 57044 |
| A-r2 | public.flow_execution | 2638 |
| A-r2 | public.setup_audit_trail | 1848 |
| A-r2 | public.record_version | 1380 |
| A-r2 | public.kelta_migrations | 753 |
| B-r1 | public.flow_step_log | 57775 |
| B-r1 | public.flow_execution | 3238 |
| B-r1 | public.setup_audit_trail | 1934 |
| B-r1 | public.record_version | 1594 |
| B-r1 | public.kelta_migrations | 945 |
| B-r2 | public.flow_step_log | 57850 |
| B-r2 | public.flow_execution | 3045 |
| B-r2 | public.setup_audit_trail | 1914 |
| B-r2 | public.record_version | 1489 |
| B-r2 | public.kelta_migrations | 958 |
