# Phase 10 — Generic capabilities for record-keeping platforms

Specs drafted 2026-12-15, each from [`../_template.md`](../_template.md), written by extractor sessions; consult each slice for its current status. Each answers a gap a large multi-product tenant would hit; every one is stated generically (no tenant specifics, rule 0). Craig reviews the specs and their section 5 open questions before any build; security slices also wait for his review of the code (rule 10).

| Slice | Spec | Security |
|---|---|---|
| p10/01 | [Lifecycles](01-lifecycles.md) | yes | 
| p10/02 | [Atomic multi-record writes](02-atomic-writes.md) | no |
| p10/03 | [MONEY](03-money.md) | yes |
| p10/04 | [Ledger](04-ledger.md) | yes |
| p10/05 | [Lookups over dated reference data, and decision tables](05-lookups-and-decision-tables.md) | yes |
| p10/06 | [Calculation runs](06-calculation-runs.md): to be removed, [p8/46](../p8/46-remove-calculation-runs-and-snapshots.md) | yes |
| p10/07 | [Data snapshots](07-data-snapshots.md): to be removed, [p8/46](../p8/46-remove-calculation-runs-and-snapshots.md) | yes |
| p10/08 | [Erasure, retention and legal hold](08-erasure-retention-legal-hold.md) | yes |
| p10/09 | [Wire ids](09-wire-ids.md) | yes |
| p10/10 | [Relationship-based reach](10-relationship-reach.md) | yes |
| p10/11 | [Schema-driven dynamic fields](11-dynamic-fields.md) | yes |
| p10/12 | [The LLM step](12-llm-step.md) | yes |
| p10/13 | [Notification channels](13-notification-channels.md) | yes |
| p10/14 | [Federated sign-in through one upstream OIDC broker](14-upstream-oidc-broker.md) | yes |
| p10/15 | [Headless customer apps](15-headless-customer-api.md) | yes |
| p10/16 | [Vendor connectors](16-vendor-connectors.md) | yes |
| p10/17 | [Analytics extraction](17-analytics-extraction.md) | yes |
| p10/18 | [Envelope encryption with an external KMS](18-envelope-encryption-kms.md) | yes |
| p10/19 | [The audit store and the touch SDK](19-audit-store-and-touch.md) | yes |
| p10/20 | [Calendars and cutoffs](20-calendar-and-cutoffs.md) | yes |

**Order.** 02 (atomic writes), 03 (money), 01 (lifecycles) and p2/47–48 are the base; 04 ledger needs 02 and 03; 05 needs p2/48; 06 needs 01, 02, 07; 13 consumes 16; 08 and 19 interlock; 20 needs p2/48.
