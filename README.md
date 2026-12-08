# kn-dev — Kelta Next developer hub

Kelta Next is a rewrite of the Kelta platform as a small Rust **core** plus **modules**, with a UI
**shell** that loads micro-frontends. It is built in parallel to today's Kelta
(`kelta-io/kelta`), which keeps running production until the new stack passes the acceptance
suite end to end. Then a decision is made about which one to use.

This repository is the hub: the roadmap, the feature inventory, the slice specs, the shared
agent guide, and (from Phase 0 step 2) the dev stack, the all-in-one build and
`distribution.yaml`.

| Path | What |
|---|---|
| [`ROADMAP.md`](ROADMAP.md) | The approved plan: architecture, stack, phases, gates, risks |
| [`CLAUDE.md`](CLAUDE.md) | Agent guide for every `kn-*` repo: operating procedure, critical rules, pitfalls; the kn-dev topics (CI, `kn`, stacks, gate, distribution, acceptance, candidates) are in [`.claude/docs/`](.claude/docs/) |
| [`inventory/`](inventory/) | Feature inventory: one row per feature of today's Kelta, generated from its code |
| [`specs/`](specs/) | Slice specs, one per slice, written just before the slice is built |
| [`spikes/`](spikes/) | Phase 0 spikes a–l: code, results and the verdict in each `RESULT.md` |
| [`gate0/`](gate0/) | Phase 0 gate reviews, starting with the 9f review (step 1) |
| [`.github/workflows/rust-ci.yml`](.github/workflows/rust-ci.yml) | Org CI template every `kn-*` Rust repo calls (one required check, `Quality Gate`) |
| [`kn/`](kn/) | The all-in-one `kn` binary: every service in one process (dev, CI, small installs), the edge in front |
| [`compose.yaml`](compose.yaml) | The dev stack: `kn` on Postgres and NATS ([`compose/infra.yaml`](compose/infra.yaml)), with the role init script and the edge's dev signing key in [`compose/`](compose/), and the `kn-migrate` and `kn-bootstrap` one-shot services |
| [`compose/overlays/`](compose/overlays/) | Every overlay of the two base stacks (`.claude/docs/stacks.md` → Layout). [`test.yaml`](compose/overlays/test.yaml) is the test stack override: the dev stack with direct login allowed and first access by claim link (spec p1/09a §6, p1/09b) |
| [`compose.split.yaml`](compose.split.yaml), [`compose/overlays/split.test.yaml`](compose/overlays/split.test.yaml) | The split stack, one service per binary from `distribution.yaml`'s images, and its test override (spec p1/12) |
| [`compose/overlays/gate.yaml`](compose/overlays/gate.yaml), [`compose/overlays/split.gate.yaml`](compose/overlays/split.gate.yaml) | The gate overrides of both topologies: pinned images only, no published port (spec p1/12) |
| `compose/overlays/p<n>.yaml`, `compose/overlays/split.p<n>.yaml`, `compose/overlays/*p<n>.test.yaml`, `compose/overlays/*p<n>.gate.yaml` | The later phases' overlays of both topologies: each declares its phase with `x-kn-phase`, and `scripts/distribution.py stack-files <topology> --phase <n>` prints the ordered stack |
| [`distribution.yaml`](distribution.yaml) | One releasable platform: every service by digest, its libraries, the infrastructure images, the gate's inputs; written and checked by [`scripts/distribution.py`](scripts/distribution.py) (spec p1/12) |
| [`scripts/gate.sh`](scripts/gate.sh), [`.github/workflows/gate.yml`](.github/workflows/gate.yml) | The Phase 1 gate: the gate list [`acceptance/gate/p1.yaml`](acceptance/gate/p1.yaml) against `distribution.yaml` on both topologies, twice each (`gate.sh pair <topology>` locally; `gate.yml` on `kelta-large`) (spec p1/12) |
| [`acceptance/`](acceptance/) | The black-box acceptance suites of Kelta Next (one Playwright package per suite) and the gate tooling ([`acceptance/gate/`](acceptance/gate/README.md)); moved from kn-acceptance (spec [ops/acceptance-in-kn-dev](specs/ops/acceptance-in-kn-dev.md)) |
| [`reports/`](reports/) | Phase gate results: `p<n>-gate.json` (the merged gate result) and the generated parity report, [`p1-parity.md`](reports/p1-parity.md) and [`p2-parity.md`](reports/p2-parity.md). Phase 1 gate passed 2026-11-02 (spec p1/12), Phase 2 gate 2026-11-11 (spec p2/39) |

## Status

**Phase 1 — walking skeleton: gate passed 2026-11-02.** `@contract` and every Phase 1 Kelta
Next suite green twice in a row on both topologies (all-in-one and split), on `distribution.yaml`
`phase-1`; tag `phase-1`. Report: [`reports/p1-parity.md`](reports/p1-parity.md).

**Phase 2 — core breadth: gate passed 2026-11-11.** Every Phase 1 and Phase 2 suite green twice
in a row on both topologies, on the source candidate `implemented-platform-cohort-p2-b13`; tag
`phase-2`. Report: [`reports/p2-parity.md`](reports/p2-parity.md). The coordinated Phase 2
release follows (spec p2/39 R19); see the [delivery status](specs/p2/README.md#delivery-status-2026-11-02).

**Phase 3 — automation: closed by Craig's decision 2026-11-12.** Every slice is built; no gate run
passed twice on both topologies, and the Phase 4 gate re-runs every Phase 3 case; tag `phase-3`.
See [`specs/p3/README.md`](specs/p3/README.md).

**Phase 4 — modules: building.** See [`specs/p4/README.md`](specs/p4/README.md).

## Repos (planned, all private under `kelta-io`)

`kn-protocol` · `kn-sdk-rust` · `kn-sdk-web` · `kn-core` · `kn-edge` · `kn-identity` ·
`kn-shell` · `kn-cli` · `kn-dev` · one repo per module (`kn-notify`,
`kn-files`, `kn-ai`, `kn-mcp`, `kn-observability`, `kn-webhooks`, `kn-billing`, `kn-telehealth`,
`kn-alerting`, `kn-support`, `kn-campaigns`, `kn-analytics`, `kn-documents`, `kn-scim`,
`kn-environments`, `kn-dataops`, `kn-external-data`). See `ROADMAP.md` → Repos.

Repos are created when the phase that needs them starts, not up front.
