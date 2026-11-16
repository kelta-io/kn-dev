# Kelta Next — Agent Guide (all `kn-*` repos)

Kelta Next rebuilds today's Kelta (`kelta-io/kelta`, "the reference") as a Rust core plus
modules and a micro-frontend shell. Every `kn-*` repo links here; each repo's own `CLAUDE.md`
adds its package map, idioms and test commands. The plan is [`ROADMAP.md`](ROADMAP.md). If this
guide and the code disagree, trust the code and fix this guide in the same PR.

---

## Operating procedure (every slice)

1. **Find the slice spec** in `kn-dev/specs/<phase>/<slice>.md`. No spec, no code: the spec
   comes first (see Spec workflow).
2. **Read the inventory rows** it covers (`kn-dev/inventory/features.yaml`) and the contracts in
   `kn-protocol`.
3. **Build from the spec, the contracts and the tests.** Open the reference code only to answer
   a question the spec leaves open; then fix the spec in the same PR.
4. **Test.** Every rule in the spec's test map has a passing test: black-box rules in
   kn-dev `acceptance/`, internal rules as unit tests in the repo.
5. **Update docs in the same PR**: the repo's `CLAUDE.md` / `.claude/docs/`, the spec's status
   line, the inventory rows the slice turns green.
6. **Verify** with the repo's `/verify` until fully green. Before every push, run the repo's
   `scripts/precheck.sh` where it has one (`.claude/docs/ci.md` → Before every push): CI reports
   a stale generated file or allow-list only after a 30-minute run.
7. **Commit + PR** (conventional commits). Security repos: never auto-merge, except during
   Phase 2 (rule 10).

## Spec workflow

- An **extractor** agent reads the inventory rows, the reference code, its docs and existing
  specs, and writes the slice spec from [`specs/_template.md`](specs/_template.md) plus the new
  acceptance tests.
- Kelta Next is not compatible with today's Kelta (ROADMAP → Guiding rule 1). Every slice test
  runs on Kelta Next only. The extractor still reads today's Kelta (its code, its docs, and
  kn-acceptance's reference suites in that repo's history) to learn what users need done, then
  records in the spec how Kelta Next does each job.
- **Same jobs, best design** (ROADMAP → Guiding rules). A spec keeps every job today's Kelta
  does for its users and recommends the simplest sound design for each. The reference shows
  what users need done, not how to build it: never keep a reference shape only because it
  exists. Prefer data, configuration and dynamic metadata to code (rule 1). Recommend design
  calls; ask Craig only for product decisions.
- Craig reviews the **spec**, not the Rust. Security slices also get the reviewer bot on the
  spec.
- An **implementer** agent, in a different session, builds the slice. The extractor and the
  implementer are never the same session: reading Java and writing Rust in one head produces
  Java in Rust syntax.

---

## Critical rules (do not violate)

0. **Generic only.** Nothing tenant-, customer- or brand-specific in any repo: no special-cased
   slugs, tables, flags, flows or prompts. Tenant needs are met by metadata; missing capability
   = a generic feature. No tenant ids, hostnames, emails or account ids in any repo, even
   private ones: these repos may go public, and redaction never cleans git history.
1. **Nothing hardcoded: code is mechanism, everything else is data.** Litmus test for every PR:
   *could two tenants want this different, or an operator want it changed without a deploy?*
   If yes, it is metadata, a catalog entry or a setting with a seeded default.
2. **Standards, not Java compatibility** (ROADMAP → Guiding rule 1; Craig, 2026-11-02). Every
   HTTP API under `/api/**` and `/{slug}/api/**`, and kn-identity's JSON:API routes on the issuer base
   (`claim-links`, `auth/password/change`), follows JSON:API 1.1 exactly: media type
   `application/vnd.api+json`, document structure, resource objects, relationships, `include`,
   sparse fieldsets, sorting, pagination links, error objects. A shape another standard mandates
   follows that standard instead: OIDC/OAuth 2.0 endpoints, JWKS, health probes, the realtime
   socket (AsyncAPI); static UI files (the shell's HTML, scripts, styles and
   `config.json`) are files, not an API. Kelta Next's contract is kn-protocol's OpenAPI/AsyncAPI/JSON Schema
   (rule 9); nothing is kept because today's Kelta has it. Each tenant's client apps, pollers
   and webhook senders are ported during that tenant's Phase 7 move; data migration
   (`kn-migrate-from-kelta`: metadata, records, users, password hashes, PATs) imports data and
   is not API compatibility.
3. **Config changes broadcast.** A registry or cache of configuration mutates **only** inside a
   `ConfigChanged` handler fed by NATS, so a one-pod refresh cannot compile. Same-pod
   read-after-write is allowed only in addition to the broadcast.
4. **Tenant isolation by type.** Tenant DB access takes a `TenantTx` (a transaction that ran
   `SET LOCAL app.current_tenant_id`). Platform paths take a distinct `PlatformTx`. There is no
   sentinel tenant and no "run as platform" helper. Cross-tenant work loops tenants, one
   `TenantTx` each; only platform infrastructure (`migrate`, the outbox relay, the job queue's
   claim) runs across tenants in one labelled `PlatformTx`, and a claimed job runs in its tenant's
   `TenantTx` (spec p3/01). The one scoped elevation is kn-db's DDL session
   (`TenantTx::ddl`, spec p1/07 Q4): a closed set of DDL operations on the transaction's own
   data schema, as `kn_platform`, under the tenant's DDL lock; nothing else sets a role.
5. **Secrets are `Secret<T>`.** Server-only values (ciphertext, credential hashes, tokens) use a
   type with no `Serialize` impl. Secrets are credentials in the vault, never settings.
6. **No runtime magic.** No reflection, no conditional wiring, no native-image hints. Wiring is
   explicit in `main()`. One typed bootstrap config struct is validated at startup; a missing
   required value refuses to start. It holds only values needed before the settings service is
   reachable, values that cannot change while running, and secrets needed to reach the vault
   (spec p1/04 Q14). Every other knob is a runtime setting.
7. **One explicit router per service** with a route-table snapshot test. Edge routes come from
   the registry, never a hand-kept list.
8. **Every remote call has an enforced timeout**, and every event goes through the
   transactional outbox. A crash between commit and publish must not lose an event.
9. **Contracts first.** A cross-repo interface is OpenAPI / JSON Schema in `kn-protocol` before
   code; Rust and TS types are generated from it.
10. **Security repos** (`kn-identity`, `kn-edge`, `kn-core` authz and module-host paths
    (`crates/core-authz/`, and `crates/core-modules/` for spec p4/01 and p4/02), among them a run's identity `RecordGate::run_identity` and the `WORKFLOW` change source
    `Request::workflow` (`crates/core-metadata/src/pipeline.rs`), spec p3/06, and the record tools
    that use them, `crates/kn-core/src/record_tools.rs` and `record_tools/`;
    `kn-files` presign; kn-shell `src/auth/**`, `src/boot/**`, `src/realtime/**`, `index.html`,
    `docker/entrypoint.sh`, `nginx.conf` and its runtime dependency manifests (`package.json`,
    `pnpm-lock.yaml`); the CLI, spec p5/19: kn-cli `src/auth/**`, `src/credentials/**`,
    `src/update/**`, `src/http/**`, `src/commands/api.ts`, `docker/entrypoint.sh`, `nginx.conf`,
    `install.sh`, its binary build (`Dockerfile`, `scripts/`) and dependency manifests, kn-edge's
    `kn-cli` upstream (`KN_CLI_URL`) and kn-identity's seeded `kelta-cli` client; kn-sdk-web `packages/sdk/src/http/**` and its dependency manifests, spec
    p1/11; module UI, spec p4/08: kn-core `crates/core-api/src/ui_manifest.rs` (the `moduleBundles`
    builder), kn-shell `src/pages/viewBlocks.ts`, `src/router/recordActions.tsx` and
    `src/views/moduleBlocks.tsx` (key-to-ref resolution), kn-sdk-web `packages/mfe-vite/**` and
    `packages/shell-api/**`; kn-dev `kn/src/identity_commands.rs`, spec p1/09a, and `kn/src/serve.rs`, the edge's
    trust in `kn serve`, spec p1/10; the credentials vault, spec p3/05: kn-core's sealing, store
    and read capabilities (`crates/core-vault/`, `crates/core-protection/src/vault.rs`,
    `crates/kn-core/src/vault/`), kn-sdk-rust's outbound guard `crates/kn-egress`, and kn-notify's
    SMTP authentication; the git connector, spec p3/15: the `config.git` capability and the GitHub
    client (kn-core `crates/kn-core/src/vault/config_git.rs`, `crates/core-config-git/`), and
    kn-dev's `github-stand-in/certs/`, the CA the Phase 3 test stacks trust, and the Phase 4 test
    stacks' trust: `compose/test-ca-bundle.test-only.pem` and the module fixture's
    `acceptance/modules/support/certs/` (spec p4/15); inbound webhooks,
    spec p3/14: the receiver (kn-core `crates/kn-core/src/webhooks.rs`,
    `crates/core-flows/src/webhooks.rs` and its `signature.rs`) and the verify-only `flows.webhook`
    capability (`crates/kn-core/src/vault/webhook.rs`, `crates/core-vault/src/capabilities.rs`);
    the module host, spec p4/02: kn-core `crates/core-modules/` (the signing rings, the module
    call client, service principals and their token client; spec p4/04: call admission, the
    breaker, the action and job calls, the module task routes) and spec p4/04's `modules.credential`
    read `crates/kn-core/src/vault/module_read.rs`, the module signing keys' routes,
    rotation and `kn modules keys` runner `crates/kn-core/src/module_signing.rs` and
    `module_signing/`, their protection commands `crates/kn-core/src/protection/module_keys.rs`,
    `crates/core-identity-data/src/signin.rs`, `users.rs` and `pats.rs` (`SERVICE` rows, the
    sign-in lookup, PAT issuance), and the wasm sandbox, spec p4/11: kn-core `crates/core-wasm/` and kn-protocol `wit/**`, module routes (spec p4/06:
    kn-core `crates/kn-core/src/module_routes.rs`, `module_routes/` and
    `crates/kn-core/src/edge/internal.rs`, kn-sdk-rust `crates/kn-routes/`), ports between modules
    (spec p4/07: kn-core `crates/core-modules/src/ports.rs`, the port broker, and `native.rs`, the
    native call and its signing; the internal port-call route, which decides who is a system caller,
    `crates/kn-core/src/internal.rs` and `internal/`; kn-sdk-rust `crates/kn-jose/src/system_call.rs`;
    kn-notify's module-call verification `crates/kn-notify/src/module_calls.rs` and its port
    `crates/kn-notify/src/ports.rs` (the caller's tier, the secret-variable refusal); kn-identity's
    delivery client `crates/kn-identity/src/delivery/notify.rs`; and the native address `kn serve`
    hands core in `kn/src/serve.rs`), kn-sdk-rust `crates/kn-jose/`, `crates/kn-service/src/assertion.rs` and `crates/kn-module/`
    (spec p4/10), and billing, spec p4/12: kn-billing `crates/kn-billing/src/webhook/` and
    `crates/kn-billing/src/stripe/credential.rs` (the Stripe signature check and the secret's
    handling), `crates/kn-billing/src/routes/` (acting only for the caller, return URLs) and
    `crates/kn-billing/src/config.rs` (the `KN_BILLING_STRIPE_INSECURE_HTTP` gate); kn-sdk-web
    `packages/blocks/src/module-route-button/` (the browser's redirect host check); kn-core's
    `writableBy: module` clamp in `crates/core-authz/` and the route claim's `ui` and `settings`
    members (already under `crates/kn-core/src/module_routes*` and kn-sdk-rust `crates/kn-jose/`)):
    CODEOWNERS +
    required human review, never auto-merge. kn-dev's own security paths are listed in
    `.github/security-paths.yaml`; `scripts/codeowners.py` generates `.github/CODEOWNERS` from it,
    and `security-paths.yml` labels a PR that touches one `security` and turns its auto-merge off
    (spec ops/monorepo D11),
    although other kn-dev PRs are. Auto-merge has appeared on security PRs unasked before:
    check the PR ~10 minutes after creating it.
    **Exception (Craig, 2026-11-01): pin-only bumps.** A PR whose only change is the `tag` of
    `kelta-io/kn-*` git dependencies in `Cargo.toml` (plus the package `version` and comments)
    and the matching `Cargo.lock`, with every check green, is merged without Craig's review:
    `scripts/pin-only.sh <owner/repo> <pr> && gh pr merge <pr> --repo <owner/repo> --squash`.
    Security repos keep auto-merge disabled; whoever merges runs the script first. A code
    change needed to build on the new pin is not pin-only: it goes in its own reviewed PR.
    **The Phase 1 exception has ended.** It let security PRs merge by squash auto-merge without
    human review until slice p1/12's gate passed. The gate passed on 2026-11-02 (kn-dev
    `gate.yml` run 41391314036; `reports/p1-parity.md`), so the exception lapsed.
    **The Phase 2 exception has ended.** It (Craig, 2026-11-02) let security PRs merge by
    squash auto-merge once every required check was green, without human review, until Phase
    2's gate passed. The gate passed on 2026-11-11 (kn-dev `gate.yml` run 42879191033;
    `reports/p2-parity.md`). The Phase 3 exception below took over without a gap, so
    `allow_auto_merge` stays on for kn-identity and kn-edge. `kelta-io/pingora` has no required
    check, so its PRs are merged by hand once their checks pass.
    **The Phase 3 exception has ended.** It (Craig, 2026-11-09: "keep going until phase 3 is
    complete. auto approve everything") approved Phase 3 specs without Craig's review and let
    security PRs merge as under the Phase 2 exception until Phase 3 was complete. Craig closed
    Phase 3 on 2026-11-12 without a passing gate run ("just pass phase 3 gate as complete. we
    will catch anything in phase 4"; spec p3/16 §9). The Phase 4 exception below took over
    without a gap, so `allow_auto_merge` stays on for kn-identity and kn-edge.
    **The Phase 4 exception has ended.** It (Craig, 2026-11-11: "Auto-approve everything")
    approved Phase 4 specs without Craig's review and let security PRs merge by squash auto-merge
    once every required check was green. Craig closed Phase 4 on 2026-11-15: gate run 43779487588
    was "the last gate run I am allowing. lets start on phase 5 work". `allow_auto_merge` is off
    for kn-identity and kn-edge, and the rule above applies again: from Phase 5, every security
    PR gets Craig's review and never auto-merges.

## Pitfalls carried over from the reference

Each of these cost a real incident or outage in today's Kelta. Most are impossible by
construction here (rules 3–8); keep them that way.

- A registry refreshed on one pod only → other pods serve stale config (rule 3).
- A sentinel tenant id that matches no RLS policy → queries silently return zero rows (rule 4).
- A secret stored in a plain field → served by every generic read path (rule 5).
- A bean gated on a property supplied only as an env var → silently missing in native builds
  (rule 6; there are no gated beans here).
- A catch-all route registered under `/api` → shadows every more specific GET (rule 7).
- A flow input read as `$.<key>` instead of `$.input.<key>` → one boundary shape only (spec p3/03
  C2: every trigger starts the run state `{input, trigger, run}`, kn-core
  `core_flows::state::tests::one_shape_per_trigger`).
- A flow `TimeoutSeconds` that is parsed but never enforced (rule 8; spec p3/03 C8 enforces the
  task's and the run's, kn-core `records_it::flow_runs::task_timeout_raises_states_timeout` and
  `run_timeout_is_not_catchable`).
- An authenticated API call during UI bootstrap → a 401 there loops login on every tenant.
- `switchIfEmpty` / "empty means not found" logic after a call that always completes empty on
  success → decide on the lookup itself, and test the negative path.
- "Ready" signals that lie (check counts before all checks register, rollout status with an old
  pod still draining) → require zero pending and zero old-version instances, and re-verify.

## Code conventions (Rust)

Edition 2024, pinned `rust-toolchain.toml`, `[workspace.lints]` with `unsafe_code = "forbid"`.
Hexagonal crates: domain traits, Postgres/NATS adapters. axum + tower-http on tokio; sqlx
(offline-checked) for static SQL, sea-query for dynamic collection SQL. `thiserror` errors map
to the JSON:API error envelope. `jiff` for time, `rust_decimal` for money, UUIDv7 for new ids.
`tokio` `JoinSet` + `CancellationToken` for graceful shutdown. `tracing` + OTLP for traces, logs
and metrics. Full library list: `ROADMAP.md` → Library picks.

## Phase 2 delivery and releases

User instruction (2026-11-02): continue Phase 2 implementation, validation and green-CI merges.
**The hold on tags and releases ended 2026-11-06 (Craig):** tag and release after a merge, as each
repo's guide says; kn-sdk-rust v0.18.0 is the first. Use exact source commits only for
unreleased cross-repo integration.

## Git rules

- Never commit to `main`. Cut every branch from a freshly fetched `main`.
- Branches `feature/…`, `fix/…`, `chore/…`, `docs/…`; conventional commits
  (`<type>(<scope>): <description>`).
- Before pushing a follow-up commit, check the PR is still open: a push after a squash-merge
  never reaches `main`.

## Cross-repo discipline

Protocol change → `kn-protocol` release → SDK release → consumers bump via Renovate. The
full-stack run always uses the pinned `distribution.yaml` in `kn-dev`
([`.claude/docs/distribution.md`](.claude/docs/distribution.md)).

## Reference docs (`.claude/docs/`)

This file holds what every slice in every `kn-*` repo needs. The kn-dev topics below are in
their own files: read the one for the area you work in before you change it, and update it in
the same PR.

| File | Read it when you touch |
|---|---|
| [`ci.md`](.claude/docs/ci.md) | `.github/workflows/rust-ci.yml` or `ts-ci.yml`, a repo's CI caller, `KN_DEPLOY_KEYS`, the `postgres` / `nats` / `image` inputs, nightly suites |
| [`kn-binary.md`](.claude/docs/kn-binary.md) | `kn/`: `kn serve`, `kn migrate`, the operator commands (`outbox`, `streams`, `events`, `bootstrap`, `rate-admission`), `kn config …`, `config.yml` |
| [`stacks.md`](.claude/docs/stacks.md) | a compose file or `compose/`: the dev, test, split, Phase 3 and 4 test, and gate stacks |
| [`gate.md`](.claude/docs/gate.md) | `scripts/gate.sh`, `gate.yml`, the gate lists, the parity report |
| [`distribution.md`](.claude/docs/distribution.md) | `distribution.yaml`, `scripts/distribution.py`, a pin, the candidate provenance helpers |
| [`acceptance.md`](.claude/docs/acceptance.md) | `acceptance/`: a suite, its inventory table, the gate list's case counts |
| [`candidates.md`](.claude/docs/candidates.md) | `candidates/`, source-candidate construction, build metadata, the Formula WASM source proof |
| [`phase-2-notes.md`](.claude/docs/phase-2-notes.md) | Notify in `kn`, the Phase 2 overlays, and what a kn-core pin past p2/21, p2/24, p2/29 or p2/30 needs |
