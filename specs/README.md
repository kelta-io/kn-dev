# Slice specs

One spec per slice, at `specs/<phase>/<n>-<slug>.md` (e.g. `specs/p1/03-collections-crud.md`; environments and
other operations work at `specs/ops/<slug>.md`),
written from [`_template.md`](_template.md) just before the slice is built. Why just in time,
and not one spec of everything up front: `ROADMAP.md` → Specification approach.

## Lifecycle

| Status | Meaning | Who moves it |
|---|---|---|
| ⚪ Draft | extractor agent wrote it with its acceptance tests | extractor |
| 🟡 Spec reviewed | Craig approved the rules, changes and not-ported list | Craig |
| 🔵 Building | an implementer session owns it | implementer |
| ✅ Built | merged; every rule in its test map has a passing test; its inventory rows are green | implementer |

A spec is never edited to match an implementation silently: a rule that changes during building
is changed in the spec with a note, in the same PR.

## Index

| Phase | Slices | Status |
|---|---|---|
| [p0](p0/README.md) | Phase 0 spikes a–l | in progress |
| [p1](p1/README.md) | 01–12 walking skeleton | ✅ built; gate passed 2026-11-02 (tag `phase-1`) |
| [p2](p2/README.md) | 01–39 core breadth, tenant config as code | ✅ built; gate passed 2026-11-11 (tag `phase-2`) |
| [p3](p3/README.md) | 01–16 automation: jobs, flows, approvals, vault, git connector | ✅ built; closed 2026-11-12 by Craig's decision without a passing gate (tag `phase-3`) |
| [p4](p4/README.md) | 01–15 module host v2 and SDKs: registry, install by URL with consent, invocation, events, module routes and UI (isolated for URL installs), `kn-module`, `kn-conformance`, the wasm runtime, kn-billing | ✅ 01–14 and 16 built; 15, the gate, has no passing run yet |
| [p5](p5/README.md) | 01–23 platform modules: identity complete (sign-in methods, federation and JIT, MFA, recovery, connected apps and consent, portal), delegated tokens, kn-notify complete, kn-mcp, kn-observability, kn-cli | ✅ 01–22 built; 23, the gate, has no passing run yet (last run 2026-12-01: 3002 of 3192 cases passed) |
| [p6](p6/README.md) | 01–12 tenant modules: kn-alerting, sandboxes, kn-files attachments, kn-support, kn-campaigns, bulk record jobs, API operations, per-module gates, documents (kn-telehealth not planned, 2026-11-19) | 🟡 01–12 built (05–08 and 11 with open parts, see each spec); the per-module gates have not exited |
| [p8](p8/README.md) | enhancements: 01–11 (tenant database, Apple renderer, native sign-in, agent parity, kn-mcp tools, OAuth discovery, view app, metrics, saved views, view checks) | 🟡 02–09 built (05 and 06 without C9 / R7); 01 spec reviewed, not built; 10 and 11 drafts |
| [p9](p9/README.md) | 00–14 org tree: multi-tenancy inside a tenant (typed node tree, assignments with a profile each, RLS reach, fail-closed `x-kn-tree`, delegated node admins, node settings, SSO, domains, quotas, lifecycle, console) | ⚪ Draft (2026-12-11); no slice spec yet |
| [p10](p10/README.md) | 01–20 generic record-keeping capabilities: lifecycles, atomic writes, money, ledger, lookups, calculation runs, snapshots, erasure, wire ids, reach, dynamic fields, LLM step, channels, broker sign-in, headless API, connectors, analytics, KMS, audit store, calendars | ⚪ Draft (2026-12-15); no slice built |
| ops | [homelab staging](ops/homelab-staging.md): the Phase 1 platform, split topology, on the homelab cluster | 🔵 Building |
| ops | [acceptance in kn-dev](ops/acceptance-in-kn-dev.md): no compatibility with today's Kelta; the Kelta Next suites and the gate tooling move from kn-acceptance into kn-dev | 🟡 Cut over |
| ops | [monorepo](ops/monorepo.md): the platform repos move into kn-dev with history; one Cargo and one pnpm workspace, one CI, CODEOWNERS enforced by the ruleset, SDK release mirrors | 🔵 Building: §M steps 1–7 done (T12 recorded separately), step 8 in progress |
| ops | [Ledger](ops/ui-ledger.md): the built-in design system; Ledger colors, scale, density and component styling through the existing theme tokens, a richer default record page | 🟡 Spec reviewed |
| ops | [Database query load](ops/db-query-load.md): the search coverage check reads an index once per pass; a creation-order index on every user table; opt-in cursor pages for record lists | ✅ Built |
| ops | [Database query load, round 2](ops/db-query-load-2.md): one idle outbox poll per relay; the principal reads only the copied fields; search indexes against the registry definition at the locked version; a partial index for the scheduler's overlap check | ⚪ Draft |
