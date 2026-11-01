# Synthetic shape (kn_spike) vs prod

| scope | tables | MB | varchar(36) cols | uuid cols | FKs | policies |
|---|---|---|---|---|---|---|
| synthetic public | 154 | 6628 | 497 | 9 | 219 | 295 |
| synthetic tenant | 1255 | 342 | 5280 | 0 | 260 | 0 |
| prod public | 154 | 5,967 | 497 | 9 | 219 | 295 |
| prod tenant | 1,255 | 315 | 5,280 | 0 | n/a | 0 |

Ten biggest public tables:

| table | prod rows | synth rows | prod MB | synth MB | prod idx MB | synth idx MB |
|---|---|---|---|---|---|---|
| flow_step_log | 540570 | 540570 | 5165 | 5906 | 344 | 76 |
| flow_execution | 27834 | 27834 | 253 | 303 | 21 | 2 |
| setup_audit_trail | 168257 | 168257 | 147 | 112 | 63 | 24 |
| kelta_migrations | 255697 | 255697 | 130 | 87 | 16 | 7 |
| record_version | 43397 | 43397 | 110 | 115 | 23 | 15 |
| security_audit_log | 52095 | 52095 | 46 | 36 | 26 | 15 |
| search_index | 56106 | 56106 | 31 | 22 | 13 | 10 |
| login_history | 52273 | 52273 | 27 | 13 | 15 | 4 |
| job_execution_log | 16247 | 16247 | 15 | 3 | 10 | 1 |
| emf_migrations | 5233 | 5233 | 3 | 3 | 0 | 0 |

Non-UUID varchar(36) values in public (prod: 14 columns):

| column | non-null | not a UUID |
|---|---|---|
| record_tombstone.tenant_id | 4497 | 355 |
| analytics_event.member_id | 670 | 19 |
| email_template.created_by | 24 | 18 |
| email_template.tenant_id | 25 | 17 |
| credential.updated_by | 7 | 3 |
| credential.created_by | 7 | 3 |
| flow_version.created_by | 2 | 2 |
| user_group.id | 2 | 2 |
| bulk_job.created_by | 1 | 1 |
| oidc_provider.id | 11 | 1 |
| platform_user.tenant_id | 164 | 1 |
| platform_user.id | 164 | 1 |
| setup_audit_trail.entity_id | 168257 | 1 |
| tenant.id | 28 | 1 |

public: 3642566 non-null varchar(36) values (prod 2,815,844)
tenant schemas: 735481 non-null varchar(36) values (prod 745,834), 0 not UUID
