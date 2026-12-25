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

| Phase | Scope |
|---|---|
| [p0](p0/README.md) | Foundations and spikes |
| [p1](p1/README.md) | Walking skeleton |
| [p2](p2/README.md) | Core breadth and metadata |
| [p3](p3/README.md) | Automation |
| [p4](p4/README.md) | Module host and SDKs |
| [p5](p5/README.md) | Platform modules |
| [p6](p6/README.md) | Tenant modules |
| Phase 7 | Tenant migration, described in the [roadmap](../ROADMAP.md) |
| [p8](p8/README.md) | Enhancements and shared UI runtime |
| [p9](p9/README.md) | Organization tree and isolation |
| [p10](p10/README.md) | Generic record-keeping capabilities |
| [ops](ops/) | Operations and cross-cutting engineering |

Each individual spec owns its status. For a complete current index, run `python3 scripts/project_docs.py --ref HEAD` from the root. The catalog includes every spec, its declared lifecycle and separate committed gate results. Phase READMEs preserve planning and design history. See the [documentation workflow](../docs/documentation-workflow.md).

A phase with a committed passing gate has a gate closure in the catalog. Historical maintainer close decisions live in that phase's `closeout.json`, linked to the decision record. A grouped phase still follows its spec's group exit checks.
