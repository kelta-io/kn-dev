# Phase 5 gate, run 46718814366 triage (2026-12-03)

Gate run [46718814366](https://github.com/kelta-io/kn-dev/actions/runs/46718814366) (dispatch,
`phase=5`, one run per topology, 2026-12-01): kn-dev `c765e5ed` (#910), platform pin `cbccd6dc`
(#905) plus kn-billing `v0.4.1`, distribution sha256 `c0563853…`. Nothing here is a gate pass. The
previous triage is [`phase5-gate-pair-triage-2026-11-24.md`](phase5-gate-pair-triage-2026-11-24.md)
(run 45286621949); the run after it, 45589574870 (2026-11-25), had no problems and 25 / 24 failed
cases.

| Topology | Gate cases passed | Not passed | Problems |
|---|---|---|---|
| all-in-one | 2899 of 3188 | 289: 174 kit cases, 95 kn-config cases (no `results.json`), 20 others | kn-config no results; conformance.sh 0 of 111; oidf.sh 42 of 43 |
| split | 3002 of 3192 | 190: 177 kit cases, list-views 12 (K4), lost-event 1 | conformance.sh, conformance-notify.sh, conformance-p5.sh: 0 PASS lines each |

Four causes account for 471 of the 479 cases that did not pass, and for the report job's own failure.
Each is fixed in the PR that adds this file.

## Cause groups

Counts are all-in-one / split.

| # | Cases | Cause | Side | Fix |
|---|---|---|---|---|
| K1 | 174 / 177 | **The kit image left the daemon.** `prepare` pulled `kn-conformance@sha256:43b22323…` at 19:20; when `conformance.sh` ran its first `docker run` of it at 23:33 / 23:49, the daemon answered `Unable to find image … locally`, and the pull it then tried failed `unauthorized`. The two stacks share the runner node's Docker ([`gate.md`](../.claude/docs/gate.md)), where other jobs may remove an image that no container uses yet, and the kit's image is used only by the conformance step, hours into a run. The pull back fails because the step runs in the runner container, which has the daemon's socket but not the job's `docker login`. The digest exists in GHCR (pushed 2026-11-30). | gate tooling | `gate.sh` `restore_images`: before each step the host, which holds the login, inspects every pinned image and pulls back any that left (`gate_test.sh`: "a pinned image that left the daemon mid-run is pulled again by the host") |
| K2 | 96 / 0 | **A fault case's cleanup left the stack converging.** `kn-authz-runtime`'s P2.14 case restarts NATS (21:08:37). Its main body recovers, but its cleanup's user and profile writes bump the tenant's authz revision. Its next read, `profileId(… 'Minimum Access')` at `runtime-faults.spec.ts:131`, got `503 SERVICE_UNAVAILABLE` (`database busy`, cause `authorization is converging`), so the case failed. `kn-config` started 4 s later, and its env could not sign in (`gate-member@example.test could not sign in … supervised: exit 1`; kn logs `503` on `/internal/tenants/{id}/edge-route-policies` at 21:08:45–48), so it ran none of its 123 cases. Cause A of the 11-24 triage had the same symptom from a different cause. | test | The cleanup retries each step while it answers `503` (a converging tenant wrote nothing, as `createProfile` already treats it), within `RECOVER_TIMEOUT_MS`, then requires `200` from both paired paths before the case ends |
| K3 | the run | **The report job could not merge.** `gate.sh merge` checks that `platform.commit` is `HEAD` or an ancestor of it. The report job's checkout had the default `fetch-depth: 1`, so `cbccd6dc` was "not this checkout's HEAD or an ancestor of it" behind the pin commit `c765e5ed`. Every run whose pin commit follows its platform commit, the usual case, fails there. | workflow | `gate.yml` report checkout `fetch-depth: 0`, as the topology jobs have (`test_gate_workflow.py` `GateReportCheckoutTest`) |
| K4 | 12 / 12 | **The filter builder dropped the rows being written.** `list-views.spec.ts › columns, multi-sort and filters reach the URL and a saved view` waits 90 s for `filter-row-1` after its second Add (+11 serial skips). `RecordListViews` passes `url.filter ?? view?.filters ?? []`, so with no filter in the URL yet each render hands `FilterBuilder` a new `[]`. Its sync effect ran on the new reference and compared it with what the rows had emitted, which is ahead of the URL while the 300 ms debounce runs. Any re-render in that window (the list's fetch after the sort) rebuilt the rows from the URL's none. The shared core's `sync_builder` has the same shape: any read inside the debounce did it. | product (kn-sdk-web, kn-ui-core) | Both keep the last outside value by content and rebuild the rows only when it changes (`FilterBuilder.test.tsx`; kn-ui-core `tests/filter_builder_race.rs`) |

## Not yet diagnosed

These were not investigated in this pass; each is a case for the next one.

| Topology | Case | First error |
|---|---|---|
| split | `platform/lost-event.spec.ts › writes during a NATS outage keep their events` | `toHaveLength` |
| all-in-one | `api/audit-events.spec.ts › a sign-in flood on one tenant leaves another tenant able to sign in` | the flood reached the admission limit |
| all-in-one | `ui-runtime/controls-input.spec.ts › slider keys move by step and page and write the entry` | `not.toContainText` |
| all-in-one | `ui-runtime/record-pages.spec.ts › a lost view falls back to the default page` | `waitFor` 45 s |
| all-in-one | `automation/flow-designer.spec.ts › undo restores a deleted state` | test timeout 300 s |
| all-in-one | `modules/install-consent.spec.ts › … two concurrent applies install it once` | `503` |
| all-in-one | `auth/headless-portal.spec.ts › a link-code works once and a second use revokes its grant` | "kn-identity knows the portal app" |
| all-in-one | `identity/oidf.sh › basic › oidcc-ensure-request-with-unknown-parameter-succeeds` | `INTERRUPTED`, 3 failure conditions |

## Next

Merge the fixes, pin, and dispatch `gate.yml` `phase=5` again. Pin the pair once a single run
shows only the cases above.
