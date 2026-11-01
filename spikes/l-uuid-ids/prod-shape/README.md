# Production shape inputs for spike l

Read-only aggregate queries against the production control-plane database on 2026-10-31.
No values, tenant names, or tenant schema names were captured.

| File | Content |
|---|---|
| `spike-l-prod-tables.psv` | one row per `public` table: estimated rows, total and index size (MB), number of `varchar(36)` columns, outgoing and incoming foreign keys, RLS policies |
| `spike-l-nonuuid-public.txt` | `public` columns whose `varchar(36)` values are not all canonical lower-case UUIDs: non-null count, non-canonical count, not-a-UUID count |
| `spike-l-nonuuid-tenant.txt` | the same, summed over every per-tenant schema (user collection tables) |

Totals:
- **`public` schema:**
  - 497 `varchar(36)` columns on 143 tables, 2,815,844 non-null values;
  - 9 native `uuid` columns;
  - 219 foreign keys;
  - 154 tables, 5,967 MB, of which `flow_step_log` is 5,165 MB with 540k rows.
- **Per-tenant schemas:**
  - 1,255 tables, 315 MB, 0 native `uuid` columns;
  - 5,280 `varchar(36)` columns, 745,834 values, all canonical UUIDs.

Non-UUID values in `public`, classified by shape only:
- **Sentinel strings:**
  - `system`: 1 row each in `tenant.id`, `platform_user.id` and `platform_user.tenant_id`; plus `email_template.tenant_id` and `email_template.created_by` (17–18 rows);
  - `default`: 355 rows in `record_tombstone.tenant_id`.
- **Actor columns holding a non-id string** (17–32 characters, not slug-shaped): `analytics_event.member_id`, `credential.created_by` / `updated_by`, `flow_version.created_by`, `bulk_job.created_by`.
- **Hand-seeded ids that are not UUIDs:**
  - `user_group.id`: 2 rows, 36 characters but not hex;
  - `oidc_provider.id` and the matching `setup_audit_trail.entity_id`: 1 row, a 9-character slug.
