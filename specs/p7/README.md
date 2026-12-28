# Phase 7 — Tenant migration

Phase 7 moves one tenant at a time after their required functionality and production gates pass. The [ROADMAP](../../ROADMAP.md) sets the release, security, rehearsal, operations, client and rollback requirements for each move.

| Slice | Status | Contract |
|---|---|---|
| 01 — Converter and acceptance gate | Design decisions 1–5 approved; implementation pending | [Tenant migration converter and acceptance gate](01-tenant-converter.md) |
| 03 — Data-only import into a configured tenant | Built for made-up data; the amendment for files and channels is a draft | [Data-only import](03-data-only-import.md) |
| 04 — Push alerts and public media at the move | ⚪ Draft: four choices for Craig | [Push and media](04-push-and-media-at-the-move.md) |
| Operational readiness | Pending proof | External identity/edge review, backup/restore rehearsal, runbooks, alerting and dashboards |
| Tenant client port, rehearsal and cutover | Per-tenant pending evidence | P7.01 §7 |

The existing source restore can support initial diagnostic design work. It is not a current cutover rehearsal. Tenant-specific feature eligibility, data verification, app tests and an authorized route switch are separate acceptance conditions.
