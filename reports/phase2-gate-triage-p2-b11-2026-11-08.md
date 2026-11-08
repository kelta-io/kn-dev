# Phase 2 gate — p2-b11 triage (2026-11-08)

Gate run [42474510326](https://github.com/kelta-io/kn-dev/actions/runs/42474510326) on
`candidates/implemented-platform-cohort-p2-b11.yaml` (kn-core v0.34.2, kn-shell `2a33aec`, kn-dev
`2e6e0cb`) failed run 1 on both topologies: 1528 passed, 23 failed or timed out, and 110 skipped
gate cases (104 jsonapi-conformance cases behind one serial failure, 6 menus cases). Run 2 did not
start. Nothing here is a gate pass.

## Test bugs (fixed in kn-dev, not yet re-run)

| PR | Cases | Cause |
|---|---|---|
| kn-dev #409 | ui-runtime record-pages (7) | views on `users` placed `subject`; slot `profile` takes a name; `profile-field-permissions`, not `field-permissions`; member read grant missing; inexact `What`; R26 idempotence is a merge apply |
| kn-dev #410 | api components (2), metadata-contract (5), config managed-by-git (1) | `x-kn-writes` is in the props dialect; setup-bundle blocks have no code export (p2/41); 5 new config types lacked builders; list-views names refuse `_`; server-built view and `errorField` edges |
| kn-dev #411 | ui-runtime menus (1), routes (3), admin-as-views split (1) | member grant passed as the admin's; `core.setup-hub` left the catalog; route written before the shell booted; a 5 s wait after a reset on split |

## Product bugs (fixed for the next candidate)

| Id | Repo | Defect | Spec |
|---|---|---|---|
| P1 | kn-core | the seeded `kn.view-builder` node has no `addRouteRoute`, so "Add a route" never shows | p2/35 R19 |
| P2 | kn-protocol, kn-core | config audit entries have no `links.self` and no single-entry route; the list's top-level links are not conformant | p2/40 rule 4 |
| P3 | kn-shell | the app switcher never writes the user's `ui.nav.menu` | p2/22 §4 |
| P4 | kn-shell, kn-core | the "Record page" step is not built | p2/35 R16 |

## Follow-ups (not in this gate)

1. **Shell manifest re-read during boot** (p2/33). A route written between the shell's boot read of
   the manifest and the realtime socket opening is missed: the shell does not re-read the manifest
   when the socket first opens, and `UnmatchedPage`'s one re-read runs through a watcher `Workspace`
   starts in its own effect, so a not-found page at first mount re-reads nothing (kn-shell
   `src/router/build.tsx`, `src/router/manifest.ts`). Read from the code, not confirmed at runtime.
   The gate case now waits for the shell before writing the route.
2. **Slow config items read under parallel load** (p2/41). After a reset, the admin-changes list
   reads seven config types (`/api/admin/config/types/{type}/items`, 1,000 per page) in parallel;
   on split all seven landed on one core replica and took 5.3–6 s each (1–2 s on all-in-one).
3. **References declared in code, not schema** (p2/08). `ui-views.definition` component nodes and
   `validation-rules.errorField` / `errorConditionFormula` edges are built by kn-core's graph
   (`core-metadata` `graph.rs`, `formulas.rs`) without a schema reference keyword, so a generic
   schema walker cannot see them.
4. **Unknown 400 on the keyboard route save** (p2/33). The setup route form's POST answered 400 on
   both topologies with no logged field; kn-dev #411 makes the case print the body on the next run.
