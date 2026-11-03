# Formula, picklist and Notify milestone integration plan

Status: prepared 2026-11-03. No deployed integration result or release is recorded here.

This is a proposal for actual integration evidence, not a Phase 2 gate pass. Craig authorized releases of larger completed milestones after their integration tests pass.
Do not change official p1/p2 checked lists or KN_SLICES rules. Technical implementation
clarification: an explicit allowlisted KN_GATE_MILESTONE dispatch may reuse the host runner;
when unset, complete-list requirements and all official behavior remain unchanged. Wrapper
manifests and milestone result kinds are rejected by the official verdict tool.

## Release-scope amendment — review prepared 2026-11-03

The original five-slice selection below is insufficient to certify release of the complete
proposed binaries/libraries. The [live post-tag audit](release-scope-audit.md) identifies new
02/06/09/10/13 and shared-control/typed-client/CSP effects outside that set. Before the first
real manifest, rename the milestone **implemented-platform-cohort** and review its expanded
01–10(including09a),13–16,40 selections, native12/user-tables11-PASS proof and39 provenance.
Keep draft11/17–37 unselected. Do not change hardcoded policy/freeze guessed counts until the
operation-owner projection, config builders, realtime credentials, explicit grants and real
installed-Node prerequisites are ready. No subset pass certifies the whole cohort release.

## Recommendation

Use a separately named manual `Completed source milestone integration` workflow and checked-in
milestone selection manifest. Reuse the strict source-candidate verifier, digest-only Compose
selection, pinned gate runner, fixtures/env mappings, secret scanning and project cleanup. Keep
its artifacts and verdict explicitly `milestone`, never `gate.json` or a full-phase pass. The
existing phase runner refuses missing p2.yaml and KN_SLICES; retain those guards unchanged.

The runtime environment is KN_PHASE=2 with KN_SLICES UNSET. The milestone manifest selects explicit test files/tags and rejects discoveries outside its
closed approved slice set. It lists untested/unfinished slices and makes no whole-phase claim. Snapshot
actual --list output before executing; require every selected case to pass once with retries=0,
zero unexpected skip/missing/duplicate cases and no .only. Retain per-topology list/results/logs,
fixture errors, application logs, running digest proofs and cleanup/secret-scan results. Do not
call this a complete Phase 2 gate. Historical P1 remains runnable with its released distribution.

## Initial source graph proposal (historical; refresh before execution)

The initial proposal used trusted Core main c2822a14c2fd00a645e62150ee7d2a8de6f7f3f1.
Its eleven Rust SDK crates used add9b975b25d374346dbe9fd3a7587af504ff13c. Identity34 and
Notify17 pin-only producers are currently pending; consume their trusted merge/main CI sources,
not their temporary feature heads. Edge1ea40b67b2167ddb881c3fb1387bb6554ba44146 has Notify and14.
Shell33 consumes all four web packages at9b2d5117a33ff8c0eec5ce83dfdf8009ad6bf9ca; its source
candidate must be built after its own successful main CI. These are proposed cohort inputs;
compatibility failures must be fixed and the complete source graph revalidated before freezing them. That SDK's six WASM blobs are verified
against Corec282 native41657705063 and WASM41657704483/artifact13240337819.

After Dev07 integration merges, build the exact Dev main all-in-one candidate. Reconstruct the
source distribution using actual all-features Cargo metadata from each image build and actual
pnpm locks; reject mixed graph before pulling or starting services. Every image has trusted
main source CI, publisher evidence, registry digest/access and running-label/digest verification.
No invented pins, local-image mode, source-preview aliases or unverified old cohort.

## Stack and execution

For each topology use a fresh isolated project selected by distribution.py stack-files <topology> --phase 2:
released base + test/gate overrides + all annotated phase2 overlays. Those add Mailpit to both
and split Notify/migration/Edge upstream to split. Gate overlays publish no Mailpit host port.
Do not build applications during the integration run. Pull every application/infrastructure
image by verified digest, start/migrate normally and verify readiness before tests.

Run acceptance/gate/fixtures.sh with KN_PHASE=2 (ordinary platform SMTP settings to Mailpit),
then use acceptance/gate/env.sh's existing kn-api/kn-platform/kn-ui/kn-authz mappings for actual
accounts. Export MAILPIT_URL=http://mailpit:8025 in the runner. Missing selected prerequisites
must fail, never skip. Keep fixture credentials on tmpfs and sanitize retained evidence.

P1 regression: run the existing P1 case selection and approved topology exclusions against this
new cohort in a distinct milestone report. Exclude @p2-* from that regression selector, then run
the explicit new cases below separately. Runtime KN_PHASE=2 intentionally activates the existing
lost-event fail-closed14 branch; do not demand old permissive outage semantics or skip that
regression. Preserve the historical P1 distribution/list unchanged. Discover exact counts under
the actual runtime selection; never reuse p1.yaml's total suite counts for filtered commands.

Original partial selections (historical; replace with the reviewed expanded audit selection),
in their own report directories, all with --retries=0:
- acceptance/api: tests/picklists.spec.ts and tests/formulas.spec.ts.
- acceptance/platform: tests/email.spec.ts (real send→Mailpit/log, permissions, tenant isolation,
  template validation/locale/override/revert/secrets). Notify-specific JSON:API conformance must
  also run on the actual new public operations rather than the old Phase1 schema snapshot.
- acceptance/authz: full ordinary configuration (04+14), including51 existing cases; actual count
  must be rediscovered.04 and14 ship together. No implicit object grants.
- acceptance/ui: tests/admin/formula-fields.spec.ts, tests/admin/profiles.spec.ts and new real
  picklist UI coverage (currently absent). Existing P1 list/detail/forms run in regression.
- acceptance/authz: explicit --config=playwright.runtime.config.ts, through env.sh
  kn-authz-runtime so runtime-faults.sh provisions the declarative paired-replica fixture.
  Run the destructive fault case last or on its own fresh project; require actual loss/revoke,
  queued production write replay, both paths closed, fresh revoked resync and guaranteed cleanup.
  Never use ordinary authz config alone: it deliberately excludes this fault test.

Example runner commands are env.sh kn-api -- npx playwright test tests/picklists.spec.ts
 tests/formulas.spec.ts --retries=0 and env.sh kn-authz-runtime -- npx playwright test
 --config=playwright.runtime.config.ts --retries=0, each from its suite directory. The workflow
must retain exact discovery/verdict for each command, not treat command exit alone as proof.
Run both all-in-one and split. Repeating a failure until green is not acceptance.

## Concrete remaining work

1. Identity/Notify Corec282 pin-only producer CI/main success (producer PRs), then Dev unified
   lock/metadata/native/image CI and actual read-only Notify key transport.
2. Strict14 denies fresh custom collections. Existing API/platform/P1 UI positive fixture
   helpers often create no object grant and assume immediate record access. The fixture design uses an
   explicit opt-in helper: resolve the actual caller profile via /api/me, bind ordinary
   grant rows to the exact owned collection and requested per-job bits, clean grants first.
   No generic POST autogrant or blanket changes to negative fixtures. Separate fixture branch.
3. Real picklist UI tests are missing; add configured labels/active ordering/history/unrestricted
   values and dependent scalar/multi controls through production UI plus actual API. No mocks.
4. The07 spec promises notify_send_reaches_mailpit_through_the_loopback_listener in kn process
   tests, but current integration only adds route-table/graph coverage. Add real bounded delivery
   coverage (production composition/internal authentication/SMTP), or supply explicit equivalent
   deployed internal-port evidence; do not label that map entry passed from table inspection.
5. Selected email currently has optional MAILPIT skip guards. The milestone prerequisite must
   require the real service and all role/tenant fixtures, so a selected absent fixture is fatal.
6. A complete official p2 list remains separate work. None of the above changes its scope or
   claims all Phase2 accepted. Release only the completed coherent jobs proven by this milestone.

## Release order after passing integration

Freeze the successful candidate distribution, source commits, test commit, image digests and
both topology reports. Choose versions against live tags and the actual public compatibility
changes; do not invent version numbers in this plan.

1. Tag and publish contracts in kn-protocol and the shared Rust/web SDKs. Verify generated
   contracts and the installed Node/browser artifacts against the tested source commits.
2. Update consuming services to those published dependencies in small pin-only PRs. Require
   their current-head CI and matching main-source publishers before tagging Core, Identity,
   Notify and Edge in dependency order. Respect the shared single-Core/single-Rust-SDK graph.
3. Publish the shell with its exact tested SDK dependencies, then the Dev all-in-one and split
   distributions with matching images and embedded assets.
4. Re-run the same milestone integration against final release pins on both topologies before
   marking the rollout complete. Preserve candidate and release evidence separately; if tag
   pinning changes generated content or behavior, rebuild and validate the affected graph.

Release notes identify only the completed jobs, validation reports, required rollout order and
remaining Phase 2 work. The full cumulative Phase 2 gate and its completion tag remain separate.
A failing or blocked slice cannot be called accepted because another milestone ships.
