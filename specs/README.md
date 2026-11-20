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
| [p4](p4/README.md) | 01–15 module host v2 and SDKs: registry, install by URL with consent, invocation, events, module routes and UI (isolated for URL installs), `kn-module`, `kn-conformance`, the wasm runtime, kn-billing | ⚪ slice list drafted (2026-11-11); Q1–Q3 decided; auto-approved (Craig) |
| [p5](p5/README.md) | 01–23 platform modules: identity complete (sign-in methods, federation and JIT, MFA, recovery, connected apps and consent, portal), delegated tokens, kn-notify complete, kn-mcp, kn-observability, kn-cli | ⚪ slice list approved (2026-11-14); Q1–Q6 decided as recommended |
| [p6](p6/README.md) | 01–11 tenant modules: kn-alerting, sandboxes, kn-files attachments, kn-support, kn-campaigns, bulk record jobs, API operations, per-module gates (kn-telehealth not planned, 2026-11-19) | ⚪ slice list drafted (2026-11-19); Q1–Q4 for Craig |
| [p8](p8/README.md) | enhancements: 01 tenant database | 🟡 spec reviewed |
| ops | [homelab staging](ops/homelab-staging.md): the Phase 1 platform, split topology, on the homelab cluster | 🔵 Building |
| ops | [acceptance in kn-dev](ops/acceptance-in-kn-dev.md): no compatibility with today's Kelta; the Kelta Next suites and the gate tooling move from kn-acceptance into kn-dev | 🟡 Cut over |
| ops | [monorepo](ops/monorepo.md): the platform repos move into kn-dev with history; one Cargo and one pnpm workspace, one CI, CODEOWNERS enforced by the ruleset, SDK release mirrors | 🔵 Building: §M steps 1–7 done (T12 recorded separately), step 8 in progress |
