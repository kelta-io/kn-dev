# 3. Identity, edge, credentials, rate limiting

Source: `main` snapshot 9f2b65e48. Paths are relative to it. `ID/` = `kn-identity/crates/kn-identity/src/`, `CORE/` = `kn-core/crates/kn-core/src/`.
Method: reading, grep and line counts only. Nothing was built or run. Every "lines saved" figure is an estimate from the sizes of the blocks named, not a measured diff.

## Short answer

- Identity is not 110k lines of product. It is about 48.5k production Rust, 46k tests, 16k comments and blanks. Almost nothing is generated (15 small HTML templates, 28 SQL migrations).
- The data model is already consolidated: one `claim_link` table with a purpose, one `delivery_intent` table, one `grant`/`grant_token` pair, one revoke procedure, one revocation feed. **The redundancy is in the code above those tables**: each slice copied the previous slice's transaction.
- The largest disproportion is p2/18 rate admission. It carries a distributed-clock design, a custom Postgres C extension and 11 tables for budgets that are unlimited by default.
- All the sign-in methods stay. The password/MFA/federation/magic-link/headless endings are really different.

## Ranked findings

| # | Finding | Verdict | Est. prod lines (removed / added) | Effort | Risk | Security path | Confidence |
|---|---|---|---|---|---|---|---|
| 1 | Rate admission: replace the clock and recovery ledger with one GCRA row | CHANGE (reverses recorded owner decisions) | -1,500 / +250, plus most of 2.5k test lines, C extension | L | med | yes | design VERIFIED, replacement LIKELY |
| 2 | Observe/fence/replan exists to carry one boolean | DELETE | -700..-1,000 / +100 | M | med | yes | VERIFIED |
| 3 | "Mint link, seal mail, audit, commit" copied 6 times | MERGE | -600 / +170 | M | med | yes | VERIFIED |
| 4 | One budget row instead of 7+ fixed-window tables | MERGE (with 1) | -350 / +80, 7-8 tables to 1 | M | low | partly | VERIFIED |
| 5 | Principal-token minting written 3-4 times | MERGE | -450 / +180 | M | med | yes | VERIFIED (impersonation transaction LIKELY) |
| 6 | Hosted and headless magic link decide the same thing twice | MERGE the shared middle | -250 / +100 | M | med | yes | VERIFIED |
| 7 | Audit coalescing windows: 4 tables, 7 writers | MERGE | -350 / +120 | M | low | partly | VERIFIED for identity and vault; `audit_touch_window` schema only |
| 8 | In-process slot counters, about 8 types | EXTEND EXISTING | -300 / +80 | S-M | low | partly | LIKELY |
| 9 | User and assignment reads go by both HTTP and SQL | EXTEND EXISTING (SQL) | -300 / +50 | M | med | yes | LIKELY |
| 10 | Identity's delivery worker vs `kn-jobs` | investigate | unknown | L | med | yes | GUESS on savings |
| 11 | Small copies, compatibility code, migration squash | DELETE | -250 / +40 | S | low | yes | VERIFIED mostly |

Order: 3, then 2, then 6 (each makes the next smaller); 4 with 1; 5, 7, 8, 11 are independent.

## Findings

### 1. Rate admission is out of proportion to what it limits

**Evidence**
- Tables: `kn-core/crates/kn-core/migrations/0031_rate_admission.sql` (293 lines; install marker, authority, context, and realm/head/receipt for both IP and tenant) and `0125_rate_capacity.sql` (129 lines; capacity, credential generation). 11 tables.
- Code: `CORE/admission/` about 1,854 code lines (ledger 831, operator 458, recovery 369, routes 112, others). Tests: `CORE/admission/it.rs` 2,476 total lines and `kn/tests/rate_fleet.rs` 490.
- `clock-provider/`: 218 lines including a C extension over `CLOCK_BOOTTIME`, its own image, an operator install step and a runbook (`kn-core/docs/runbooks/rate-admission.md`).
- Specs: the p2/18 set is about 2,484 lines in 7 files, plus counterexample scripts in `specs/p2/evidence/`.
- Ordinary budgets seed unlimited. The guest budgets seed closed, with an in-flight cap of 4 (`specs/p2/18-rate-limits.md:399`, `:813`).

**Simpler mechanism.** Keep synchronous admission at the edge, and `kn-rate`'s `gcra.rs`, `keys.rs` and `policy.rs`. Replace contexts, sequences, receipts, unknown-clock recovery and the C extension with one table `rate_head(realm, key_hash, tat)` and one upsert on `clock_timestamp()`. Clamp the stored time to at most now plus one burst, so a backward clock step denies for at most one burst and a forward step admits at most one extra.

**What is lost.** Exactness across a clock step or a database failover, and (as I read the receipts) de-duplication when an admission answer is lost and retried: a retry would be charged twice. p2/18 D1 already accepts "an approximate rate envelope with advisory UTC-day usage; no strict daily cap". Daily guest budgets need checking against a single-row GCRA before this is specified.

**Needs the owner.** This reverses decisions on record: synchronous shared admission (2026-11-03, kept here), the unknown-clock closure, and the 2026-11-06 note that "the ledger, clock and recovery design stay, since a limit must still work when set". A limit would still work when set; only the clock proof goes. A likely side benefit, which I inferred and did not check: a custom C extension rules out most managed Postgres services.

Other users of the ledger to carry over: per-app `rateLimitPerMinute` (p10/15, `CORE/admission/ledger.rs:45-50`, `:335`) and the node share (p9/11, `NODE_SHARE`).

### 2. The observe / fence / replan protocol carries one boolean

**Evidence**
- `ID/delivery/fence.rs` `target` takes an HTTP observation from core, opens a transaction, takes the guard and user lock, then re-reads everything itself through `core_identity_data::security::target`. The only fact it still takes from the observation is `platform_admin()`.
- Core computes that with one `EXISTS` on `platform_admin` (`kn-core/crates/core-authz/src/identity_security.rs:119-120`; handler `:414-440`).
- 21 production call sites of `security_subject`, and 16 `Err(fence::Error::Replan)` arms, across recovery, magic link, password, MFA, unlock, delivery, headless and impersonation.
- The trigger `kn_identity_platform_grant_change` (`migrations/0020_identity_security.sql:182-194`) already writes `identity_user_security` in the same transaction as every grant or revoke, under the same guard.

**Simpler mechanism.** Add `platform_admin boolean` to `identity_user_security`, maintained by that trigger. The locked read then returns it. One `fence::locked_target(...)` replaces the RPC, the lease, the coordination compare and the replan loops.

**Why it is safe.** The spec's reason for the protocol is that Identity must not read the grant table (`specs/p2/17-technical-contracts.md`, "Target observation and B", about :93-122). It still would not. It also removes the window between observation and commit.

**Watch**
- The trigger's `grant_xid IS DISTINCT FROM pg_current_xact_id()` guard skips a second change in one transaction. The boolean must be set outside that guard, or a grant then revoke in one transaction leaves it wrong.
- The flag becomes readable in any `TenantTx` of that tenant. Column privileges can restrict it if that matters.

**Keep:** `subject_generation`, the credential epoch, the guard-then-user lock order, the re-check at redemption, and `security_admit` (the caller's permission decision).

### 3. One mint function for mailed one-time links

**Evidence.** The same block of about 100 lines (epoch, token, intent identity, recipient node, URL, variables, freeze, seal, insert link, insert intent, wake, audit, commit) is at:
`ID/recovery.rs:643-745`, `ID/magic_link.rs:458-572`, `ID/headless/mod.rs:605-708`, `ID/delivery/commands.rs` ~430-535, `ID/delivery/automatic.rs` ~272-395 and ~645-728. Partial copies: `delivery/manual.rs` ~100-183, `claim.rs:189-216`, `delivery/notices.rs:80-108`, `delivery/automatic.rs` ~596-643, `impersonation/notice.rs`.

The differences are parameters only: purpose, URL, lifetime, actor, resume target, headless request, work id, node, extra variables.

**Simpler mechanism.** `delivery::issue::mint(tx, lock, current, Issue { .. })`, with the link optional so notices use it too. No new table.

**Also**
- Two cleanup tasks delete ended links (`ID/recovery.rs:1047-1100`, `ID/magic_link/cleanup.rs`) on the same retention setting. They cover PASSWORD_RESET and EMAIL_VERIFICATION (`store/sql.rs:730`) and MAGIC_LINK, PORTAL_INVITE and PORTAL_SIGNUP (`magic_link/store.rs` `delete_spent`). The only other `DELETE` I found on `identity.claim_link` is user erasure. **So ended FIRST_PASSWORD and ADMIN_RESET links look never to be cleaned up.** One task over all purposes fixes it; it must keep `delete_spent`'s exception for links that a `delivery_work` row references.
- Purpose lists and purpose-to-template pairs are repeated as CHECK constraints over several migrations. The template key follows from the purpose.

### 4. One budget table for per-minute limits

**Evidence.** The same insert-row, lock, reset-or-increment logic, each with its own table:

| Table | Code |
|---|---|
| `api_call_budget` | `CORE/api_calls/caller.rs:163-199` |
| `llm_call_budget` | `CORE/llm/client.rs:283-325` |
| `connector_call_budget` | `CORE/connectors/store.rs:512-550` |
| `credential_test_budget`, `platform_credential_test_budget` | `CORE/vault/store.rs:233-290` |
| `module_fetch_budget` | `kn-core/crates/core-modules/src/store.rs:758-770` |
| `tenant_module_budget` (five counters) | `core-modules/src/installs/store.rs:117-145` |
| `tenant_module_caller_budget` | same file, after `TAKE_DIRECT_CALL` |

The first three are line-for-line the same apart from the table name. They already disagree on one edge: three reset when the clock goes backwards, and the vault's does not (`elapsed >= BUDGET_WINDOW_SECS` only).

**Simpler mechanism.** One `take(tx, key, limit, window)` on one `rate_budget(tenant_id, key, ...)` table, using the single-statement upsert that `installs/store.rs` already has. If finding 1 is accepted, this is the same table. The platform-wide credential test needs a platform row, so either a nullable tenant with its own policy or a second small table.

**Keep apart:** `connector_usage` (in-flight, daily and vendor pause; `core-connectors/src/limits.rs`), and limiters that count rows that exist anyway (links sent, notifications, documents, invitations).

### 5. One way to mint a principal token

**Evidence**
- `ID/oidc/claims.rs:249-486`: `issue_service`, `issue_machine`, `issue_delegated` and `issue_impersonation` each have their own input struct and the same 30-line body over the private `Access` struct. They differ in client id, scope, `auth_method`, `act`/`source` and `mode`.
- SQL: `insert_service_grant`, `insert_delegated_grant` (`ID/store/sql.rs:1556`, `:1756`) and `insert_machine_grant` (`ID/store/sql/apps.rs:470`) are the same insert with different literals.
- Transactions: `service_token.rs:406`, `connected_apps/token.rs:277` and `delegation.rs:305` share open, lock, re-read, database clock, `status_changed_at` check, subject, root assignment, issue, revoke excess, audit. `impersonation/api.rs:369` appears to follow the same outline; I did not read it line by line.

**Simpler mechanism.** One `Issue` value with a `kind`, one grant insert, and one "lock principal and re-read at the database clock" helper. The checks that decide whether each token may exist stay in their own modules, in their present order.

### 6. Hosted and headless magic link

**Evidence.** `ID/magic_link.rs:368-455` and `ID/headless/mod.rs:487-603` make the same decision: find by email, active, live assignment, not a platform admin, lock, fence, re-offer, window count, mint. Redemption in `magic_link.rs:926-1160` and `headless/token.rs:267-520` shares lock, fence, open link, eligibility, MFA decision, redeem, supersede and cancel mail.

**Simpler mechanism.** Two shared steps: "eligible portal user" and "spend link". Keep both endings: a browser session with the other-browser confirmation, and a PKCE-bound grant.

**Decide once.** Headless refuses at request time when the MFA rule would block sign-in; hosted finds out at redemption. The shared step should keep this as an explicit parameter, or the owner picks one behaviour.

### 7. Audit coalescing windows

**Evidence.** "First event now, count repeats, closed event later" is implemented in `identity.audit_window` (`ID/audit/coalesce.rs`: `observe`, then `observe_service_token` :319, `observe_delegated_token` :406 and `observe_acting_principal_token` :500), in `platform_credential_read_window` and `credential_read_window` (`CORE/vault/store.rs:428-` and the tenant copy after it), in `audit_touch_window` (`migrations/0310_audit_store.sql:207`, used by `core-metadata/src/touch.rs`), and in the edge's memory.

The three token observers are the same 50 lines with a different key and details.

**Simpler mechanism.** Step 1, cheap: one identity `observe_issue(key parts, target, details, event)`. Step 2: one core window table keyed by a hash with JSON details, as identity has. Identity and core could then share one helper in `kn-audit`.

**Keep apart:** the edge's in-memory windows. The edge has no database by design.

### 8. In-process concurrency slots

About eight small types: `CORE/module_routes/caps.rs`, `CORE/concurrency.rs`, `CORE/reports/concurrency.rs` (close to a copy of the former's queue), edge `guest.rs:132` `GuestSlots`, identity `audit/admission.rs`, `kn-module` `router.rs` `InFlight`, `core-modules` `fetch.rs` `Slots`, `headless/signup.rs:137`. One keyed-slots type, with an optional FIFO wait, in an SDK crate would serve them.

**Keep apart:** `core-wasm` `shares.rs` (fuel and memory accounting) and byte budgets. The guest cap is counted in the edge **and** in core on purpose (`specs/p2/25:541`, `specs/p2/18-rate-limits.md:387`): keep both counts, share the type.

### 9. One read path for user rows

`ID/assignments.rs:246-279` gets live assignments over HTTP (two calls for `live_of_user`), while `ID/delivery/node` reads the same rows through `core_identity_data::assignments`. Magic link and headless find a user by SQL (`signin::by_email`); recovery uses HTTP (`lookup_any`). The `CoreApi` trait has about 30 methods with fail-closed defaults.

**Direction:** row reads go through `core-identity-data`, which identity already links and runs in its own `TenantTx`. HTTP stays for what core computes or owns: permission decisions, sign-in page data, provisioning writes, vault secrets, registries. This also removes an HTTP call made while the user lock is held (`connected_apps/token.rs:301-304`, `service_token.rs:435-439`). I did not check every call site, and principal reads may include computed fields.

### 10. Delivery worker vs `kn-jobs` (not a recommendation yet)

Identity does not depend on `kn-jobs`; it has its own worker, queue, dispatch, quarantine, work and trigger files (about 1,300 lines). I read only headers and sizes. Sealed bodies must stay, since the mail holds a live token. Worth a short look after finding 3, not before.

### 11. Small deletions

- `normalize_email` and `MAX_EMAIL_CHARS` in both `recovery.rs:59,414` and `magic_link.rs:63,102`; a third constant in `federation/discover.rs:39`.
- `shell_login` (`recovery.rs:77`) and `shell_sign_in` (`magic_link.rs:116`).
- Seven copies of an `Unavailable`/`Failed` error pair across recovery, magic link, headless and delivery.
- `delivery/crypto.rs`: the envelope v1-to-v2 mapping for old rows. Nothing is in production.
- Squash the identity migrations' repeated CHECK rewrites.
- Stale doc in `core-identity-data/src/lib.rs`: it says identity reaches the data "through the internal API", but identity links the crate.

## Answers to the questions

**One-time links and codes.** One table already, seven purposes: first password, admin reset, password reset, email verification, magic link, portal invite, portal signup. One intent table. One failure floor (`audit::attempt`). What is duplicated is issue (finding 3), part of redeem (6) and cleanup (3). I did not establish where the first admin, device codes or any SMS/email OTP sit beyond this table; MFA factors have their own table, rightly.

**Bearer credentials.** Mostly right. Codes, refresh, direct login, service, delegated, machine, device and impersonation grants share `grant`/`grant_token`, one revoke procedure and the revocation feed. Platform, connected-app and URL clients all map to one `Client` type (`ID/clients.rs`). The overlap is in minting (finding 5). `client_secret` and `connected_app_secret` are two tables for one idea, but one is platform-scoped and read in a `PlatformTx`, so the gain is small.

**Federation, JIT, impersonation, headless, customer identity.** From the module headers and partial reading, these are layers rather than copies. JIT (`federation/provision.rs`) is a branch inside the federation callback, and federation already runs on the shared attempt and floor. The real overlap is hosted vs headless magic link.

**Duplicate ownership of user data.** No. `core-identity-data` (2,829 lines) is a shared row library, not a second owner. `kn-identity-admin` (1,000 lines) is a small operator CLI. The issue is two read routes (finding 9).

## Limiter inventory

| Limiter | Storage | Clock |
|---|---|---|
| Edge rate admission (IP, tenant, guest, per-app, node share) | Postgres, 11 tables | C extension over `CLOCK_BOOTTIME` |
| Seven budget tables (finding 4) | Postgres row per key | `clock_timestamp()` or `now()` |
| `connector_usage` | Postgres row, in-flight count included | passed in as Unix seconds |
| ACME orders | rows plus advisory lock | `now()` |
| Links, signups, notifications, documents, invitations | counts or sums over rows | database |
| `quota_usage`, `member_quota_usage`, `org_node_period_usage`, `node_quota` | Postgres | period; not read in detail |
| Notify channel pacing, wasm log lines, report grantee search, audit member windows, realtime messages | process memory | process clock |
| Concurrency slots (finding 8) | process memory | none |

## Keep as is

- Every sign-in method, and both magic-link endings.
- A GET never redeems a link; opening one in another browser asks for confirmation.
- `claim_link` with purposes, `delivery_intent`, `grant`/`grant_token`, the revocation feed.
- The uniform answer and failure floor (`audit::attempt`).
- Credential epoch, `subject_generation`, lock order and re-check at redemption.
- Sealed mail bodies.
- PATs in core.
- `kn-jose`'s separate verifiers. Distinct token types with distinct checks prevent one being accepted as another.
- The `Kn-Assertion` verifier, and the separate browser-push enrolment proof: its header says the internal token alone must confer no authority.
- Both guest concurrency counts.

## Not looked at, or only partly

- Edge `pipeline.rs` (2,503 lines), `kn-routes`, `kn-egress` and `kn-service` beyond sizes and headers.
- Federation internals, MFA flow, OIDC sign-in, refresh, device and logout for internal repetition.
- SCIM, and core's user-provisioning writes.
- Quota metering tables and p9/11 in detail; the overlap between `member_quota_usage`, `quota_usage` and `org_node_period_usage` is unexamined.
- p9/10 custom domains beyond the order limiter.
- Test code: 46k lines in identity were counted, not reviewed. Findings 2, 3 and 6 should shrink them, but I have no estimate.
- Spec status lines were read, not checked against the code.
