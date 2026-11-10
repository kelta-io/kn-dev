# P3.14 — Inbound webhooks (security): flows started by signed deliveries

> **Status:** ✅ Built 2026-11-09. Merged and released: kelta-io/kn-protocol#168 (the contracts);
> kelta-io/kn-core#184 (v0.46.0: the trigger and credential types, the verify-only `flows.webhook`
> capability, the receiver, the route). Every internal test of §6 passes in kn-core (at the paths
> below), and the 11 black-box cases passed twice with `KN_PHASE=3` on a local all-in-one test
> stack whose `kn` was built with that kn-core. `kn`'s pin moves with the Phase 3 pin chain. Open:
> the split topology run and the Phase 3 gate (slice p3/16); no gate run is implied. Build notes:
> §10. Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted 2026-11-09; the reviewer bot's findings are in §9. Field errors follow the platform: `400` at the field's
> pointer with a camelCase constraint code from `errors.yaml` → `constraints` (spec p2/08); `422`
> stays for checks inside `definition` and for action refusals (spec p3/02 D3, D4).
> **Repos:** kn-core (the `webhook` trigger type, the `webhook-secret` credential type and the
> `flows.webhook` read capability, the receiver, the route in core's package, the flows' computed
> `webhookUrl`; the `hooks` reserved segment; spec p3/05 C13's verify-only kind), kn-protocol (as
> spec text until Craig approves), kn-dev (`acceptance/automation/`). kn-edge serves the new route
> from the registry and needs no code change · **Extractor session:**
> the Phase 3 planner session, 2026-11-09 · **Implementer session:** a p3/14 implementer, 2026-11-09
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths: `FWC` = `kelta-worker/src/main/java/io/kelta/worker/controller/FlowWebhookController.java`,
`FWP` = `kelta-worker/src/main/java/io/kelta/worker/service/FlowWebhookPolicy.java`, `ISB` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/flow/InitialStateBuilder.java`,
`GWY` = `kelta-gateway/src/main/resources/application.yml`, `TRG` =
`kelta-marketing/src/content/docs/automation/triggers.md`, `CONC` = `.claude/docs/concerns.md`, `ALF`
= `kelta-ui/app/src/components/flows/AutolaunchedTriggerForm.tsx`. Terms of specs p3/01, p3/02,
p3/03 and p3/05 are used as defined there; [`README.md`](README.md)'s design calls 3, 6 and 9 and
Decision Q1 apply.

## 1. Scope

Inventory row: `core.flows.webhook-triggers` (re-decided `port` by Q1, Craig 2026-11-08)

Today any active `AUTOLAUNCHED` flow answers `POST /api/webhooks/{flowId}` with no authentication:
the flow's id is the only secret. A flow may opt into a shared-secret header, an HMAC of the query
string, `GET`, form bodies and a custom answer, but no flow does (0 of 45 autolaunched flows in 21
tenants has a `webhook` block); the UI's "API key" and "HMAC signature" options are saved and read
by nothing. Errors before authentication tell anyone holding a flow id whether it exists and how
it is set up (reference findings). Q1 keeps the job, an outside system starting a tenant's flow, and
makes it safe:

- **The `webhook` trigger type**: a flow names a vault credential of the new type
  `webhook-secret`, bound to that flow.
- **The receiver** `POST /{slug}/hooks/{flow}`: a `public` route that checks a Standard Webhooks
  signature (`webhook-id`, `webhook-timestamp`, `webhook-signature`, HMAC-SHA256) through a
  verify-only vault capability before writing anything, answers every failure to authenticate with
  one `401`, starts one run per `webhook-id`, and answers `202` at once.
- **Who may set the secret**: holding it is acting as the flow's run-as user, so setting it needs
  the same coverage of that user's rights as writing the flow (spec p3/06 C17).
- **The URL** as a computed attribute of the flow, which the designer shows (slice 13).

Inbound webhooks are server-to-server: no browser calls the receiver. A webhook writes no signal in
Phase 3 (D4). Its cases are `acceptance/automation/tests/webhooks.spec.ts` (`forSlice('p3/14')`).

### Terms

| Term | Meaning |
|---|---|
| sender | The outside system that calls the receiver. |
| delivery | One `POST` to the receiver. A sender retries a delivery with the same `webhook-id`. |
| webhook flow | A flow whose `trigger.type` is `webhook`. |
| webhook secret | A `webhook-secret` credential: `whsec_` and the base64 of 24 to 64 random bytes, as Standard Webhooks defines it. |
| Standard Webhooks | The signature scheme of [standardwebhooks.com](https://www.standardwebhooks.com/) (v1, symmetric). |

### Reference findings

1. **Unauthenticated by default.** Without a `secret`, `authenticates()` is always true (`FWP:139-142`);
   the docs call the flow id "the shared secret" (`TRG:106-108`). That id appears in logs (`FWC:96`),
   the UI, CLI output and traces. Every active `AUTOLAUNCHED` flow is a target (`FWC:107-114`).
2. **The opt-in secret is plain flow metadata**: stored in `trigger_config` and served by every
   flow read, export and package (`CONC:806-811`). The HMAC `sig` covers only the query, not the
   body, method or flow; it never expires and has no replay protection (`FWP:139-176`,
   `TRG:154`, `TRG:172-173`); its canonical form is ambiguous (`a=1&b=2` and `a=1%26b%3D2` sign the
   same). The raw query, `sig` included, is a trace attribute.
3. **Dead UI.** `authentication: NONE | API_KEY | WEBHOOK_SECRET` ("HMAC signature verification")
   and `webhookPath` are saved, and no backend code reads them (`ALF:16-24,87-128`): an admin can
   believe a signature is checked while the endpoint is open.
4. **Pre-authentication oracle.** In order, before any check of the sender: `404` unknown flow,
   `400` not autolaunched, `400` inactive, `400` no definition, `403` an invalid `webhook` block
   with the validator's message, `405` with `Allow`, `415` echoing the accepted bodies; then `401`
   (`FWC:96-173`).
5. **Input.** A JSON object, a form or a query becomes `$.input`; only `content-type` and
   `user-agent` reach `$.headers`, so a flow cannot check a third party's own signature
   (`FWC:179-196`; `ISB:112-134`). The run acts as `run_as_user_id`, else the flow's creator
   (`FWC:216`).
6. **No idempotency.** Every call starts a new run (`JdbcFlowStore.java:87`); there are no delivery ids.
7. **Limits.** A 10 MiB body (`GWY:45-48`), stored whole in the run's state; a per-IP bucket of
   300/min shared by every flow, keyed by a spoofable `X-Forwarded-For` hop and open when Redis is
   down (`GWY:144-154`); an unbounded queue in front of 10 engine threads.
8. **Answers.** `200` with the run's id; or a static custom body, `text/html` included, served on
   the tenant's host to anyone (`FWP:231-276`, `CONC:814-815`); or a redirect.
9. **Usage.** 0 flows have a `webhook` block; the run history retained at extraction (8 days) holds
   no webhook-started run. `core.flows.webhook-triggers` counted 14 requests in 30 days on the
   `/api/webhooks` prefix, which inbound mail and SES notifications share.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An outside system starts a tenant's flow over HTTPS with a JSON body, which becomes the run's input. | `FWC:78-84,179-187` |
| R2 | The receiver answers at once; the run proceeds in the background. | `FWC:221-247` |
| R3 | A webhook-started run acts as the flow's run-as user. | `FWC:216` |
| R4 | Only an active flow set up for webhooks answers. | `FWC:107-122` |
| R5 | A secret, when set, is compared in constant time, and is never logged. | `FWP:39,208-210` |
| R6 | The admin can copy the flow's webhook URL. | `GET /api/flows/{id}/webhook-url` (`FWC:309-333`); `ALF:34-84` |

## 3. Deliberate changes

### The trigger and the secret

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The `webhook` trigger type.** A `trigger-types` entry (core's package): `configSchema` `{secret}` (required, no other member; `x-kn-ref` `{type: credentials, by: key, scope: tenant, onDelete: restrict, credentialTypes: ["webhook-secret"]}`, spec p3/05 C12), `requiresRunAs: true`, `runState` `trigger` `{type: "webhook", webhookId, sentAt, receivedAt}` and `input` the flow's `inputSchema` when it has one, else any JSON object. A flow is reached as a webhook only through this type: `AUTOLAUNCHED` and the `webhook` block go. A flow's `trigger` is `x-kn-access` when the old or the new value has type `webhook`, so a PAT exposes a flow to the internet only with consent (spec p3/05 C10). | yes | finding 1: no flow is open by default; review B2 |
| C2 | **The `webhook-secret` credential type** (core's `credential-types` entry, tenant scope): `propertiesSchema` `{flow}` (the flow's name, required, `^[a-z][a-z0-9-]{0,62}$` as spec p3/02's natural key, `x-kn-secret-binding: true`), `secretSchema` `{key}` (required, `^whsec_[A-Za-z0-9+/]{32,86}={0,2}$`, whose base64 decodes to 24–64 bytes), `testable: false`. The admin pastes the sender's secret, or makes one (`whsec_` and `openssl rand -base64 32`) and gives it to the sender. Every vault rule holds (spec p3/05): write-only, sealed, bound to `flow`, audited, PAT consent to set it. Rotation is the sender's: Standard Webhooks senders sign with the old and the new secret during their window, so pasting the new one loses no delivery; an admin who replaces a secret the sender does not yet hold refuses deliveries until the sender has it (documented, D7). | yes | Q1: the secret in the vault; finding 2; review m2 |
| C3 | **Checked on save** (spec p3/02 C3): a missing credential or one of another type is `400 reference` at `/data/attributes/trigger/config/secret` (spec p3/05 C12). Activation also needs the credential to be active, to have its secret set and to name this flow in `flow`: `400 webhookSecretUnavailable` there otherwise. A flow's name is its URL; renaming a webhook flow is refused like any natural key change (`400 immutable`). While an active webhook flow names a credential, a write that deactivates it, clears its secret (`secret: null`) or changes `flow` is `409 IN_USE` (as spec p3/05 refuses the delete); replacing the secret is allowed. | yes | an active webhook flow that cannot verify a delivery is a silent failure; review M3 |
| C4 | **Setting the secret is acting as the run-as user.** Whoever holds a webhook secret starts runs as the flow's `runAs`, so spec p3/06 C17's comparison applies to the secret too: a write that sets the secret of a `webhook-secret` credential or changes its `flow` needs the writer's grants to cover the `runAs` of the flow it binds, when that flow exists (`400 runAsNotPermitted` at `/data/attributes/secret`, or at `/data/attributes/properties/flow`); a write of a webhook flow that activates it, changes its `runAs` or names another credential needs the credential's `secretUpdatedBy` (spec p3/05 C2) to cover the resulting `runAs` (`400 runAsNotPermitted` at `/data/attributes/trigger/config/secret`). A plan apply runs the same checks as its user. | yes | review B2: `MANAGE_CREDENTIALS` must not become "act as any flow's run-as user" |
| C5 | **The verify capability `flows.webhook`** (spec p3/05 C13, amended in this PR with a verify-only kind; code in kn-core, a security path). `verify(flow, webhookId, timestamp, body, signatures) → Verified \| Refused`: it opens the credential that the flow's own `trigger.config.secret` names (the URL selects the flow, never a credential: an accepted departure from C13's "never a caller-supplied name", since the flow's binding must still match); type `webhook-secret` only; destination check: the credential's normalized `flow` equals the flow's name; an inactive credential or one without a secret is refused. The key never leaves `core-vault` and is zeroized after the comparison. Only `Verified` sets `lastUsedAt`, counts `kn_vault_reads_total{capability="flows.webhook",outcome="ok"}` and audits through spec p3/05 C19's window; `Refused` counts `outcome="refused"` and writes nothing. | yes (audit log) | review B1: a forged delivery must not touch the credential's use record |

### The receiver

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **The route** `flows.webhook` in core's package `routes` (spec p1/10): base `root`, `tenant: true`, path `/hooks/*`, methods `POST`, target `kn-core`, `auth: public` (no credential read, a `tid`-only assertion; a client's `Authorization` and `Cookie` never reach core), `maxBodyBytes` 1048576, `cors: edge`, response headers `api`. Core takes the tenant only from the assertion's `tid`, never from the path. Senders send no `Origin`; a request with an origin outside `edge.cors.allowed-origin-patterns` gets the edge's `403`, and a preflight `405` (the route has no `OPTIONS`). The segment `hooks` joins the reserved first segments after a slug (spec p1/11's route-row `path` check: `api`, `auth`, `login`, `ui`, `ws`), so no tenant page shadows it or is shadowed; the PR checks existing rows. It sits outside `/{slug}/api/**` because a delivery is Standard Webhooks, not JSON:API (CLAUDE.md rule 2). Spec p2/18's pre-authentication admission applies to it as to every public route. | yes | Q1; rule 7; review m4 |
| C7 | **Checks of the request alone come first** (no flow and no secret is read), in this order: a body over the cap is `413`, the cap being the smaller of `flows.webhook.max-body-bytes` (default 131072) and `flows.run.max-state-bytes` (spec p3/03) less 4096, the room `$.trigger` and `$.run` take; a `Content-Type` other than `application/json` or `application/*+json` (parameters ignored), or a `Content-Encoding` other than none or `identity`, is `415`. The route has no decompression layer, and the signature covers the octets as received. | yes | finding 4; review m1 |
| C8 | **Then authentication, with one answer for every failure.** (a) The headers: `webhook-id`, `webhook-timestamp` and `webhook-signature` each exactly once (a repeated or comma-joined field fails); `webhook-id` matches `^[A-Za-z0-9_-]{1,256}$`; `webhook-timestamp` matches `^[0-9]{1,12}$` and is within `flows.webhook.tolerance-seconds` (default 300) of now in either direction, compared with checked arithmetic; `webhook-signature` is a space-separated list of at most 16 entries `<version>,<base64>`. (b) The tenant's deliveries in flight past (a) are under `flows.webhook.max-concurrent-verifications` (default 16): over it the answer is `503` with `Retry-After: 1`, before any lookup, whatever the flow. (c) The flow: the tenant's registry of webhook flows (name to credential, active, `runAs`), filled and changed only by `ConfigChanged` (rule 3), names an active webhook flow; an unknown name reads no database. (d) `flows.webhook` verifies (C5): some `v1` entry, strict standard base64 of exactly 32 bytes, equals in constant time and in full the HMAC-SHA256 under the key of `<webhook-id>.<webhook-timestamp>.<body>`, each as the octets received; entries of other versions are ignored. Any failure in (a), (c) or (d) answers the same `401` (C11), and nothing is written. Several `v1` entries let a sender rotate its secret (Standard Webhooks). | yes | findings 1, 2, 4; review B1, M2 |
| C9 | **After authentication**: a body that is not an I-JSON object (RFC 7493: UTF-8 without a byte-order mark, no duplicate member names) is `400`; a body outside the flow's `inputSchema` is `400` with each problem's pointer into the body (C11). A run-as user who is inactive answers `503` with `Retry-After` half the tolerance (rounded down) and starts nothing, so the sender's retries succeed once an admin fixes it. A flow with `flows.webhook.max-queued-runs` (default 1000) runs already `QUEUED` answers `503` with the same `Retry-After` and writes nothing. Otherwise one run starts, `QUEUED`, on the flow's current version (spec p3/03 C3), with `chainDepth` `0` (spec p3/09 C10), and the receiver answers `202` with no body. | yes | R1, R2, R3; review M1, m1, m5 |
| C10 | **One run per delivery.** `(flow, webhookId)` is unique on runs (`triggerDelivery`): a delivery whose id already started a run of the flow answers `202` and starts nothing. The id stored is the id verified. A sender's retry keeps its id (Standard Webhooks), so a timeout on the sender's side never doubles a run. A replay outside the tolerance fails C8's timestamp check. A retry of a webhook run (spec p3/03 C13) does not copy `triggerDelivery`. | yes | finding 6; review M2, m5 |
| C11 | **Answers.** `202` has no body. Every other answer of the receiver is `application/problem+json` (RFC 9457) with `type: about:blank`, `status` and `title` (the reason phrase); a `400` adds `errors`: `[{pointer, code}]`, `code` a constraint code (spec p2/08), `pointer` an RFC 6901 pointer into the body. A `401` carries `WWW-Authenticate: StandardWebhooks` (RFC 9110 §15.5.2). Apart from a `400`'s `errors`, the status, headers (except `Date` and `X-Request-Id`) and body are the same for every answer with that status. No answer's content names the flow, the secret, the run or the reason a delivery was not authenticated; the time to answer may differ (D1). The edge's own answers (an unknown slug's `404`, `413` over the route's cap, `429` from admission, `403` for a refused origin) keep their JSON:API form. | yes | finding 8: no tenant-authored content on a public route; review m3 |
| C12 | **The run state** (README design call 3): `$.input` is the body, once; `$.trigger` is `{"type": "webhook", "webhookId", "sentAt" (the timestamp, RFC 3339), "receivedAt"}`; `$.run` as for every run. No header and no query string reaches the run: the signature covers neither. The run acts as the flow's `runAs` (`actorSource: RUN_AS`). | yes | finding 5 |
| C13 | **Nothing secret is logged or traced.** The receiver's own spans and logs carry the route, the outcome and the flow's name after authentication; never the body, the signature, the key or the query string (the receiver reads no query; the platform's request spans follow spec p1/10). Its counter is `kn_flow_webhook_deliveries_total{outcome}` (`accepted`, `replayed`, `unauthenticated`, `invalid`, `too_large`, `unsupported_type`, `run_as_inactive`, `queue_full`, `busy`, `secret_unavailable`). `secret_unavailable` (an active flow whose credential C5 refuses for a reason other than the signature) also logs one `warn` line naming the flow, at most once a minute per flow; its delivery still answers the `401`. | no | finding 2: `sig` in traces; review M3 |
| C14 | **The URL is a computed attribute.** `flows` gains `webhookUrl` (read-only, outside the item like spec p3/05 C2's computed attributes, never in the tree): `<platform.public-base-url>/<slug>/hooks/<name>` for a webhook flow, else `null`; `null` too while `platform.public-base-url` is blank (its default, spec p2/13 C7). `GET /api/flows/{id}/webhook-url` goes. | yes | R6; review m5 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Unauthenticated deliveries; the flow id as the secret | C1, C8 | finding 1 |
| `X-Kelta-Webhook-Secret` and the query `sig`; `GET`; form bodies | no flow uses them (finding 9); `sig` signs only the query (finding 2). A signed one-click link (unsubscribe) is a mail feature for kn-notify when a tenant needs it | `FWP:45-46,99-176` |
| Custom answers (`text/html`, JSON, redirects) | C11: no tenant content on a public route; no flow sets one | `FWP:231-276` |
| `$.headers`, `$.query` in the run state | C12 | `ISB:112-134` |
| The UI's `authentication` and `webhookPath` | dead (finding 3); slice 13's form is the type's `configSchema` | `ALF:16-24,87-128` |
| `GET /api/flows/{id}/webhook-url` | C14 | `FWC:309-333` |
| Third-party signature schemes (Stripe's `Stripe-Signature`, Twilio, …) | not in Phase 3 (D2) | — |
| A 10 MiB body; compressed bodies | C7: the run state's cap bounds the body | finding 7 |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1. Addressed by the flow's name.** A flow's name is its natural key, the same in every
  environment of a git-backed tenant (spec p3/02 D13's reason), so the URL a sender holds survives an
  apply. The name is not a secret: authentication is the signature, and every failure answers the
  same `401` (C8, C11). The time to answer still differs between an unknown name (no read) and a
  known one (a credential read and an HMAC), so a caller can learn which flow names are webhook
  flows; a flow's name is configuration, not a secret, so that is accepted rather than padded with
  dummy work.
- **D2. Standard Webhooks only.** Q1 named it; Svix-based senders and any system the tenant writes
  can sign it. A sender with its own scheme (Stripe, Twilio) needs a verifier per scheme; each joins
  as a `webhook-secret`-like credential type with its own verifier when a tenant needs it, so the
  trigger's config names a credential, not a scheme.
- **D3. Bounds, not a rate budget.** Before authentication a delivery costs no write: the flow comes
  from memory, a refused verification writes nothing (C5), and the tenant's verifications in flight
  are capped (C8 b), so a flood costs at most that many credential reads and HMACs at a time; spec
  p2/18's pre-authentication admission (unlimited until an operator sets it, Craig 2026-11-06) and
  the body cap apply too. After authentication `flows.webhook.max-queued-runs` bounds what a leaked
  secret or a looping sender can queue per flow (C9), and the job queue's per-tenant concurrency
  bounds what runs (spec p3/01). A per-flow rate budget joins p2/18's definitions when a tenant
  needs one.
- **D4. A webhook writes no signal in Phase 3** (spec p3/08 D4 left it here). No flow waits on a
  callback today; a webhook flow can do the follow-up itself (update the record the callback is
  about). The seam: a `flow.signal` core tool a webhook flow calls, keyed as spec p3/08 C7 says, so
  the sender never needs `MANAGE_WORKFLOWS`.
- **D5. Run-as inactive answers `503`, not a failed run.** Unlike an event (spec p3/09 D6), a sender
  retries: answering `503` keeps the delivery, which succeeds once the admin fixes the run-as user.
  The sender is authenticated by then, so the answer tells it nothing new. `Retry-After` is half
  the tolerance, so a sender that re-sends its first attempt's timestamp still lands inside it.
- **D6. The receiver answers before the run.** `202` once the run row and its first step are
  committed; a sender never waits for the flow, and a run's output never reaches the sender. A
  synchronous answer is a later feature if a tenant needs one.

- **D7. Rotation is led by the sender.** Standard Webhooks senders rotate by signing with both
  secrets for a window (C8's several `v1` entries), and the vault holds one sealed key, so the admin
  pastes the new secret any time inside that window and no delivery is refused. Keeping a previous
  key in the vault for a grace period would add a second open path to a security capability for a
  case no sender needs; an admin who makes the secret gives the sender the new one before replacing
  it, or accepts the refusals until the sender switches (kn-core `docs/flows.md`).

## 6. Test map

### Black-box (`acceptance/automation/tests/webhooks.spec.ts`, `forSlice('p3/14')`)

Each case makes its own secret and signs in the test (`support/webhooks.ts`).

| Rule | Test |
|---|---|
| C1 | `webhooks.spec.ts › the webhook trigger type names a webhook secret and needs a run-as user` |
| C2 | `webhooks.spec.ts › the webhook-secret credential type binds its secret to a flow` |
| R1, R2, R3, C9, C12, C14 | `webhooks.spec.ts › a signed delivery starts the flow with its body as input` |
| C10 | `webhooks.spec.ts › a redelivered webhook id starts no second run` |
| C8, D7 | `webhooks.spec.ts › a rotated secret verifies a delivery signed with both` |
| C2, D7 | `webhooks.spec.ts › a replaced secret refuses deliveries signed with the old one` |
| C8, C11, R4 | `webhooks.spec.ts › every unauthenticated delivery answers the same 401` |
| C7 | `webhooks.spec.ts › a body that is not JSON is 415, one over the cap 413, one at the cap runs` |
| C9, C11 | `webhooks.spec.ts › a signed body outside the input schema is 400 at its pointer` |
| C3 | `webhooks.spec.ts › a webhook flow needs an active secret bound to it` |
| C6 | `webhooks.spec.ts › another tenant's slug never reaches this tenant's flow` |

### Internal

As built (kn-core #184). The receiver's, the vault's and the C1/C3/C4 database tests share one module,
`kn_core::authz_it::webhooks`, because each needs a database, core's settings and the vault.

| Rule | Test | Where |
|---|---|---|
| C8 | `core_flows::webhooks::signature::tests::standard_webhooks_vectors` (the specification's published vectors), `…::compares_in_constant_time`, `…::ignores_other_versions`, `…::refuses_malformed_headers` (a repeated or comma-joined header, an id outside its grammar, a timestamp with a sign, leading `+`, 13 digits or past `i64`, a `v1` entry that is not 32 bytes, 17 entries) | kn-core |
| C8 | `kn_core::authz_it::webhooks::nothing_is_written_before_authentication`, `…::an_unknown_name_reads_no_database`, `…::the_registry_changes_only_on_config_changed`, `…::verifications_over_the_cap_answer_503_before_any_lookup`, `…::a_path_that_does_not_decode_is_the_same_401` | kn-core |
| C5 | `core_vault::capabilities::tests::flows_webhook_verifies_only_with_the_flows_own_bound_secret`, `…::the_key_never_leaves_the_vault` (no public function returns it); `kn_core::authz_it::webhooks::a_refused_verification_leaves_last_used_and_the_audit_unchanged` (the counter is a global meter, so the test does not read it); `kn_core::authz_it::webhooks::concurrent_first_reads_share_one_read_window` | kn-core |
| C4 | `kn_core::authz_it::webhooks::setting_a_webhook_secret_needs_to_cover_the_flows_run_as`, `…::changing_its_flow_needs_to_cover_the_new_flows_run_as`, `…::activating_a_webhook_flow_needs_the_secret_setter_to_cover_run_as`, `…::a_registry_behind_a_rebound_secret_starts_nothing` | kn-core |
| C1 | `kn_core::authz_it::webhooks::a_pat_changing_a_trigger_to_or_from_webhook_needs_consent` | kn-core |
| C2 | `core_vault::capabilities::tests::webhook_keys_decode_to_24_to_64_bytes`, `kn_core::authz_it::webhooks::a_signing_secret_decodes_to_24_to_64_bytes` | kn-core |
| C3 | `kn_core::authz_it::webhooks::a_credential_under_an_active_webhook_flow_keeps_its_secret_and_flow` (clear and rebind; deactivation is black-box), `…::a_webhook_flow_needs_an_active_secret_bound_to_it` | kn-core |
| C7 | `core_flows::webhooks::tests::a_compressed_body_is_415`, `…::the_cap_is_the_smaller_of_the_setting_and_the_state_room`; `kn_core::webhooks::tests::the_layers_413_on_a_hook_path_is_the_receivers` | kn-core |
| C9, D5 | `kn_core::authz_it::webhooks::an_inactive_run_as_answers_503_and_starts_nothing`, `…::a_full_queue_answers_503_and_writes_nothing`; `core_flows::webhooks::tests::a_body_that_is_not_i_json_is_400` | kn-core |
| C10 | `kn_core::authz_it::webhooks::concurrent_deliveries_of_one_id_start_one_run`, `…::a_retry_does_not_copy_trigger_delivery` | kn-core |
| C11 | `kn_core::authz_it::webhooks::answers_are_identical_per_status` (status, headers but `Date` and `X-Request-Id`, body); `kn_core::webhooks::tests::problem_documents_hold_only_type_title_and_status`, `…::outcomes_are_the_counters_labels` | kn-core |
| C13 | `kn_core::authz_it::webhooks::no_span_or_log_holds_the_body_signature_or_key` (its last step is the once-a-minute `secret_unavailable` warning) | kn-core |
| C6 | the route-table snapshot (`flows.webhook`: `public`, `POST`, 1048576); `kn_core::edge::tests::declared_routes_pass_the_validator`; `core_model::ui_routes::tests::hooks_is_a_reserved_segment` | kn-core |
| C12 | `kn_core::authz_it::webhooks::a_verified_delivery_starts_one_run_as_the_run_as_user` | kn-core |
| C14 | `core_flows::webhooks::tests::webhook_url_is_null_without_a_public_base_url`, `kn_core::authz_it::webhooks::a_webhook_flow_answers_its_url` | kn-core |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `trigger-types` entry `webhook` (C1); `credential-types` entry `webhook-secret` (C2).
- `schemas/flows/flow-run-trigger.v1.schema.json` (as built; the spec first named a
  `schemas/resources/flow-runs.v1.schema.json` that does not exist): `trigger` for `webhook` (`{type, webhookId, sentAt,
  receivedAt}`), `triggerDelivery`; `flows`: the computed `webhookUrl` (C14), `trigger`'s
  conditional `x-kn-access` (C1).
- Core's package `routes`: `flows.webhook` (C6); spec p1/11's reserved first segments gain `hooks`.
- `openapi`: `POST /{slug}/hooks/{flow}` (not JSON:API: the three Standard Webhooks headers, a JSON
  object body, answers `202`, `400`, `401` with `WWW-Authenticate: StandardWebhooks`, `413`, `415`,
  `503` with `Retry-After`, as C11); `GET /api/flows/{id}/webhook-url` removed.
- `errors.yaml` constraints: `webhookSecretUnavailable`; `runAsNotPermitted` gains the pointers of C4.
- Settings (core's package, platform and tier, tenant lowered only): `flows.webhook.max-body-bytes`
  (1024–1048576, default 131072), `flows.webhook.tolerance-seconds` (30–600, default 300),
  `flows.webhook.max-concurrent-verifications` (1–256, default 16), `flows.webhook.max-queued-runs`
  (1–100000, default 1000).
- Spec p3/05 C13 (amended in this PR): a capability may be verify-only, taking the material to check
  and returning `Verified` or `Refused`, never the secret; `flows.webhook` joins the list as one.

## 8. Docs to update

kn-core `CLAUDE.md` (the receiver and the `flows.webhook` capability are security paths),
`docs/flows.md` (webhook flows: making and giving the secret, signing, rotation led by the sender,
the answers and their limits), `docs/runbooks/flows.md` (deliveries refused: the counter's
outcomes, the `secret_unavailable` warning); kn-dev `CLAUDE.md` rule 10 (the same two security
paths); `specs/p3/05-credentials-vault.md` C13 (the verify-only kind); `inventory/features.yaml`
`core.flows.webhook-triggers` (`planned: slice p3/14`); this status line.

## 9. Review

The reviewer bot read this spec on 2026-11-09 (2 blockers, 3 major, 6 minor). Every finding was
accepted; the table says where each landed.

| Finding | Disposition |
|---|---|
| B1 a forged delivery opens the secret and writes (`lastUsedAt`, audit, counter) | C5: verify-only capability, the key never leaves `core-vault`, only `Verified` writes; C8 (c): a registry fed by `ConfigChanged`, so an unknown name reads nothing; C8 (b): the tenant's verifications in flight are capped; §7 amends p3/05 C13; internal tests under C5 and C8 |
| B2 whoever sets the secret acts as the run-as user; a PAT can expose a flow | C4 (both directions of the coverage check, with `secretUpdatedBy`); C1 (`trigger` is `x-kn-access` when either side is `webhook`); internal tests under C4 and C1 |
| M1 accepted deliveries are unbounded | C9 `flows.webhook.max-queued-runs` (default 1000, `503`, nothing written); D3 reworded as bounds |
| M2 header grammar gaps (duplicates, timestamp, short tags, list length) | C8 (a) and (d): one field each, id and timestamp grammars, checked arithmetic, 32-byte `v1` values compared in full, at most 16 entries; C10: the id stored is the id verified; `refuses_malformed_headers` lists each case |
| M3 a credential can break under an active flow | C3: `409 IN_USE` for deactivate, clear and rebind while an active flow names it; C13: `secret_unavailable` outcome and a rate-limited `warn` |
| m1 encoding, I-JSON, size against the state cap, C6 wording | C7: `Content-Encoding` is `415`, no decompression, the cap is the smaller of the setting and the state room (default lowered to 131072), reworded "of the request alone"; C9: I-JSON object; black-box case at the cap |
| m2 rotation overlap; `flow` grammar | D7 and C2: rotation is led by the sender (both signatures), documented; `flow` takes the flow-name grammar |
| m3 timing differences; `WWW-Authenticate`; the tenant in answers | D1 states the timing difference as accepted; C11: one fixed challenge, equality over status, headers and body, the claim limited to the receiver's content, the edge's `404` named |
| m4 CORS behaviour, the `hooks` segment, the tenant source, query in spans | C6: the edge's CORS behaviour stated, `hooks` reserved after a slug, tenant from `tid` only; C13: the claim limited to the receiver's own spans, which read no query |
| m5 retry copies `triggerDelivery`; `chainDepth`; blank base URL; `Retry-After`; C10 contradiction; C13 departure | C10, C9, C14, D5, C11 and C5 respectively |
| m6 missing tests | black-box: a replaced secret, timestamps just past the tolerance both ways, a body at the cap, `WWW-Authenticate`; internal: the rows above. The inactive run-as `503` stays internal: deactivating a shared stack user in the suite would disturb parallel cases |

## 10. Build notes

Design calls the build made where the spec left a question open, and the security review's fixes
(kn-core #184, reviewed before merge under the Phase 3 exception).

- **B1. Conditional access.** `trigger`'s `x-kn-access` is `{when: {pointer: "/type", in:
  ["webhook"]}}` (kn-protocol #168, `config-type-schema.v1`): a PAT needs consent for a change whose
  old or new value matches. Other attributes' `Always(true)` access is unchanged.
- **B2. No x-kn-access on `active`.** Activating a webhook flow exposes it, but the activation already
  passes C4's coverage check of the secret's setter (`FlowSecret`) and needs write access to
  `flows`; C1 lists `trigger` only. A PAT may activate a flow whose secret a covering user set.
- **B3. The secret's reference.** The trigger config's `secret` is an `x-kn-ref` to `credentials`
  by `name` (credentials' natural key), as p3/09's `event` reference is to `event-types`; since
  p3/09 the generic reference guard follows trigger config references. C3's `IN_USE` and the
  `webhook-secret` type and flow binding stay explicit hooks in `kn_core::vault::webhook`.
- **B4. Order after authentication.** The replay check (C10) runs before `inputSchema`, the run-as
  check and the queue bound, so a redelivery answers `202` even when the flow has since changed.
- **B5. The queue bound is not a reservation.** Up to `flows.webhook.max-concurrent-verifications`
  deliveries may pass it at once, so the queue may exceed `max-queued-runs` by that many.
- **B6. The verification cap is per replica.** C8 (b)'s cap is held in each process; N replicas
  admit N times the setting. The setting's description, kn-core `docs/flows.md` and
  `docs/runbooks/flows.md` say so. The slot is taken before the body is read, so a slow upload
  holds one; a streamed body without `Content-Length` over the cap is therefore refused at C8's
  checks (`401` or `503`) before its `413`. A declared `Content-Length` over the cap is still `413`
  first (C7).
- **B7. The tenant.** The receiver's tenant is the edge assertion's `tid` alone
  (`Authenticator::asserted_tenant`); an unknown or unroutable tenant is the same `401`. The route is
  the wildcard `/{slug}/hooks/{*flow}`, so every sub-path, and a path that does not decode, gets
  the receiver's `401`, not the API's `404` or a plain-text `400`.
- **B8. The verifying credential is rechecked.** The receiver verifies with the credential its
  registry names. The run starts only while the flow's row, read `FOR SHARE` in the run's
  `TenantTx`, still names that credential and is an active webhook flow; otherwise `401`. A pod
  whose registry is behind a rebound secret cannot start a run as a run-as user the new secret's
  setter was checked against (C4).
- **B9. C4 under concurrency.** The coverage checks lock the rows they read (`FOR SHARE`: the bound
  flow, the credential and its secret row), so a secret change and a run-as change at once cannot
  each pass against the other's old row. A deadlock between them answers `503 DATABASE_BUSY`.
  A missing `secretUpdatedBy` never covers.
- **B10. The read window.** A verified read coalesces in spec p3/15's tenant `credential_read_window`
  (migration 0059) with the principal `system`; p3/15's background task `vault tenant read windows`
  closes a window past its deadline, or the next read does. The window opens by upsert, so concurrent
  first verifications share one window (a fix that covers `config.git` too).
- **B11. Key handling.** Signature parsing and the HMAC are pure code in
  `core_flows::webhooks::signature`, which borrows the key. The key is opened by
  `FieldKeys::vault_open_zeroizing` into a `Secret<Zeroizing<Vec<u8>>>` owned by `core-vault` and
  zeroized on drop; the `webhook-secret` key's 24–64 byte decode is checked on save (`format` at
  `/secret/key`) and again at verification.
- **B12. The counter.** `kn.flow.webhook.deliveries`, exported as
  `kn_flow_webhook_deliveries_total{outcome}`. A webhook run's `chainDepth` is 0 (spec p3/09 C10: a
  delivery no run caused starts a chain).
- **B13. `trigger_delivery`.** Migration `0060_flow_webhooks.sql` adds `flow_run.trigger_delivery`
  with a partial unique index on `(tenant_id, flow_id, trigger_delivery)`; its length is a
  `char_length` check, since PostgreSQL bounds a regex quantifier at 255.
- **B14. A third run writer.** Spec p3/06 C2 scan-pins every writer of `flow-runs`' actor columns
  (`core_authz::run_identity::actor_columns_are_written_only_by_the_engine`). A delivery's run is
  one: `core-flow-runs/src/webhook.rs` builds its `NewRun` with the flow's `runAs`, read under the
  flow row's lock after the C4 recheck, and the scan lists it beside the engine, the job and an
  event's run.
