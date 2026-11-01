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
| [`CLAUDE.md`](CLAUDE.md) | Agent guide for every `kn-*` repo: operating procedure, critical rules, pitfalls |
| [`inventory/`](inventory/) | Feature inventory: one row per feature of today's Kelta, generated from its code |
| [`specs/`](specs/) | Slice specs, one per slice, written just before the slice is built |
| [`spikes/`](spikes/) | Phase 0 spikes a–l: code, results and the verdict in each `RESULT.md` |
| [`gate0/`](gate0/) | Phase 0 gate reviews, starting with the 9f review (step 1) |
| [`.github/workflows/rust-ci.yml`](.github/workflows/rust-ci.yml) | Org CI template every `kn-*` Rust repo calls (one required check, `Quality Gate`) |
| [`kn/`](kn/) | The all-in-one `kn` binary: every service in one process (dev, CI, small installs) |
| [`compose.yaml`](compose.yaml) | The dev stack: `kn` on Postgres and NATS, with the role init script in [`compose/`](compose/) and the `kn-migrate` one-shot service |
| [`compose.test.yaml`](compose.test.yaml) | The test stack override: the dev stack behind the test edge, with direct login allowed (spec p1/09a §6) |
| [`tools/test-edge/`](tools/test-edge/) | The test edge: a test-only stand-in for slice p1/10's edge that routes, strips, verifies bearer tokens and signs `Kn-Assertion`; never deployed |

## Status

**Phase 0 — preparation.** Phase 0 proper starts once today's Kelta finishes its external
modules work (slice 9 up to 9g: the production tenant runs the external Rust billing module and
the in-process JAR module path is gone). Until then only preparation lands here: the roadmap,
agent guide, spec template and the inventory generator.

## Repos (planned, all private under `kelta-io`)

`kn-protocol` · `kn-sdk-rust` · `kn-sdk-web` · `kn-core` · `kn-edge` · `kn-identity` ·
`kn-shell` · `kn-cli` · `kn-acceptance` · `kn-dev` · one repo per module (`kn-notify`,
`kn-files`, `kn-ai`, `kn-mcp`, `kn-observability`, `kn-webhooks`, `kn-billing`, `kn-telehealth`,
`kn-alerting`, `kn-support`, `kn-campaigns`, `kn-analytics`, `kn-documents`, `kn-scim`,
`kn-environments`, `kn-dataops`, `kn-external-data`). See `ROADMAP.md` → Repos.

Repos are created when the phase that needs them starts, not up front.
