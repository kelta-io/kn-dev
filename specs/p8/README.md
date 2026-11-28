# Phase 8 — Enhancements

Scope: `ROADMAP.md` → Phases → Phase 8. Every slice gets its spec from
[`../_template.md`](../_template.md) (extractor ≠ implementer). Phase 8 can run in parallel with
Phase 7. Only slices with a written spec are listed here.

| # | Slice | Repos | Inventory rows | Depends on | Spec |
|---|---|---|---|---|---|
| 01 | Tenant database (security): a tenant's records in a database it names, reached with a vault credential; no database defined keeps today's schema system | kn-sdk-rust, kn-core, kn-protocol, kn-shell, kn-dev | — (a ROADMAP Product enhancement) | Phase 3's vault and `credential-types`; p2/14, p2/17, p2/19, p2/27, p2/30, p2/32 | [🟡 Spec reviewed](01-tenant-database.md) |
| 02 | Apple renderer: one native SwiftUI app for iPhone, iPad and Mac over `kn-ui-core` (uniffi), user-facing only; APNs push through kn-notify; universal links; a watch companion with the `watch` renderer id | kn-dev (`kn-apple/` new, kn-protocol, kn-sdk-web, kn-shell, kn-edge, kn-notify, scripts) | `shell.native-apple`, `shell.pwa-native` | `p2/xx-ui-core` (W3), `p8/xx-native-auth` (W7), ops/ui-portability, p2/42–p2/45 | [⚪ Draft, §5 answered](02-renderer-apple.md) |
