# P5.12 — Tenant mail relay

> **Status:** ✅ Built (2026-11-17: kelta-io/kn-dev#625 and #627, both merged. The first PR, #625, has the contracts,
> kn-egress, the `notify.relay` capability, delivery and the login test in kn-notify, and the relay
> stand-in; the second, #627, has the page rows (Annex B) and the block `kn.email-test-send`). Spec reviewed (Craig, 2026-11-14: "i will accept your recommendations"; drafted
> 2026-11-14). Q1 and Q2 are decided as recommended (§5 → Decisions). Not in the README's list of security slices, but its
> code PRs touch security paths, so the reviewer bot reads this spec first and each code PR names
> the paths it touches: kn-notify's SMTP authentication (rule 10), kn-core's vault capabilities
> (`crates/core-vault/`, `crates/kn-core/src/vault/`: the new capability `notify.relay`, C7) and
> kn-sdk-rust `crates/kn-egress` (its new TCP connector, C6). Builds wait for the Phase 4 gate
> (README → Order and waves, wave 1). Reviewer bot: requested on kelta-io/kn-dev#568.
> **Repos:** kn-notify (the settings, delivery through the tenant relay, the tenant-scope
> `smtp-login` test, the template, the page rows), kn-core (the `notify.relay` capability, the
> tenant-scope credential test call, the block's descriptor), kn-sdk-rust (`kn-egress` TCP
> connector), kn-shell (the block `kn.email-test-send`), kn-protocol (schemas, the email log's
> `relay`, the delivery codes), kn-dev (the relay stand-in in the Phase 5 test overlays,
> `acceptance/platform-modules/`) · **Extractor session:** the p5/12 extractor session,
> 2026-11-14 · **Implementer session:** the p5/12 implementer session, 2026-11-16
> **Reference:** `kelta-io/kelta` at `2a24658`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `UI/` = `kelta-ui/app/src/`. `TESC` =
`W/controller/TenantEmailSettingsController.java`, `DES` =
`W/service/email/DefaultEmailService.java`, `ESP` = `UI/pages/EmailSettingsPage/EmailSettingsPage.tsx`.
Kelta Next's earlier specs are the other source: p2/07 (kn-notify, its settings, delivery and
codes), p3/05 (the vault: `credentials`, `smtp-login`, read capabilities, `kn-egress`, credential
tests), p4/07 (kn-notify on module v2: native calls, the credential test as a native call, the
internal token after C26), p2/41 and p4/08 (seeded setup views, module UI rows), p2/29 (the view
runtime). Their terms are used as defined there. The README's design call 10 binds this slice: a
tenant relay is a setting and a credential, not a `providers` catalog.

## 1. Scope

Inventory row: `notify.tenant-email-settings`. Carried from earlier phases (README → Carried):
the tenant relay (spec p2/07 §4), the tenant `smtp` credential (spec p3/05 §4), and the
per-template credential, which is dropped (design call 10).

Today a tenant admin can point the tenant's mail at the tenant's own SMTP relay, with its own
login and From address, and send a test email. Three of 31 tenants do, all through Amazon SES's
SMTP interface on port 587 with STARTTLS (read from today's database, 2026-11-14). No tenant sets
a From address without a relay, and none uses the legacy JSON settings. This slice does the same
job in Kelta Next:

- **The relay is tenant settings.** `notify.relay.host`, `.port`, `.tls`, `.credential` and
  `.from-address` are kn-notify setting definitions at tenant scope (C1). A tenant with
  `notify.relay.host` set sends all its mail through its relay; a tenant without one sends through
  the platform relay of spec p2/07, as today (C3).
- **The login is a vault credential.** `smtp-login` (spec p3/05) gains the tenant scope, so a
  tenant keeps its relay login as a `credentials` item with a write-only password (C2).
  `notify.relay.credential` names it, and core opens it for kn-notify through a new read
  capability, `notify.relay`, which checks that the credential's host is the relay's (C7).
- **The destination is guarded.** The relay host is tenant-chosen, so kn-notify reaches it only
  through `kn-egress`'s address checks, on a port the operator allows, over verified TLS (C5, C6).
- **Two tests.** The credential test of spec p3/05 tests the login against the tenant's relay
  (C11). A test send mails a seeded template to an address the admin names, and the email log
  shows which relay delivered it (C9, C12).
- **The page is a seeded view** of kn-notify's package, with a new block for the test send (C13,
  C14).

It moves no gate suite. Its black-box cases are the new suite `acceptance/platform-modules/`
(README → Definition of done), which slice 23 adds to `acceptance/gate/p5.yaml`.

### Terms

| Term | Meaning |
|---|---|
| platform relay | The relay of `notify.smtp.*` (spec p2/07), with `notify.from.address`. |
| tenant relay | The relay of a tenant's `notify.relay.*` values. A tenant has one when its effective `notify.relay.host` is not `null`. |
| relay in effect | For one delivery attempt: the tenant relay when the tenant has one, else the platform relay (C3). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant admin sets the tenant's own SMTP relay: host, port, STARTTLS or not, username and password, and the From address and name its mail is sent from. | `TESC:105-170`; `ESP:155-240` |
| R2 | The relay password is write-only. No read returns it, and a save without a password keeps the stored one. | `TESC:85-97`, `:140-150` |
| R3 | A tenant without its own relay sends through the platform relay. | `DES:403-408`, `:430-432` |
| R4 | A tenant with its own relay sends every mail through it: API sends, invites and resets, flow mail. | `DES:140-145` (every queue path resolves the tenant's settings) |
| R5 | An admin sends a test email to an address they name, and it is recorded in the email log. | `TESC:176-189` |
| R6 | Clearing the relay returns the tenant to the platform relay. | `TESC:116-125` |
| R7 | Only an authorized admin reads or changes the relay. | `TESC:47`, `:79`, `:115`, `:178` (`MANAGE_TENANTS`) |
| R8 | STARTTLS is the default transport. | `TESC:205` |
| R9 | One tenant's relay never carries another tenant's mail. | `DES:143` (resolved per tenant id) |

## 3. Deliberate changes

### Settings and the credential

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The relay is five tenant settings** in kn-notify's package (Annex A), read and written through the settings API (`/api/admin/setting-values`, `/api/admin/settings/{key}`; spec p2/40), in the tenant's tree, plan and apply like every setting, and listed by `kn.settings` (C13). Each is tenant scope only, exposure `admin`, `writePermission` `MANAGE_EMAIL_RELAY` (C15) and a guard setting (`guard: true`, spec p2/31 R49: a PAT cannot repoint the relay; spec p3/05 C11 did the same for `notify.smtp.*`). `notify.relay.tls` is `starttls` or `tls`: there is no `none` (C4). `notify.relay.credential` references a tenant credential with spec p3/05 C12's `x-kn-ref` (`type: credentials`, `by: key`, `scope: tenant`, `onDelete: restrict`, `credentialTypes: ["smtp-login"]`): a missing credential or one of another type is `400 reference`, and deleting the named credential is `409 IN_USE`. One platform setting bounds them: `notify.relay.allowed-ports` (C5). The `PUT /api/admin/tenant/email-settings` route goes. | yes | Rule 1; README design call 10. Settings already have scopes, guard, history, the tree and the generated editor; one relay per tenant is a setting, not a config type with one row |
| C2 | **The login is a tenant `credentials` item of type `smtp-login`.** The type's `scopes` become `["tenant", "platform"]`; its schemas, binding (`host`, spec p3/05 C7) and write-only password stay. So everything spec p3/05 gives a tenant credential holds: `MANAGE_CREDENTIALS` to write, `VIEW_CREDENTIALS` to read the name, host and username, the secret never answered, PAT consent to set it (C10 there), audit and rotation. The tenant names its credential; today's fixed name `tenant-smtp` goes. | yes | Spec p3/05 §4 deferred the tenant `smtp` type here. One type for one job: a separate tenant type would duplicate `smtp-login`'s schemas and test |

### Delivery

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C3 | **The relay in effect is chosen per delivery attempt** from the tenant's resolved settings (spec p2/07 → Delivery, step 2). With a tenant relay, the attempt goes through it or fails with its code; it never falls back to the platform relay. Without one, spec p2/07's delivery holds unchanged. A change of `notify.relay.*` holds from the next attempt, so a retry after a fix goes through the fixed relay. Every message of the tenant takes the same path: the API's sends, the `kn-notify.send` port (kn-identity's invites and resets, module mail) and the `kn-notify.email` flow action. | yes | R3, R4, R9. Today a tenant whose credential is missing silently falls back to the platform relay (`DES:421-424`): its mail then leaves from the platform with the tenant's From, which fails the recipient's SPF and DMARC checks, and nobody sees why |
| C4 | **A tenant relay is always TLS.** `starttls` is required STARTTLS (a relay that does not offer it fails `TLS_FAILED`); `tls` is TLS from connect. The certificate is verified against `notify.relay.host` with the webpki roots plus `KN_TLS_EXTRA_CA_FILE` (spec p3/05 C14), and no setting skips verification. | yes | A tenant relay is on the internet and carries a password. Today `useStartTls: false` sends the login in the clear (`TESC:205`); all three relays in use are STARTTLS |
| C5 | **The destination is guarded.** `notify.relay.port` must be in the platform setting `notify.relay.allowed-ports` (default `[465, 587, 2525]`), else the attempt fails `DESTINATION_BLOCKED` before any connection. The host is resolved and connected through `kn-egress`'s TCP connector (C6), so `net.egress.denied-cidrs` and `net.egress.allowed-hosts` apply as to every tenant-chosen destination (spec p3/05 C18). A refusal is `DESTINATION_BLOCKED`, permanent. The platform relay keeps its direct connection: it is operator-chosen (spec p3/05 C18's last sentence). | yes | Today a tenant admin can make the worker open SMTP to any host and port, private addresses included (`TESC:105-170`, `DES:403-450`): an SSRF and a port scanner |
| C6 | **`kn-egress` gains a TCP connector** (kn-sdk-rust, a security path): `connect_tcp(host, port, allowed_ports, deadline)` resolves once, checks every address as spec p3/05 C18 does (CIDRs, embedded IPv4, the exact `host:port` allowlist), connects only to a checked address, ignores proxy variables, and answers a `TcpStream` or `DESTINATION_BLOCKED`. TLS stays the caller's (kn-notify's SMTP client upgrades the stream), so the connector holds no SMTP. | no | One guard for every tenant-chosen destination (spec p3/05 C18). The HTTP client already does these checks; SMTP needs the same ones on a raw stream |
| C7 | **`notify.relay`, a read capability** (spec p3/05 C13; kn-core `crates/core-vault/` and `crates/kn-core/src/vault/`, a security path). kn-notify calls `POST /internal/vault/capabilities/notify.relay/reads` (core's internal listener, `KN_INTERNAL_TOKEN`, `notify.core-call.timeout-ms`) with `{"tenantId": "<uuid>"}` and nothing else. In one `TenantTx` of that tenant, core: (1) refuses a tenant that is not `ACTIVE`; (2) reads the tenant's effective `notify.relay.host` and `notify.relay.credential`, and refuses when either is `null`; (3) opens the credential that setting names, only if it exists, is active, has a secret and is of type `smtp-login`; (4) checks its normalized `host` equals the normalized `notify.relay.host`. Refusals are spec p3/05's `CREDENTIAL_UNAVAILABLE` (1–3) and `CREDENTIAL_BINDING_MISMATCH` (4). The answer carries `username` and the password as spec p3/05 C14's does (`Cache-Control: no-store`, the unlogged-body tag, `Secret<T>` on both sides). It sets `lastUsedAt`, counts `kn_vault_reads_total{capability="notify.relay",outcome}` and audits `vault-credential.read` in the tenant, with `capability: notify.relay` and consumer `kn-notify`, through spec p3/05 C19's coalescing window. The caller never names a credential (spec p3/05 C13). kn-notify reads it once per attempt and keeps the secret only for that attempt. | no (audit entries) | Rule 5. A tenant credential is opened only for the relay the tenant's own setting names, so an admin who can change the host but not the secret cannot send the password elsewhere (spec p3/05 C7) |
| C8 | **The tenant relay attempt, in order** (spec p2/07 → Delivery, steps 2–3, for a tenant relay): (1) a recipient under `.invalid` is `RESERVED_RECIPIENT`; (2) `notify.relay.from-address` `null` is `RELAY_NOT_CONFIGURED`; (3) a port outside `notify.relay.allowed-ports` is `DESTINATION_BLOCKED`; (4) when `notify.relay.credential` is set, C7's read (a refusal is permanent with its code; a core timeout, `5xx` or malformed answer is transient `CREDENTIAL_UNAVAILABLE`, as spec p3/05 B10); (5) connect through C6 (`DESTINATION_BLOCKED` permanent; a DNS or connection failure transient `CONNECTION_FAILED`) within `notify.smtp.timeout-ms`; (6) TLS per C4 (`TLS_FAILED`); (7) with a credential, AUTH PLAIN or LOGIN as the relay offers: a `535` reply, or a relay that offers neither, is the new code `RELAY_AUTH_REJECTED`, permanent; (8) send with spec p2/07's headers, `From` and envelope sender `notify.relay.from-address`, the display name `notify.from.name` (the tenant's value, else the platform's), `Message-ID` on the From address's domain. The outcome rules of spec p2/07 step 4 apply. Without a credential, no AUTH is sent. `last_error` keeps spec p2/07's rule: a code and static text, never a reply, host, address or secret. | yes (codes) | One ordered list, so each misconfiguration has one code the admin can act on. `RELAY_AUTH_REJECTED` tells a wrong password apart from a refused message (`RELAY_REJECTED`) |
| C9 | **The email log names the relay.** `email-messages` gains the attribute `relay` (`platform` \| `tenant`, the relay of the last attempt; `null` before the first) and `filter[relay]`; `kn_notify_deliveries_total` gains the label `relay`. No host is stored or served. | yes | R5: the admin sees which relay carried the test send. Today the log stores the relay's host (`DES:349`) |
| C10 | **From addresses.** `notify.relay.from-address` is used only with the tenant relay; with the platform relay, the From address is always `notify.from.address`. A tenant's `notify.from.name` applies to both, as in spec p2/07. | yes | A tenant domain sent from the platform relay fails SPF and DMARC; no tenant sets a From address without its relay today |

### Tests, the page, permissions

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **The `smtp-login` test of a tenant credential** (spec p3/05 C15–C17; amended by spec p4/07 C23) is a tenant-scope native call of kn-notify's `POST /credential-tests/smtp-login`, as spec p4/07 C15 makes a tenant call (the platform-scope call stays for platform credentials). kn-notify reads the tenant's effective `notify.relay.port` and `notify.relay.tls` (their defaults when unset: the test does not need `notify.relay.host`), applies C5's port check, connects to the credential's `host` through C6 within `vault.test.timeout-ms`, then TLS per C4, EHLO, AUTH, NOOP, QUIT (spec p3/05 B11). Codes are spec p3/05 C16's: `DESTINATION_BLOCKED` for C5 and C6, `REJECTED` for `535`, `TLS_FAILED`, `TIMEOUT`, `UNREACHABLE`, `UNEXPECTED_ANSWER`. The budget and PAT rules of spec p3/05 C10 and C15 hold. A platform credential's test is unchanged. | yes | R1: an admin checks the login before mail depends on it. Today's SMTP test reaches any host and port (spec p3/05 C18) |
| C12 | **The test send is an ordinary send of a seeded template.** kn-notify's package adds the `message-templates` row `notify.relay_test` (locale `en`, no variables: subject "Test message from {{ tenant.name }}", a short HTML and text body saying the tenant's mail settings delivered it). The admin sends it with `POST /api/notify/email-messages` (`SEND_EMAIL`, spec p2/07), which counts against `notify.api.max-sends-per-hour` like any send; the message's `relay` (C9) shows which relay carried it. The tenant may edit the template like any packaged row. `POST /api/admin/tenant/email-settings/test` goes. | yes | R5. Today the test mail's subject and body are hard-coded (`TESC:183-185`); a template is data, and an ordinary send exercises the real path |
| C13 | **The page is a seeded setup view of kn-notify's package** (Annex B), as spec p4/08 C13 lays out a module's UI rows: the `ui-routes` row `kn-notify.email-relay` (area `setup`, path `/m/kn-notify/email-relay`, `setupCategory` `administration`, permissions `MANAGE_EMAIL_RELAY` and `VIEW_SETUP`), the `ui-views` row of the same name, and its copy as `ui-messages` rows under `module.kn-notify.email-relay.`. The view holds `kn.page-header`; `kn.settings` with `category: "email"`; a `kn.section` for the login, whose `kn.action-button` opens `core.credentials` (the vault's page, where the admin creates the `smtp-login` credential and runs its test, spec p3/05 C21); and `kn.email-test-send` (C14). The relay settings and `notify.from.name` move to the category `email`. | yes | Admin UI is metadata (spec p2/41). Today's page is hand-written (`ESP`) and has no setup-hub entry (the inventory row's finding) |
| C14 | **The block `kn.email-test-send`** (kn-shell's setup bundle; its descriptor in kn-core's `components.json`, so kn-shell's catalog stays byte-equal, `distribution.py check`). Props: `templateKey` (default `notify.relay_test`). It shows a field labelled "Recipient" (default the caller's email from `/api/me`) and a Send button. Send posts C12's request, then reads `GET /api/notify/email-messages/{id}` once a second until `SENT` or `FAILED`, at most 30 s, and shows the status, the `relay` and the code that starts `lastError` in a `role="status"` live region. It shows no rendered content. Without `SEND_EMAIL` the button is hidden; without `VIEW_EMAIL_LOG` it shows "queued" and stops. The server's checks are the authority (spec p2/41 R5). | yes | R5. The view runtime has no adapter for a send (spec p2/29: only `flow` is registered), and a polled result is the job: the admin needs to know whether it was delivered. One bounded block is simpler than a general `service` adapter that any view could use to send mail |
| C15 | **A permission `MANAGE_EMAIL_RELAY`** ("Manage the email relay": "Point this workspace's mail at its own SMTP relay."), setup-grade, in kn-notify's `permissions` and granted to System Administrator (`profile-system-permissions`). It is the relay settings' `writePermission` (C1) and the page's route permission (C13). The login also needs `MANAGE_CREDENTIALS` (C2) and the test send `SEND_EMAIL`. | yes | R7. Today the page needs `MANAGE_TENANTS`, the platform admin's permission; in Kelta Next a tenant's admin configures the tenant's relay (Q1) |
| C16 | **Audit and events.** A relay setting change is a setting write, audited and broadcast as every setting write is (spec p1/04, p2/11; rule 3), and kn-notify reads the values through its settings client, refreshed by `ConfigChanged`. The credential's writes and tests are audited by spec p3/05 C19, its reads by C7. No secret is cached between attempts (spec p3/05 C20). | yes (audit log) | Rule 3, rule 5 |
| C17 | **Migration** (Phase 7, `kn-migrate-from-kelta`): a tenant's `email_smtp_credential_id` row becomes an `smtp-login` credential (the secret's `username` becomes the property, spec p3/05 C23; the metadata `host` the binding), the tenant values `notify.relay.host` and `.port` from the metadata, `.tls` `starttls` when `useStartTls` is true, `tls` when it is false on port 465, and refused for review otherwise, `.credential` the new name, and `.from-address` from `email_from_address`, else the metadata's `fromAddress`; `email_from_name` becomes the tenant's `notify.from.name`. | no (data) | Rule 2: data migration imports data. All three tenants in use map with `starttls` on 587 |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| `GET` and `PUT /api/admin/tenant/email-settings`, `POST …/test` | the settings API (C1), the vault (C2) and an ordinary send (C12) | `TESC` |
| The fixed credential name `tenant-smtp` | the tenant names its credential; the setting references it (C1, C2) | `TESC:51` |
| A plaintext relay (`useStartTls: false` without implicit TLS) | C4: a tenant relay always uses TLS | `TESC:205`; 0 tenants |
| A From address without the tenant's relay | C10 | `DES:426-445`; 0 tenants |
| The legacy `tenant.settings.email` JSON | unused | `DES:426-429`; 0 tenants |
| Falling back to the platform relay when the tenant's credential is missing | a reference bug (C3) | `DES:421-424` |
| `autoInviteOnCreate` on this page | it is `identity.auto-invite-on-create` (spec p2/17 R7) on the settings page; it is not a mail relay setting | `TESC:84`, `:121`; 0 tenants turn it off |
| A `providers` catalog (SMTP and SES entries) | README design call 10: SES is reached through its SMTP interface; the catalog waits for a second kind | inventory `why`; 3 of 3 relays are SES SMTP |
| A credential per template | dropped (README design call 10): the relay is per tenant | spec p2/07 §4 |
| The relay host on each log row | C9 | `DES:349`, `:360` |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

- **Q1. Who sets a tenant's relay?** Today only a platform admin can (`MANAGE_TENANTS`), so the
  three relays in use were set up for their tenants. This spec lets the tenant's own admin do it,
  with the new `MANAGE_EMAIL_RELAY` granted to System Administrator (C15). The alternative keeps
  it platform-only: the settings' `writePermission` stays a platform permission and the page is
  shown to the platform admin only. **Recommendation: the tenant's admin.** The relay, its login
  and its domain are the tenant's. C4–C8 keep a tenant from reaching a private address, sending a
  password in the clear or to another host. A tenant that should not choose can be left without
  the permission: it is a grant, not code.
- **Q2. May a tenant use any public relay, or only hosts the operator lists?** This spec allows any
  public host on an allowed port (C5). A platform list of relay hosts (for example only SES's
  `email-smtp.*.amazonaws.com`) would be a second allowlist for operators to keep.
  **Recommendation: any public host on an allowed port**, with the port list as the operator's
  knob. The egress guard already blocks private addresses, and a tenant's own relay authenticates
  the tenant's own mail.

### Decisions

Craig, 2026-11-14: "i will accept your recommendations".

- **Q1. The tenant's own admin sets the tenant's relay**, through `MANAGE_EMAIL_RELAY` granted to
  System Administrator (C15).
- **Q2. A tenant may use any public relay host** on a port in `notify.relay.allowed-ports` (C5).
  There is no operator list of relay hosts.

### Design calls (recommended; the reviewer may overturn)

- **D1. Settings, not a config type.** A tenant has at most one relay. Five tenant settings give
  it the scope chain, guard, history, the tree and the generated editor with no new type. A
  config type `mail-relays` with one row per tenant would add a natural key, a "which one is
  active" rule and a page, for one value.
- **D2. Reuse `smtp-login`.** The login is the same shape at both scopes; only its scope and its
  reader differ. Spec p3/05 C1's rule that a type's binding set never changes holds: only `scopes`
  changes.
- **D3. No fallback.** A configured tenant relay that fails, fails visibly (C3). Falling back
  would deliver some mail with the wrong envelope and hide the misconfiguration.
- **D4. The capability trusts the internal token, as `notify.smtp` does.** kn-notify presents
  `KN_INTERNAL_TOKEN` to core for its reads (spec p4/07 C26, D6), and the body names the tenant.
  Any holder of the token (edge, identity, notify) could therefore read a tenant's relay login,
  as it can read the platform relay's today (spec p3/05 D3). The edge never forwards
  `/internal/**`; the capability opens only the credential the tenant's own setting names, bound
  to the tenant's own relay host; and every read is audited in the tenant. When a distribution
  module gets its own database role and outbound credential (spec p4/07 D6), this route checks
  it instead. The reviewer should weigh whether a signed system call is needed now.
- **D5. Per attempt, not per message.** The relay is chosen at each attempt (C3), like the
  credential read (spec p3/05 C14). A message queued before a fix is delivered through the fixed
  relay on its next attempt.
- **D6. The test send uses the send route.** No test route: the real path is tested, the cap
  applies, and the log already records the result. The block (C14) only polls it.
- **D7. One block, not an adapter.** A general `service` adapter in the view runtime (spec p2/29)
  would let any view send mail and needs a registry of operations. The job needs one form and a
  polled status.

### Implementation calls (the implementer, 2026-11-16)

- **D8. The relay read's audit principal is `system`.** The read has no user: kn-notify reads for
  the delivery worker. Its read windows are the tenant's (p3/05 C19) and close with config_git's
  tenant closer, so no second closer runs.
- **D9. The metric label is on the two delivery metrics that exist.** kn-notify has no
  `kn_notify_deliveries_total`; `relay` (`platform`|`tenant`) labels `notify_delivery_seconds` and
  `notify_delivery_failures_total`.
- **D10. The log's `relay` is the last attempt's.** It is written with the attempt's end (the
  `sent` or `failed` update), so a message whose relay changed between attempts shows the one that
  ended it; `null` until an attempt ends (migration `0006`).
- **D11. The port check is exact and comes before the vault.** A port outside
  `notify.relay.allowed-ports` never reads the login (C8 step 3), and the same check runs in the
  tenant login test. kn-egress then checks the address with the same list.
- **D12. An egress client that cannot be built is `TLS_FAILED`.** It fails only when the TLS roots
  cannot load, which is a TLS failure, retried like one; it never connects without the guard.
- **D13. The stand-in is in the all-in-one Phase 5 test overlay only.** `compose/overlays/p5.test.yaml`
  includes `compose/mailpit-relay.yaml`; `kn` already trusts `compose/test-ca-bundle.test-only.pem`,
  which gains the stand-in's CA third. The split stack has no Phase 5 test overlay yet, and there
  `kn-notify` also needs the bundle: slice 23 adds both. The login is committed in
  `compose/mailpit-relay/auth.test-only.txt` (test-only, like the leaf key); `env.sh
  kn-platform-modules` reads it.
- **D14. kn-notify's crate is 2.2.0,** the package version kn-protocol's contracts set; kn-egress's
  connector is additive and needs no SDK version bump in the monorepo.

- **D15. The page's rows as built (Annex B).** The view runtime's `kn.page-header` and
  `kn.section` have no description prop, so the page carries no description text: the route's
  `description` ("This workspace's own SMTP relay, its login and a test send") explains the page
  on the setup hub. `kn.action-button`'s `label` is not bindable (no `x-kn-bindable`), so the
  login button's label is the plain string "Open credentials (SMTP login)", translatable like any
  packaged row; its `route` is `core.credentials`. The route's `title` is the plain string "Email
  relay" (a route title is text, translated through its `label.ui-routes.…` overlay). The test send
  sits in a second `kn.section` titled "Test send". The package changed, so kn-notify is 2.3.0
  (crate and package). The block's copy is the setup bundle's `setup.emailTestSend.*`; its API
  constants are in `mfe/setup/src/api.ts` (B12).

- **D16. A distribution module's `setupGrade` permission is setup-grade.** Spec p2/41's
  setup-grade set was core's embedded catalog only, so `MANAGE_EMAIL_RELAY` and kn-notify's
  `VIEW_EMAIL_LOG` (both `setupGrade: true` in kn-notify's package) could not stand on a setup route:
  a route write and the admin reset (spec p2/41 → Reset) refused `kn-notify.email-relay` with
  `routeSetupPermission`, and the manifest's route filter and view admission did not count them.
  The set is now the system collection registry's (`SystemCollectionRegistry::setup_grade`): every
  `permissions` record marked `setupGrade` in its aggregate package, so core's plus the
  distribution set's modules (spec p4/07 C28). It is still read from the binary and the
  distribution set at startup, never from a tenant row; a tenant-installed module's permissions
  are not in it. Test: kn-core `core_model::registry::tests::setup_grade_holds_core_and_module_permissions`,
  `authz_it::recovery::admin_reset_recreates_every_deleted_setup_row`.

### Contradictions with other specs (amended here)

- Spec p2/07 §1 and §4, and spec p3/05 §4, say a tenant relay is a `providers` entry. README design
  call 10 replaced that: it is settings and an `smtp-login` credential.
- Spec p3/05 C1 lists `smtp-login` as platform-only: it gains the tenant scope (C2). Spec p3/05
  C17's test of `smtp-login` reads `notify.smtp.*` for a platform credential only; a tenant
  credential's reads C11's settings.
- Spec p2/07 → Delivery step 2's checks gain C8's for a tenant relay; its codes gain
  `DESTINATION_BLOCKED` and `RELAY_AUTH_REJECTED`.

## 6. Test map

Black-box cases are in `acceptance/platform-modules/tests/tenant-relay.spec.ts` (API) and
`tenant-relay-ui.spec.ts` (browser), each under `forSlice('p5/12')`. Abbreviated
`tenant-relay.spec.ts › ` below as `TR ›` and `tenant-relay-ui.spec.ts › ` as `UI ›`.

| Rule | Test | Where |
|---|---|---|
| C1 | `TR › the relay settings are tenant settings, guarded, with no plaintext transport` | black-box |
| C1 | `TR › the relay credential must name an smtp-login credential` | black-box |
| C1, C2 | `TR › a credential the relay names cannot be deleted` | black-box |
| R7, C15 | `TR › a member cannot change the relay` | black-box |
| C1 | `TR › a PAT cannot change the relay` | black-box |
| R1, R2, C2 | `TR › a tenant keeps a write-only SMTP login` | black-box |
| R3, C3, C9, C12 | `TR › without a tenant relay a test send goes through the platform relay` | black-box |
| R1, R5, C3, C8, C9, C10, C12 | `TR › with a tenant relay a test send arrives from the tenant's address` | black-box |
| R4, C3 | `TR › a user invite of the tenant goes through its relay` | black-box |
| R9, C3 | `TR › another tenant's mail stays on the platform relay` | black-box |
| C3, C8 | `TR › a wrong password fails RELAY_AUTH_REJECTED and never falls back` | black-box |
| C8 | `TR › a relay without a From address fails RELAY_NOT_CONFIGURED` | black-box |
| C7, C8 | `TR › a login bound to another host fails CREDENTIAL_BINDING_MISMATCH` | black-box |
| C5, C8 | `TR › a port outside the allowed ports fails DESTINATION_BLOCKED` | black-box |
| C5, C6, C8 | `TR › a private address fails DESTINATION_BLOCKED` | black-box |
| R6, C3 | `TR › clearing the relay host returns the tenant to the platform relay` | black-box |
| C11 | `TR › the login test passes against the tenant relay` | black-box |
| C11 | `TR › the login test of a wrong password is REJECTED` | black-box |
| C11 | `TR › the login test of a blocked destination is DESTINATION_BLOCKED` | black-box |
| C13, C15 | `UI › the relay page is on the setup hub and lists the relay settings` | black-box |
| C14 | `UI › the test send shows the relay that delivered it` | black-box |
| C4 | `kn_notify::delivery::it::tenant_relay_requires_starttls`, `::tenant_relay_tls_from_connect`, `::tenant_relay_verifies_the_certificate_against_the_host` | kn-notify integration (a test SMTP server with STARTTLS and AUTH) |
| C3, D5 | `kn_notify::delivery::it::relay_is_chosen_per_attempt`, `::a_tenant_relay_failure_never_uses_the_platform_relay` | kn-notify integration |
| C6 | `kn_egress::tcp::tests::refuses_a_denied_address`, `::refuses_an_embedded_ipv4`, `::allows_an_exact_host_port`, `::connects_only_to_the_checked_address`, `::refuses_a_port_outside_the_list`, `::ignores_proxy_variables` | kn-sdk-rust |
| C7 | `kn_core::authz_it::vault::notify_relay_opens_the_named_tenant_credential`, `::notify_relay_refuses_a_binding_mismatch`, `::notify_relay_refuses_an_inactive_or_suspended_tenant`, `::notify_relay_answer_is_no_store_and_unlogged`, `::notify_relay_reads_are_audited_in_the_tenant`, `::notify_relay_takes_no_credential_name` | kn-core integration |
| C7, C8 | `kn_notify::delivery::it::a_core_timeout_on_the_relay_read_is_transient`, `::a_relay_read_refusal_is_permanent_with_its_code` | kn-notify integration |
| C8 | `kn_notify::delivery::it::no_auth_without_a_credential`, `::relay_offering_no_auth_is_auth_rejected`, `::last_error_holds_no_reply_text` | kn-notify integration |
| C9 | `kn_notify::email_log::tests::email_messages_filter_by_relay`; the `relay` label on `notify_delivery_seconds` and `notify_delivery_failures_total` | kn-notify |
| C11 | `kn_notify::credential_test::it::tenant_scope_reads_the_tenant_port_and_tls`, `kn_core::authz_it::vault::a_tenant_smtp_login_test_is_a_tenant_native_call` | kn-notify, kn-core |
| C14 | kn-shell `email-test-send.test.tsx`: `polls_until_final`, `stops_after_30s`, `hides_send_without_send_email`, `shows_queued_without_view_email_log`, `shows_only_the_code_of_last_error` | kn-shell unit |
| C13 | `core_modules::package::tests::a_distribution_package_seeds_its_setup_view` (the rows pass spec p4/08 C13's checks) | kn-core |
| C16 | `kn_notify::settings::tests::relay_values_follow_config_changed` | kn-notify |
| C17 | `kn-migrate-from-kelta` mapping tests (Phase 7) | kn-migrate-from-kelta |

### The relay stand-in (kn-dev)

The black-box cases need a TLS relay with AUTH that the stack reaches as a public destination
would be reached, and that no other case uses:

- `compose/mailpit-relay.yaml` (`x-kn-phase: 5`): a second Mailpit, pinned by digest (the image
  `distribution.yaml` already pins), named `mailpit-relay`, SMTP on 587 with required STARTTLS and
  an auth file of one test-only login, its API on 8025, published only as
  `127.0.0.1:${KN_DEV_MAILPIT_RELAY_PORT:-8026}` in dev stacks. Its certificate is signed by a new
  test-only CA whose `nameConstraints` permit only `DNS:mailpit-relay`
  (`compose/mailpit-relay/certs/`, a security path as `github-stand-in/certs/` is); the CA joins
  `compose/test-ca-bundle.test-only.pem`. Slice 23's Phase 5 test overlays include it.
- `KN_PHASE=5` makes `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh` add
  `mailpit-relay:587` to `net.egress.allowed-hosts` (its address is private), keeping its entries.
  `fixtures.sh` bootstraps the tenant `gate-relay`, which no other case writes, so a relay left
  set by a failed case never moves another suite's mail. `env.sh kn-platform-modules` gives the
  suite its variables (`acceptance/platform-modules/README.md`).

## 7. Contracts touched

kn-protocol (rule 9, before code):

- `modules/kn-notify/` package: the setting definitions of Annex A (and `notify.from.name`'s
  category `email`); the `permissions` row `MANAGE_EMAIL_RELAY` and its System Administrator grant;
  the `message-templates` row `notify.relay_test`; `credential-types` `smtp-login` with `scopes`
  `["tenant", "platform"]`; the `ui-routes`, `ui-views` and `ui-messages` rows of Annex B.
- `openapi/notify/email-messages.yaml`: the attribute `relay`, `filter[relay]`.
- `openapi/internal/vault.yaml`: `POST /internal/vault/capabilities/notify.relay/reads`
  (`schemas/internal/notify-relay-read.v1`, request `{tenantId}`, answer as `notify.smtp`'s).
- `schemas/modules/credential-test-call.v1`: the tenant scope for a module-owned type's test.
- `errors.yaml`: delivery codes `DESTINATION_BLOCKED` and `RELAY_AUTH_REJECTED`.
- `components.json` (kn-core seed; kn-shell `catalog/components.json`): `kn.email-test-send`.

## 8. Docs to update

kn-notify `CLAUDE.md` (the tenant relay, the delivery order, the security paths: the tenant
relay's connection and its credential read); kn-core `docs/vault.md` (the `notify.relay`
capability) and `CLAUDE.md`'s security paths; kn-sdk-rust `CLAUDE.md` (`kn-egress` TCP); kn-shell
`CLAUDE.md` (the block); kn-dev `CLAUDE.md` rule 10 (the relay stand-in's certs), the Phase 5 test
stack section, `acceptance/platform-modules/README.md`; the inventory row
`notify.tenant-email-settings` (`built:` note); this status line; README row 12.

## Annex A — Settings (kn-notify's package, namespace `notify`, category `email`)

| Key | Type, bounds | Default | Scopes | Exposure | Guard |
|---|---|---|---|---|---|
| `notify.relay.host` | hostname ≤ 253, or `null` | `null` (no tenant relay: the platform relay) | T | admin | yes |
| `notify.relay.port` | integer 1–65535 | 587 | T | admin | yes |
| `notify.relay.tls` | `starttls`, `tls` | `starttls` | T | admin | yes |
| `notify.relay.credential` | the name of a tenant credential, `^[a-z0-9][a-z0-9._-]{0,99}$`, or `null`; C1's `x-kn-ref` | `null` (no AUTH) | T | admin | yes |
| `notify.relay.from-address` | email, or `null` | `null` (a tenant relay fails `RELAY_NOT_CONFIGURED`) | T | admin | yes |
| `notify.relay.allowed-ports` | array of 1–16 distinct integers 1–65535 | `[465, 587, 2525]` | P | platform | yes |

The five tenant settings have `writePermission` `MANAGE_EMAIL_RELAY`. `notify.from.name` (spec
p2/07) moves to the category `email`; its scopes, exposure and permission are unchanged.

## Annex B — The page (kn-notify's package)

| Row | Name | Content |
|---|---|---|
| `ui-routes` | `kn-notify.email-relay` | area and chrome `setup`, path `/m/kn-notify/email-relay`, target the view of the same name, `setupCategory` `administration`, `sortOrder` 60, icon `mail`, permissions `MANAGE_EMAIL_RELAY`, `VIEW_SETUP` (either opens it), title "Email relay", description "This workspace's own SMTP relay, its login and a test send" (D15) |
| `ui-views` | `kn-notify.email-relay` | area `setup`; nodes: `kn.page-header` 1.1.0 (title `$message module.kn-notify.email-relay.title`); `kn.settings` 1.0.0 `{category: "email"}`; `kn.section` 1.1.0 (title `$message …login.title`) holding `kn.action-button` 1.0.0 `{label: "Open credentials (SMTP login)", icon: "key", route: "core.credentials"}`; `kn.section` 1.1.0 (title `$message …test.title`) holding `kn.email-test-send` 1.0.0 `{templateKey: "notify.relay_test"}` |
| `ui-messages` | `module.kn-notify.email-relay.title`, `.login.title`, `.test.title` | English copy, area `setup`: "Email relay", "Relay login", "Test send" |

A read-only admin (`VIEW_SETUP` without `MANAGE_EMAIL_RELAY`) sees the page; `kn.settings` shows
the values without edit controls, and the server refuses a write (spec p4/09 C3's pattern).
