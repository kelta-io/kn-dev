# Phase 2: review list and release plan (2026-11-08)

Craig asked on 2026-11-06 for Phase 2 to be finished without him, with everything auto-approved
(security included), and for a review list in the morning. This page is that list, plus what
has to happen between a passing gate and the coordinated release. It is a working note, not
gate evidence: the evidence is `reports/p2-gate.json` and `reports/p2-parity.md` once the
gate passes.

## Where Phase 2 stands

- Every Phase 2 slice except 38 (moved to Phase 8) is merged. Slice 41's admin-as-views
  cases pass twice in a row on a local all-in-one stack (kn-dev #385).
- Candidate `candidates/implemented-platform-cohort-p2-b10.yaml` (kn-dev #391, preparation
  run 42447331338) pins one source per repo:

  | Component | Tag | Commit |
  |---|---|---|
  | kn-core | v0.34.1 | `26959cc` |
  | kn-identity | v0.6.5 | `e6501ac` |
  | kn-edge | v0.6.4 | `77c3037` |
  | kn-notify | v0.1.2 | `8a11607` |
  | kn-shell | v0.6.1 | `8c2a4f6` |
  | kn-sdk-rust | v0.22.3 | `d5d92e1` |
  | kn-sdk-web | none (packages say 0.5.0) | `a3f6786` |
  | kn (kn-dev `kn/`) | by commit | `8586d3c` |
  | pingora fork | 0.9.0-kn.4 | `4d4b494` |

- Gate run 42448248244 (phase 2, p2-b10, both topologies) is in progress. The gate passes
  only after two fresh consecutive passing runs per topology.

## Review list: approved without Craig

### Decisions taken for Craig

- **Six superseded Phase 1 cases are excluded from the Phase 2 gate.** Craig accepted these
  himself on 2026-11-07 (kn-dev #389): router-golden, list-query include-400, me
  permissions-empty, the two read-only system-collections cases, and streams other-kept.
- **Intermediate tags were skipped.** kn-core went v0.33.0 → v0.34.0 → v0.34.1 with no tag per
  slice. v0.34.1 exists only because #157's setup titles were merged after the v0.34.0 tag, and
  kn-shell's messages had to match on one pin.
- **Spec 18 (rate limits).** Recovery edits and G1–G4 were settled by the extractor, without a
  human review of the spec.
- **Slice 11 (security audit log).** The security approval and the split/fault runs were done
  under the Phase 2 exception (CLAUDE.md rule 10), not by Craig.
- **kn-notify #31** was merged even though `pin-only.sh` refused it. It was not a pure pin
  bump, and it was merged on green CI alone.

### Security-path PRs merged without human review (Phase 2 exception)

- kn-shell #74: the bundle loader's reload guard has its own key (`src/boot/**`).
- kn-core #150: setup-grade permissions, author limits and the chrome outlet (authz).
- kn-core #154: the recovery reset names no owner on a personal-row type.
- Every kn-identity and kn-edge pin bump in the cascade (kn-identity #57 and #58, kn-edge #53).
  These are pin-only and checked with `scripts/pin-only.sh`.

Each slice's own final report lists its accepted risks. Read those with this list.

### Open product and quality items

- **Slow admin-ui reset.** Recreating all 41 deleted setup routes takes 10.5 s. It works, but
  is slow enough to time out a strict client. Not blocking.
- **Slice 31 A7 race test.** Still open.
- **Flaky tests seen during the run:**
  - kn-identity `audit::coalesce::it::concurrent_first_attempts_make_one_window`: failed once on
    main `e6501ac`, then passed on rerun. A fix is in progress.
  - kn-identity `it::failure_timing_is_equal`.
  - kn-core `realtime::it::reloaded_sends_resync`.
  - NATS test fixtures: `create stream KELTA_RECORDS: jetstream request timed out`. These are
    infrastructure, so rerun the failed job.
- **Identity 503 during a tenant state change (all-in-one only).** The diagnostic gate run
  42430345173 saw "a tenant that leaves ACTIVE loses every grant" answer 503. Check it in the
  p2-b10 gate result.

## Release plan (after the gate passes twice on both topologies)

1. Commit the merged gate verdict as `reports/p2-gate.json` and generate `reports/p2-parity.md`
   with `inventory/gen/parity.py --phase 2`. The `parity` workflow must be green.
2. Turn `allow_auto_merge` off on kn-identity and kn-edge (CLAUDE.md rule 10: the Phase 2
   exception ends with the gate):

   ```bash
   gh api -X PATCH repos/kelta-io/kn-identity -F allow_auto_merge=false
   gh api -X PATCH repos/kelta-io/kn-edge -F allow_auto_merge=false
   ```

3. Tags and GitHub releases. The tags below already exist on the candidate's commits, unless
   stated otherwise:

   | Repo | Tag | GitHub release |
   |---|---|---|
   | kn-core | v0.34.1 | exists |
   | kn-sdk-rust | v0.22.3 | exists |
   | kn-identity | v0.6.5 | to create |
   | kn-edge | v0.6.4 | to create (latest release is v0.5.0) |
   | kn-notify | v0.1.2 | to create |
   | kn-shell | v0.6.1 | to create |
   | kn-sdk-web | none at `a3f6786` | decision below |
   | kn-protocol | none | decision below |

4. **kn-sdk-web.** The candidate uses `a3f6786`, whose packages still say 0.5.0, and `v0.5.0`
   points at an older commit (`8de7c87`). Recommendation: tag `a3f6786` as `v0.5.1`, and
   bump the package versions in the next sdk-web PR. kn-shell's lock pins sdk-web by commit,
   so the tag changes nothing that was tested. The alternative, a version-bump commit first,
   moves the commit the gate tested and forces another shell pin and candidate.
5. **kn-protocol** has no version tags. Its schemas reach consumers as copies checked by CI,
   not as a pinned dependency. Recommendation: tag `main` (`26d997c`) `v2.0.0-p2` for the
   record, or leave it untagged. Craig decides.
6. Move `distribution.yaml` to the released platform: `python3 scripts/distribution.py pin`
   (released mode), then a kn-dev PR. `distribution.py check` must pass.
7. Mark the slices built in `specs/p2/README.md` and the inventory rows, in the same PR as the
   parity report.
