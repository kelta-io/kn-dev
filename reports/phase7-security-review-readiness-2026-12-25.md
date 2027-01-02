# Phase 7 independent identity and edge security review

**2027-01-02 update.** The [matching Phase 5 gate](p5-gate-9c8f796f2d9b.json) and [full Phase 6 parity](p6-parity.md) are green on platform `a6a9c9dd5a0c2e101adb733e34270f34c724a66e` (Phase 5 platform hash `9c8f796f2d9b980ff80d62714f89242e81fe15b7bd49dd19152261f014b9e8c3`). All forty-seven Phase 6 rows have passing evidence on both topologies. Independent identity/edge ASVS L2 review and target release binding, converter and pilot rehearsal remain required. Craig placed the Alerting-specific browser push sender in [Phase 7 migration scope](../specs/p7/04-push-and-media-at-the-move.md).

**2026-12-30 update.** The [formal Phase 5 gate](https://github.com/kelta-io/kn-dev/actions/runs/52630593919) passed both topology pairs on platform commit `7636097f4b41756c448a4d54a7d764f032c35838` with Phase 5 platform hash `1fbf89f94b4c1f2dc880047a96a59e222db8ff26d1e574b1b61c307f0eee192d`. See [gate evidence](p5-gate.json) and [parity](p5-parity.md). Independent ASVS L2 review, migration-specific verification and the actual deployment release binding remain pending. The earlier candidate history below is retained.

> Preparation record, 2026-12-25. Independent review and release approval pending.

## Review scope and evidence binding

ROADMAP Phase 7 requires independent identity and edge review against OWASP ASVS Level 2 before moving the first real tenant. The reviewer should record findings against the exact deployment candidate, including its source commit, image digests, configuration and platform hash. Repeat affected checks for the release that ultimately goes live.

| Evidence | Reference and status |
|---|---|
| Platform candidate | [`fd39cc7c120be4aa631b38600d9f09648469f2ca`](https://github.com/kelta-io/kn-dev/commit/fd39cc7c120be4aa631b38600d9f09648469f2ca), Phase 9 pin in `distribution.yaml` |
| Candidate main CI | [518 series, run 51798146106](https://github.com/kelta-io/kn-dev/actions/runs/51798146106), passed |
| Distribution validation | [51798145965](https://github.com/kelta-io/kn-dev/actions/runs/51798145965), passed |
| Latest acceptance tooling CI | [51817758146](https://github.com/kelta-io/kn-dev/actions/runs/51817758146), passed |
| Formal Phase 5 pair | [51817758897](https://github.com/kelta-io/kn-dev/actions/runs/51817758897), both first-run fixtures failed before any suite. All-in-one returned 503 during profile creation after the readiness read, split returned 503 during claim-link creation. Core logged stale authorization revision during identity admissions and failed tenant edge policy refresh. Retest pending. |
| Previous Phase 9 gate | [49474144777](https://github.com/kelta-io/kn-dev/actions/runs/49474144777), historical pair passed. Matching Phase 5 report remains required for a Phase 9 exit. |
| Identity ASVS map validation | `cargo test --locked -p asvs-map`, 6 passed on test-source commit `ef1a7fa3a5faf700c2bea1e8132d21582a94b356` (2026-12-25). Source map structure, mapped file and test references validated. |
| External reviewer assessment | Pending. Independent reviewer must supply evidence, findings, remediation and retest results. |

## Current ASVS map inventory

The repository pins the [OWASP ASVS 5.0.0 release](https://github.com/OWASP/ASVS/releases/tag/v5.0.0_release). `kn-identity/docs/asvs.json` holds 205 requirement IDs across the twelve chapters identified in [p1/09a](../specs/p1/09a-identity-core.md) Q15. The map check verifies references and completeness of that declared set. A reviewer must independently assess applicability, test execution, the edge, deployment-specific controls and any additional ASVS scope needed for the release.

| Classification (exclusive, planned takes precedence) | Requirements |
|---|---:|
| Mapped tests without planned work | 135 |
| Mapped file evidence without planned work or tests | 15 |
| Mapped external check without planned work or tests | 1 |
| Entries with planned work, including entries with some test/file evidence | 24 |
| Recorded not applicable | 30 |
| Total | 205 |

There are 150 entries with named tests and 307 unique test references. Twelve of the planned entries are marked unscheduled. The reviewer and maintainers should reconcile each planned annotation with the exact candidate source, verify present controls, create or run required missing tests, and record a disposition for each applicability exception.

### Planned entries requiring reconciliation

| ASVS ID | Current map annotation |
|---|---|
| V2.4.1 | Phase 2: request rate limits per client and address are the edge's (ROADMAP Phase 2, edge rate limits). |
| V3.2.1 | Unscheduled (no slice owns it yet; Craig decides): the JSON answers (token, userinfo, discovery, JWKS, errors) carry Content-Type application/json but no X-Content-Type-Options: nosniff (web::json_no_store); pages carry it. |
| V3.4.1 | Slice p1/10 (kn-edge): the edge sends Strict-Transport-Security on every https response, kn-identity's included (spec 09a Security headers). The test edge does not. |
| V3.4.4 | Unscheduled (no slice owns it yet; Craig decides): JSON answers and redirects lack nosniff (web::json_no_store, web::redirect); see V3.2.1. |
| V6.1.1 | Phase 2: rate limits per client and address at the edge. |
| V6.1.2 | Phase 5: password policies (core.identity-data.password-policy) bring a documented list of context-specific words (tenant name and slug, product names). Today only the user's own email and name are refused. |
| V6.2.11 | Phase 5: the context-specific word list of V6.1.2. |
| V6.8.3 | Phase 5: SAML. |
| V7.2.4 | Unscheduled (no slice owns it yet; Craig decides): a sign-in sets a new 256-bit id (no fixation), but a session the browser held before stays valid in KV until its TTL. |
| V7.5.2 | Phase 2 (spec 09b P3, deferred from Phase 1): a user lists their sessions (session::list) and ends any of them after re-entering the password. Meanwhile a password change ends every other session (V7.4.3). |
| V9.2.1 | Unscheduled (no slice owns it yet; Craig decides): userinfo checks exp but not nbf (oidc::userinfo::verify_bearer); kn-identity's own tokens set nbf to iat. |
| V11.1.1 | Phase 3: signing keys and client-secret keys move to the vault, rotated without a restart (spec 09a Q4). |
| V11.2.3 | Unscheduled (no slice owns it yet; Craig decides): JWK_SET accepts 2048-bit RSA keys (112-bit security) for today's key set; ASVS 5.0 asks 128 bits (RSA 3072). Raise the floor no later than the move to the vault (Phase 3, Q4). |
| V13.2.1 | Unscheduled (no slice owns it yet; Craig decides): kn-identity's calls to core, and the edge's to /internal/jwks, carry the shared KN_INTERNAL_TOKEN (spec 06), an unchanging credential; the database and NATS logins are deployment passwords. |
| V13.3.1 | Phase 3: the vault holds JWK_SET and the client-secret hash key (spec 09a Q4). Until then they are bootstrap secrets from the deployment's secret store, never in source or images. |
| V13.3.2 | Phase 3: vault access control (spec 09a Q4). |
| V13.4.5 | Slice p1/10 (kn-edge): the edge never forwards /actuator/** (the test edge already refuses it). |
| V14.3.1 | Slice p1/11: kn-shell clears what it keeps in the browser (tokens and data in memory or storage) when its session ends. |
| V16.1.1 | Unscheduled (no slice owns it yet; Craig decides): a log inventory for kn-identity: the security target's actions, kn-telemetry's export and retention. |
| V16.2.3 | Unscheduled (no slice owns it yet; Craig decides): the log inventory of V16.1.1. |
| V16.3.1 | Unscheduled (no slice owns it yet; Craig decides): a failed sign-in or a lockout writes no security line, and no test asserts sign_in.succeeded or direct_login.succeeded. |
| V16.3.2 | Unscheduled (no slice owns it yet; Craig decides): no test asserts the assertion.refused line (web::resolve). |
| V16.3.3 | Unscheduled (no slice owns it yet; Craig decides): the security events of V16.3.1 and V16.3.2. |
| V16.3.4 | Unscheduled (no slice owns it yet; Craig decides): core and KV failures log a WARN line (Q16), but no test asserts it. |

The annotations are drawn from the candidate map. They may describe earlier implementation milestones. Treat them as review questions until confirmed against current code and behavior.

## Review work packages

| Area | Source entry points | Evidence to execute and record |
|---|---|---|
| OAuth/OIDC, login and session security | `kn-identity/CLAUDE.md`, `kn-identity/.claude/docs/asvs.md`, specs p1/09a, p1/09b and p5/01–11 | Code authorization, PKCE, exact redirect, client secret, refresh reuse, token claims, MFA/recovery, password policy, login enumeration, session expiry/revocation, tenant issuer and forwarded host tests. Include the Phase 5 OIDF and auth suites. |
| Edge authentication and authorization | `kn-edge/CLAUDE.md`, `kn-edge/crates/kn-edge-core`, spec p1/10, p2/14, p2/18 and p9/04 | Verify token signature, issuer, audience and expiry, PAT handling, route admission, signed assertions, CORS/CSP/security headers, guest scopes and rate admission. Exercise lost/reordered config, stale generation and multiple replica cases; assert fail-closed and convergence. |
| Tenant and node isolation | `kn-core/crates/core-authz`, `kn-db`, specs p2/14, p2/25 and p9/01–07 | Cross-tenant, node assignment and profile escalation negatives; RLS and role-binding checks; direct internal endpoints with invalid identity, shared token or forged assertion; review module delegated and service-principal boundaries. |
| Credential protection and operations | `kn-identity/docs/asvs.json`, specs p2/21, p3/05, p5/08 and p10/18 | Verify current key sizes, signing/key rotation, vault grant and re-seal behavior, least privilege, revocation and KMS failure mode where enabled. Request only redacted runtime configuration. Review audit event coverage, logging, retention and alerts. |
| Supply chain and deployment | `.github/security-paths.yaml`, `.github/CODEOWNERS`, `distribution.yaml`, `scripts/distribution.py`, staging manifests | Verify candidate digests, provenance, dependency and image scans, CI protection, security codeowner review, TLS, network policies, secret mounts and internal endpoint access. Compare deployed digest inventory to the exact reviewed pin. |
| Migration-specific security | Phase 7 converter spec and acceptance suite (in development) | Independently inspect tenant-scoped extraction, source read-only role, target provisioning, import actor, scope validation, credential conversion, secret sealing, source/target integrity, error redaction, authorization parity and activation/rollback. Run synthetic negative tests before authorizing real-data rehearsal or cutover. |

## Reviewer deliverables

- A dated independent report identifying the reviewer, methodology, standard and applicability, exact commit, digest manifest, topology and environment. For each in-scope requirement, record pass, fail, not applicable with reason, or not tested, with evidence and remediation reference.
- A findings register with reproducible tests, severity/risk explanation, affected revisions and fixes, independently verified remediation and explicit disposition of any residual risk. Do not publish secrets, customer records or exploit details outside the agreed review channel.
- An evidence index containing the exact CI and gate links, ASVS map and test logs, deployment configuration attestations, source and target identity, and applicable module and migration acceptance results.
- A release-readiness conclusion with unresolved items, remediation status and independent sign-off on the actual release after any security-relevant changes.

## Production cutover evidence checklist

- Phase 5 official both-topology pair passed on the release platform, plus required modules and applicable feature gates.
- Independent identity and edge ASVS Level 2 assessment complete; findings remediated and retested or approved by the accountable owner according to the recorded review.
- Converter and migration acceptance pass on synthetic fixtures and a fresh isolated production restoration. All counts, canonical digests and authorization/identity/integration cases reconcile.
- Target deployment exact pin, tested backup restore, alerts, latency/error/RSS dashboards, freeze and rollback runbook, agreed activation/rollback roles and observation window.
- Record the final decision and link its evidence. The prepared pack and map check do not constitute the requested independent assessment.
