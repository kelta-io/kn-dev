# Phase 8 — Enhancements

Scope: `ROADMAP.md` → Phases → Phase 8. Every slice gets its spec from
[`../_template.md`](../_template.md) (extractor ≠ implementer). Phase 8 can run in parallel with
Phase 7. Only slices with a written spec are listed here.

| # | Slice | Repos | Inventory rows | Depends on | Spec |
|---|---|---|---|---|---|
| 01 | Tenant database (security): a tenant's records in a database it names, reached with a vault credential; no database defined keeps today's schema system | kn-sdk-rust, kn-core, kn-protocol, kn-shell, kn-dev | — (a ROADMAP Product enhancement) | Phase 3's vault and `credential-types`; p2/14, p2/17, p2/19, p2/27, p2/30, p2/32 | [🟡 Spec reviewed](01-tenant-database.md) |
