# P9.10 — Custom domains to a node

> **Status:** 🟡 Spec reviewed (2026-12-13). Craig decided §5 Q1–Q4 as recommended ("Accept all
> four", 2026-12-13). The reviewer bot reviewed it at `53954718b` (2 blockers, 12 major, 14 minor,
> 6 nits); every finding is answered (§9). 🔵 Building in #1058: the contracts, the code and the
> unit and DB tests of §6 are in; the black-box run on the `domains` overlay waits for CI.
> **Security slice:** it changes how kn-edge resolves a request's tenant, adds a TLS listener to
> the edge, gives kn-identity new redirect URIs and origins, and keeps private keys in core. All
> are security paths (CLAUDE.md rule 10). §8 lists the existing paths it touches and the new ones.
> **Repos:** kn-core, kn-edge, kn-identity, kn-shell, kn-notify (one setting's scope), kn-sdk-rust
> (`kn-routes`, the assertion), kn-protocol; tests in kn-dev `acceptance/org-tree/` and a compose
> overlay · **Extractor session:** the session that adds this file · **Implementer session:** a
> different session (CLAUDE.md → Spec workflow). It starts when slices 03 and 08 are built: the
> guest rule (R33) needs 03's node binding, and the branding rules (R29, R30) extend 08's.
> **Reference:** `kelta-io/kelta` at `00540fe92cdcefaa7fc14b8271222197dbc1e1c8`, read for the jobs
> only: `TenantDomainController` (add, verify, list, remove), `DomainOwnershipVerifier` (the TXT
> proof), the gateway's `CustomDomainFilter`, the auth server's `AuthDomainResolver`,
> `PlatformRedirectUriValidator` and `PasswordResetService`, and the UI's custom-domain boot
> (`TenantContext.tsx`, `App.tsx:1659-1690`). Today a tenant can record a domain and prove it with a
> TXT record. Nothing issues its certificate or routes its traffic: the provisioner is a logging stub
> (`LoggingCustomDomainProvisioner.java:14-30`), so the job was never delivered end to end. Phase 9
> has no reference for nodes ([`README.md`](README.md)).
> **Extended by** [p9/09](09-customer-identity.md): §1 → The seam: `org-node-email-domains` reuses this slice's proof and job, unique per tenant only; the host node is the discovery node of a sign-in page.

Terms are the README's (→ Terms). "01 R<n>", "02 R<n>", "03 R<n>" and "08 R<n>" are slices 01,
02, 03 and 08's rules ([`01-org-tree-model.md`](01-org-tree-model.md),
[`02-assignments-and-tokens.md`](02-assignments-and-tokens.md),
[`03-data-plane-enforcement.md`](03-data-plane-enforcement.md),
[`08-node-settings-and-branding.md`](08-node-settings-and-branding.md)). This spec adds these terms:

| Term | Meaning |
|---|---|
| **custom host** | A DNS host name a tenant has proven it controls, bound to one node of its tree. It is `ACTIVE` in core and served by the edge. "Domain" in the API means the same thing. |
| **host node** | The node a custom host is bound to: the node a request on that host defaults to. A tenant-level domain is the root's. |
| **platform host** | Any host that is not an active custom host: the public base's host, the issuer's host, and everything else, as today. |
| **proof** | The TXT record `<label>.<host>` holding `kn-domain-verification=<token>`, where the token is that row's own (R9). |
| **holder** | The one domain, and so the one tenant, that the platform table `custom_host` names for a host (R12). Its row is `ACTIVE`. |

## 1. Scope

Inventory rows: `core.tenancy.custom-domains` and `edge.custom-domain-routing`. Both turn green
when this slice is built.

A provider gives a customer the product on the customer's own host, for example
`portal.customer.example`. The customer's users open the app there, the sign-in page wears the
customer's brand without a hint, and a public form on that host files its records at the customer's
node. This slice builds:

- **core:** the `org-node-domains` collection: add, list, move to another node, remove. The DNS
  proof, its periodic re-check and lapse, and the one-holder rule across tenants. ACME certificate
  issuance and renewal, with private keys in the vault. The internal host registry routes that kn-edge
  and kn-identity load. Guests bound at the host node.
- **kn-edge:** a host registry. Resolving a custom host to (tenant, host node), with the slug
  implied. A TLS listener for custom hosts that serves their certificates by SNI and checks SNI
  against `Host`. The `hnid` assertion claim. `GET /ui/shell/host.json`.
- **kn-identity:** the custom hosts as redirect URIs, post-logout URIs and origins of the platform
  SPA. The host node from a validated redirect URI. The host node as a branding node and as the
  preferred assignment.
- **kn-shell:** a custom-host mode, where the workspace is the whole host.
- **kn-notify:** a From address per node, through the tenant's own relay. Slice 08 left this to
  slice 10 (its §5 Q4).

Black-box cases go in `acceptance/org-tree/`, every case tagged `forSlice('p9/10')`. They move no
gate list; Phase 9's gate is slice 14.

### What this slice changes in other slices

- **03 R38, §5 Q2.** A guest reads at the root "until slice 10". From this slice, a guest's request
  on a custom host binds at the host node. A guest on a platform host still binds at the root
  (R33; §5 Q2 here).
- **08 R15.** Slice 08 left a slot for "the host's default node between (b) and (c)". This slice
  fills it: a host node bounds the unsigned hint and stands in for it (R30).
- **08 §4.** A sign-out page branded by node is built here (R29).
- **08 §5 Q4.** The per-node From address is built here (R34; §5 Q3 here).
- **02 §4.** "An authorization parameter that preselects a node (… a custom domain's default
  node)": the host node makes that preselection here (R31). No new authorization parameter is
  needed.
- **p1/10 Q9.** That design call kept TLS out of the edge. This slice changes it for custom hosts
  only: the edge terminates their TLS (C5). The platform's own hosts are unchanged.

### The seam for slice 09 (customer-brought identity)

Slice 09 adds verified **email** domains and home-realm discovery. It builds on two things made
here:

- **The proof mechanism is shared; the collections are not.** `core-tenancy::domains::proof`
  provides the challenge token, the TXT name, the DNS check with its timeouts, and the
  `PENDING → ACTIVE → LAPSED` machine with its re-check and lapse clocks. It is generic over what
  is being proven. Slice 09's `org-node-email-domains` uses it unchanged; this slice's
  `org-node-domains` uses it for hosts.
- **They prove different things.**
  - A host proof (`_kn-challenge.portal.customer.example`) shows control of one host's DNS. It
    says nothing about who receives mail at `customer.example`, and a subdomain is often delegated
    to someone else.
  - An email-domain proof shows control of the mail domain's zone.
  - So neither proof stands in for the other, and the uniqueness rules differ:
    - A host has **one holder platform-wide** (R12), because the edge must route it to one tenant.
    - An email domain needs one node **per tenant** only, because discovery runs inside the
      tenant's own issuer. Two tenants may both verify `customer.example` for mail.
  - The TXT record name is shared (`<label>.<name>`), and TXT records hold many values, so a
    customer can publish both proofs at one name.
- **The host node is a trusted input; the hint is not.**
  - kn-identity keeps the host node on the pending authorization separately from slice 08's
    unsigned `kn_org_node` hint (R29).
  - Slice 09 may let the host node choose the identity provider to offer, since it comes from a
    redirect URI validated against an active host of the tenant.
  - The hint stays looks-only (08 R16).

## 2. Behavior

Phase 9 has no reference for nodes, so "Reference" names where today's Kelta does the job, or the
Kelta Next spec whose job a rule extends. "—" means no reference.

### Domains

`org-node-domains` is a system collection of kn-core: `kind: data`, `treeScope: root` (03 R13),
served at `/api/org-node-domains`. It is not config: no config tree, export, plan, bundle, sandbox
copy or git push carries it, as 01 C4 says of `org-nodes`.

| # | Rule | Reference |
|---|---|---|
| R1 | **The host.** `host` is a DNS host name in ASCII: 2 to 127 labels; each label 1–63 characters of `a-z`, `0-9` and `-`, not starting or ending with `-`; at most 253 characters; the last label alphabetic or an `xn--` A-label. Upper case is folded to lower case, and nothing else is normalized. A trailing dot, `*`, `_`, a space, a port, a scheme, a path, an IP literal (v4 or v6) and any non-ASCII character answer `400` `invalidHost` at `/data/attributes/host`. A label that starts `xn--` must be a valid IDNA 2008 A-label (UTS 46, non-transitional). Any other label with `--` in its third and fourth characters is refused too (IDNA 2008's reserved labels). Both answer `400 invalidHost`. A missing or empty `host` answers `400 required`. A client converts an internationalized name to its A-label, and the API shows it as an A-label (C16). | `TenantDomainController.java:45`, `CustomDomainFilter.java` |
| R2 | **Reserved hosts.** These answer `400` `reservedHost` at `/data/attributes/host`: <ul><li>the host of `platform.public-base-url`, the issuer base's host, the host of `domains.routing-target`, and every host under them;</li><li>every entry of the platform setting `domains.reserved-suffixes`, and every host under one;</li><li>a special-use name and every host under one: `localhost`, `local`, `internal`, `invalid`, `arpa` and `onion` (RFC 6761, 6762, 7686). `test` and `example` stay allowed so test stacks and docs can use them, and no public CA issues for them;</li><li>a host that is itself a public suffix in the Public Suffix List (ICANN and private sections). `co.uk` and `github.io` are refused; `customer.co.uk` is not.</li></ul> The list is the `psl` crate's data, compiled into kn-core and updated with that dependency. `domains.reserved-suffixes` covers an urgent addition without a deploy. R12's claim applies this rule again. R14's re-check lapses an `ACTIVE` row whose host has become reserved (reason `reserved`), so a later change to the platform's own hosts never leaves a tenant holding one. | `TenantDomainController.java:51-53, 279-286` (a hardcoded list there; rule 0) |
| R3 | **Add.** `POST /api/org-node-domains` with `host` and the to-one relationship `orgNode` creates a row with `status` `PENDING` and its proof (R9). `orgNode` is required (`400 required` at `/data/relationships/orgNode`) and names a node of the tenant (`400 reference` otherwise). The root is allowed: that is a tenant-level domain. The answer is `201` with the row, including `verification` (`recordName`, `recordType` `TXT`, `recordValue`) and `routing` (`cnameTarget`: `domains.routing-target`, or `null` when it is unset). A tenant holds one row per host: a second answers `409 CONFLICT` with `meta.id` naming its row. **Another tenant's row for the same host never conflicts at add time**, in any status (C2). | `TenantDomainController.java:91-141` |
| R4 | **Who.** Every write needs the new system permission `MANAGE_DOMAINS`, which System Administrator holds. A read needs `MANAGE_DOMAINS` or `VIEW_SETUP`. A caller without it gets `403 FORBIDDEN` on a write, and spec p1/08's read refusal on a read. Only a root binding reaches the collection: it is `treeScope: root`, refused below the root by 03 R36, and by 02 R28 at the edge until slice 04. Its operations carry `x-kn-tree: root-only` from slice 04. An agent writes only through a plan a person approves, as for 01's node types (01 R5). | `TenantDomainController.java:42` (`CUSTOMIZE_APPLICATION`) |
| R5 | **Change.** A `PATCH` may change only the relationship `orgNode`, to another node of the tenant (`400 reference` otherwise). Changing a domain's node needs no new proof, since it stays in the tenant. When the domain holds its host, core first updates `custom_host` in a labelled `PlatformTx` (`custom-host move`, R12), and then the tenant row. The edge and kn-identity use the new node from their next delivery (R19). `host` is immutable (`400 immutable` at `/data/attributes/host`). Every other attribute is server-written (`400 readOnly`). | — |
| R6 | **Remove.** `DELETE /api/org-node-domains/{id}` removes a row in any status and answers `204`. <ul><li>When the domain holds its host, core first **releases** it, in a labelled `PlatformTx` (`custom-host release`, R12). The release deletes the host's `custom_host` row and its certificate. The certificate key leaves the vault in the same transaction, and the release enqueues the job `domain-certificate-revocation`.</li><li>Then core deletes the tenant row, with its checks, in the tenant's `TenantTx`.</li><li>The revocation job asks the CA to revoke with reason `cessationOfOperation`, under R15's timeouts. It retries with R15's backoff up to `domains.acme.revocation-attempts` times. After the last failure it writes the audit event `domain-certificate.revocation-failed` and stops.</li></ul> The host stops routing at the edge's next delivery (R19). If core crashes between the release and the delete, the row is left behind, and R13's job reconciles it (R12). | `TenantDomainController.java:193-219` |
| R7 | **A node with a domain is kept.** A node that a domain names cannot be deleted: `409 IN_USE` (spec p2/08 G2), `meta.dependants` `{type: "org-node-domains", key: <id>, path: "/orgNode"}`, from an `org-nodes` delete guard beside 02 R6's and 08 R4's. The foreign key `org_node_domain (tenant_id, org_node_id) → org_node` (`RESTRICT`) backs it. A move of the node (01 R11) takes its domains with it. Nothing is rewritten, because the row holds the node's id. A tenant's decommission removes its domains before its nodes (R37). | 08 R4 |
| R8 | **Quotas.** Two protected tenant settings in the quota category (spec p2/06), with tier values seeded as spec p2/06 seeds them (§5 Q4, decided): `0` on FREE for both; above FREE, `25` domains and `20` adds a day. A platform admin changes either per tenant. <ul><li>`quota.max-custom-domains` counts the tenant's rows in every status, with the `count` counter and `meta.usage`;</li><li>`quota.custom-domain-adds-per-day` counts the tenant's adds in the current UTC day. A delete refunds nothing.</li></ul> An add over either limit answers `409 QUOTA_EXCEEDED`, with `meta.quota`, `meta.limit` and `meta.used`, and writes nothing. `null` means unlimited, as for every quota. | spec p2/06 R15 |

### The proof

| # | Rule | Reference |
|---|---|---|
| R9 | **The proof record.** The record name is `<label>.<host>`, where `<label>` is the platform setting `domains.challenge.label` (default `_kn-challenge`). The name is fixed on the row when it is added (`verification.recordName`), so changing the label applies to new rows only and never lapses a host. The value is `kn-domain-verification=<token>`. The token is 32 bytes from the OS's CSPRNG in unpadded base64url (43 characters). It is generated once per row and never reused or changed. A reader of the row sees it. It is not a secret: the customer publishes it in DNS. | `DomainOwnershipVerifier.java:27-32`; `TenantDomainController.java:288-292` |
| R10 | **A check.** A check reads the TXT records at the row's record name: <ul><li>through **every** resolver of `domains.dns.resolvers` (`ip:port`; the OS resolver when the list is empty), with no cache of its own. A validating resolver is the deployment's choice; core validates no DNSSEC itself;</li><li>as an absolute name (a trailing dot, so no search domain applies);</li><li>each query bounded by `domains.dns.timeout-ms`, with `domains.dns.attempts` attempts, and the whole check by `domains.check.deadline-ms`, which is below core's request deadline (rule 8);</li><li>following CNAMEs as a resolver does. A truncated UDP answer is asked again over TCP.</li></ul> A record matches when the concatenation of its character-strings equals the row's value exactly (C17). Any number of other TXT records may sit beside it. The result is one of: <ul><li>`VERIFIED`: a match, and R12 gave the row its host;</li><li>`RECORD_MISSING`: `NXDOMAIN`, or `NOERROR` without a match;</li><li>`IN_USE`: a match, but another tenant holds the host and its proof is still present (R12);</li><li>`TAKEOVER_PENDING`: a match; another tenant holds the host and its proof is absent, but the absence is not yet confirmed (R12);</li><li>`DNS_ERROR`: a timeout, `SERVFAIL`, `REFUSED`, a truncated TCP answer, a transport failure, the deadline, or two resolvers whose answers differ.</li></ul> | `DomainOwnershipVerifier.java:40-76` |
| R11 | **Asking for a check.** `POST /api/org-node-domain-checks` with the to-one relationship `domain` runs a check now and answers `201` with an `org-node-domain-checks` resource: `result`, `checkedAt`, `recordName`, and `domain`. It needs `MANAGE_DOMAINS`. A missing `domain`, or one that is not the tenant's, answers `400 reference` at `/data/relationships/domain`. A second check asked through the API for the same domain within `domains.check.min-interval-seconds` answers `429 RATE_LIMIT_EXCEEDED` with `Retry-After`, and runs nothing. Only checks asked through the API count toward that limit: R13's job never checks a row that was checked within `domains.check.min-interval-seconds`, so a scheduled check never makes a person's check a `429`. Core keeps the last `domains.check.history-size` checks of each domain, readable with `GET /api/org-node-domain-checks?filter[domain][eq]=<id>` and by id. They go when their domain goes. A check of a `LAPSED` row runs R12, as for a `PENDING` one. | `TenantDomainController.java:143-191` |
| R12 | **One holder.** The platform table `custom_host` names each host's one holder: `host` (primary key), `tenant_id`, `domain_id`, `org_node_id`, and `generation`, which comes from a sequence and changes whenever the holder changes. It has no row-level security and holds no tenant data beyond those ids. It is the only source of routing (R18). It is written only in labelled `PlatformTx`s: `domain claim` (here), `custom-host release` (R6, R14, R37) and `custom-host move` (R5). Tenant rows are written only in their own tenant's `TenantTx` (rule 4). A match runs the claim under a transaction lock on the host, after R2 again. It reads the host's current holder: <ul><li>**none:** insert the row. The result is `VERIFIED`;</li><li>**this domain:** nothing changes, and the result is `VERIFIED`;</li><li>**another domain whose proof is present** in the answers just read: the result is `IN_USE`;</li><li>**another domain whose proof is absent** from every resolver's answer just read: the DNS owner removed the old proof and published the new one. On the first such check, the claim records this domain as the contender (`contender_domain_id`, `contender_seen_at`), and the result is `TAKEOVER_PENDING`. A later check of the same contender, at least `domains.takeover.confirm-seconds` after `contender_seen_at`, replaces the holder with a new `generation`, and the result is `VERIFIED`. Any check that sees the holder's proof again clears the contender. One poisoned or partial answer therefore never moves a host on its own.</li></ul> A replacement enqueues, in the claim's transaction, the job `custom-host-released` for the old holder's tenant. That job marks the old row `LAPSED` (reason `taken-over`) in that tenant's `TenantTx`. After a `VERIFIED` claim, the claiming row becomes `ACTIVE` in its own `TenantTx`. **A row's `status` follows `custom_host`.** R13's job reconciles any difference: a row that is `ACTIVE` without holding its host becomes `LAPSED` (`taken-over`), and a row that holds its host but is not `ACTIVE` becomes `ACTIVE`. `IN_USE` and `TAKEOVER_PENDING` never name the holder, its tenant or its node. | reference bug: `UNIQUE(domain)` over every row lets an unverified add squat a host (C2) |
| R13 | **The scheduled job.** The job `domain-checks` runs per tenant (spec p3/01's job queue; the scheduler loops tenants, one `TenantTx` each, rule 4). Each run: <ul><li>checks each `PENDING` row every `domains.check.pending-interval-minutes`, skipping a row checked within `domains.check.min-interval-seconds` (R11). Each result is recorded as R11's are;</li><li>deletes a row still `PENDING` after `domains.pending-ttl-hours`, with the audit event `org-node-domain.expired`;</li><li>reconciles each row's `status` with `custom_host` (R12).</li></ul> | reference: pending rows never expire |
| R14 | **Re-checks and lapse.** The same job re-checks each `ACTIVE` row every `domains.recheck-interval-hours`. <ul><li>A `RECORD_MISSING` result sets `proofMissingSince` if it is unset.</li><li>A `VERIFIED` result clears it.</li><li>`DNS_ERROR` changes neither, and the row's `lastCheckResult` shows it.</li><li>A row whose `proofMissingSince` is older than `domains.lapse-after-hours` becomes `LAPSED` (reason `proof-missing`).</li><li>A row whose host has become reserved (R2) becomes `LAPSED` (reason `reserved`).</li></ul> A lapse first releases the host as R6 does: the edge stops routing at the next delivery (R19), the key leaves the vault, and the certificate is revoked. Then the row becomes `LAPSED` in its `TenantTx`. The job keeps re-checking a `LAPSED` row every `domains.recheck-interval-hours`. A match goes through R12, so the row returns only if no one else took the host. A row still `LAPSED` after `domains.lapsed-retention-days` is deleted (`org-node-domain.expired`). | reference: a verified domain stays verified forever |

### Certificates

| # | Rule | Reference |
|---|---|---|
| R15 | **Issuance.** While a domain holds its host and ACME is configured (`domains.acme.directory-url` set and `domains.acme.terms-of-service-agreed` true), the job `domain-certificates` (per tenant, as R13) orders a certificate for exactly the host. <ul><li>**At activation** (Craig, 2026-12-14). The `TenantTx` that turns a row `ACTIVE` (a check, or R13's reconcile) also queues the job `custom-host-certificate` for that domain (rule 8: the job exists exactly when the activation commits). It is due `domains.acme.activation-delay-seconds` later, so the edge has learned the host (R19) before the CA validates, and it orders under the same claim lock, hourly cap and backoff as the scheduled run. A turn that finds an order open, or a chain or a backoff it had not read, orders nothing, so the two never order twice. The scheduled `domain-certificates` job stays the fallback: retries, renewals and anything the activation's job did not finish.</li><li>Every request to the CA carries a `User-Agent` naming the client (`kelta-next-acme`, RFC 8555 §6.1).</li><li>It uses ACME (RFC 8555) with the `tls-alpn-01` challenge (RFC 8737) and the platform's one ACME account. The CA validates through the edge's TLS listener, so a deployment sets `domains.acme.directory-url` only when the edge has `KN_EDGE_TLS_PORT` (R22); without it, every order ends `FAILED` with the CA's problem.</li><li>**The keys.** The account key and each certificate key are sealed with the vault's platform envelope (slots `kn-core/acme-account-key` and `kn-core/custom-host-tls-key`), as spec p4/02 keeps the module signing keys (rule 5), in core's own platform tables (`acme_account`, `custom_host_key`), never in `platform_credential`. A host's key row goes with its `custom_host` row. They have no tenant scope. `/api/credentials` never lists them, no flow or tenant read path can use them, and only the ACME client and R18's certificate route read them. The account is created at the first order under an advisory lock, so two jobs never create two. Core generates a new ECDSA P-256 key per order. The chain is public.</li><li>**An order belongs to a generation.** An order is bound to the host's `generation` when it starts. Core stores its certificate in `custom_host_certificate`, in a labelled `PlatformTx` (`custom-host certificate`), only if `custom_host` still names that generation. Otherwise it deletes the new key and enqueues a revocation (R6). A release deactivates the host's open authorization, best effort, and ends its order.</li><li>Every ACME HTTP call is bounded by `domains.acme.http-timeout-ms`, and a whole order by `domains.acme.order-timeout-seconds` (rule 8). The ACME client reaches only the directory's host, through the egress client.</li><li>One order per host is in flight at a time. Orders platform-wide are capped at `domains.acme.max-orders-per-hour`; an order over the cap waits for the next hour.</li><li>A failed order backs off: `domains.acme.backoff-initial-minutes` first, doubling up to `domains.acme.backoff-max-hours`. Its ACME problem `type` and `detail`, never a key or a nonce, become `certificate.error`.</li></ul> The job mirrors the certificate's state onto the tenant row in its `TenantTx`: `certificate.status` is `NONE` (ACME not configured), `PENDING`, `ISSUED` or `FAILED`, with `certificate.notAfter`. | reference: none (a logging stub) |
| R16 | **Renewal.** The job renews an `ISSUED` certificate when the CA's renewal window (ACME Renewal Information, RFC 9773) opens. With no window, it renews when less than `domains.acme.renew-before-days` remain. Renewal is R15's order with a new key. Until the new certificate is stored, the old one serves. A failed renewal keeps the old one until its `notAfter`, sets `certificate.status` `FAILED` and backs off as R15 does. A certificate past `notAfter` is not served (R22). | — |
| R17 | **The challenge.** While an order of the host's current generation waits on its `tls-alpn-01` challenge, core answers `GET /internal/custom-hosts/{host}/acme-challenge` with the SHA-256 of the key authorization (RFC 8737 §3). The answer is public by design: the CA reads it from the handshake. With no such open challenge, including an order of an older generation, the route answers `404`. Core tells the CA the challenge is ready only after that route answers. | RFC 8737 |

### Resolving a host (kn-edge)

| # | Rule | Reference |
|---|---|---|
| R18 | **The internal registry.** Core serves these routes. Each reads only the platform tables `custom_host` and `custom_host_certificate`, in one labelled `PlatformTx` (`custom-host registry`), never a tenant row, under core's request deadline: <ul><li>`GET /internal/custom-hosts`: every host of `custom_host` as `{host, tenantId, domainId, orgNodeId, generation}`, in cursor pages of up to 500 (the internal contract's page size); `filter[domain]=<id>` answers the 0 or 1 host a domain holds. Read by the edge and kn-identity, behind `KN_INTERNAL_TOKEN`.</li><li>`GET /internal/custom-hosts/{host}`: one host, or `404`. Same callers.</li><li>`GET /internal/custom-hosts/{host}/certificate`: the chain and the key, as PEM, with `notAfter` and `generation`, or `404` when the host has no issued certificate of its current generation. **Only kn-edge may call it.** The call needs `KN_INTERNAL_TOKEN` and a `Kn-System-Call` with `sub` `kn-edge` and `aud` this route. kn-edge signs it per call with its assertion key, and core already verifies that key for `Kn-Assertion`. It is an "edge call": an ES256 JWS of `typ` `kn-edge-call+jwt` with the assertion key's `kid`, and the claims `iss` and `sub` `kn-edge`, `aud` `kn-internal://kn-core/internal/custom-hosts/certificate`, `htm` `GET`, `htu` the exact path, a UUID `jti`, `iat` and `exp` at most 60 s later (kn-service `AssertionKeys::verify_edge_call`). kn-jose's `system_call` is RS256 with kn-identity's ring and one fixed audience, so it does not fit. Any other caller gets `403`. The answer carries `Cache-Control: no-store`, and no log, trace or error ever holds its body. Each read writes the audit event `domain-certificate.key-read` with the host, the generation, and the call's `jti`, never the key.</li></ul> Every change to `custom_host`, and every stored certificate, emits through the outbox a platform `ConfigChanged` on `kn.config.custom-hosts.changed` (config-changed.v1 carries ids only): `recordId` is the domain whose holding changed (a takeover emits one for each of the two domains). | `CustomDomainEventPublisher.java:32-62` |
| R19 | **The edge's host registry.** kn-edge loads `GET /internal/custom-hosts` at startup. It changes the registry only in the `ConfigChanged` handler of `kn.config.custom-hosts.>`, which re-reads the one host the domain holds (`filter[domain]`): it upserts that host and drops every other entry of the domain, or drops them all when the domain holds none, and reloads it whole on `reloaded` (rule 3). Each read is bounded by `edge.custom-hosts.read-timeout-ms` (rule 8), and a failed read is retried with the handler's backoff. The edge is not ready until the first load completes. kn-identity keeps the same registry the same way (R29), with its internal client's timeout. | rule 3; reference finding: the auth server's 10-minute cache was never invalidated |
| R20 | **Resolution.** After step 6's `Host` normalization (`routing::normalize_host`), a host in the registry is a custom host. Its tenant comes from the registry, never from the path. A tenant that is not routable answers `404 TENANT_NOT_FOUND`, as an unknown slug does. Every other host is a platform host and resolves as today. A credential's tenant must still equal the request's: on a custom host, a token of another tenant answers `401`, as a slug mismatch does today (p1/10 → Tenant resolution). | `CustomDomainFilter.java`, `TenantResolutionFilter.java:82-87` |
| R21 | **Paths on a custom host.** The slug is implied (C9). Each route carries `customHosts`, one of `tenant` (the default for a tenant route of base `root`), `shared`, `refresh` or `none` (the default for every other route). Seeds: `shared` on `edge.robots`, `shell.assets` (`/ui/shell/**`) and R24's `edge.custom-host`; `refresh` on two new kn-identity routes, `identity.token` (`/oauth2/token`, `POST`) and `identity.revoke` (`/oauth2/revoke`, `POST`), of base `issuer`, tenant `true`. **Matching on a custom host** replaces p1/10 → Matching steps 1–3: <ol><li>There is no base selection. The issuer base's path is never stripped, and step 1a never runs.</li><li>When the first segment equals the holder's slug, it is removed (the explicit slug, C19), and the rest is matched as in step 4.</li><li>Otherwise, when the first segment equals the first literal segment of a `shared` route, only `shared` routes are matched. When it equals the first literal segment of a `refresh` route, only `refresh` routes are matched, and the target is forwarded to kn-identity as `/{slug}`, then the request's path: the issuer base's path never reaches kn-identity, which the edge strips on the issuer's own host too (p1/10 → Path).</li><li>Otherwise the path is matched against the tenant routes of base `root` whose `customHosts` is `tenant`, as if `/{slug}` preceded it. Step 3a applies, and the forwarded target is `/{slug}` followed by the request's target, so every upstream sees the path it sees today.</li><li>No match answers `404 NOT_FOUND`. A `none` route is never a candidate.</li></ol> So `/` and every page path reach `shell.pages` for the holder, as `/{slug}/…` does on a platform host. `/api/**` reaches core's tenant routes. Discovery, `/oauth2/authorize` and kn-identity's pages never reach kn-identity on a custom host: `/oauth2/authorize` answers `404 NOT_FOUND` (its first segment is a `refresh` route's, so only `refresh` routes are candidates, step 3), and discovery and kn-identity's page paths, like any other unknown path, reach the shell's page, which shows its not-found view. Every platform-only tenantless route (`/api/admin/tenants…`, `/internal`, `/actuator`) is `none`. **Validation** compares literal first segments only: the table is refused when a `shared` or `refresh` route's first literal segment is the first literal segment of a `tenant` route. Core refuses a `ui-routes` path whose first segment is the first literal segment of a `shared` or `refresh` route (`400` `reservedPath` at `/data/attributes/path`), and a tenant's slug is never such a segment (core's reserved slugs add kn-routes `custom_host_reserved_segments` to `top_level_segments`, which covers only tenantless routes: `oauth2` is reserved). `X-Forwarded-Host` is the custom host, and `X-Forwarded-Proto` the listener's scheme. On a custom host, same-origin for CORS and the realtime socket's `Origin` is `https://<host>`. | `TenantSlugExtractionFilter.java:99`; rule 7 |
| R22 | **TLS and SNI.** With the bootstrap value `KN_EDGE_TLS_PORT` set, the edge opens a second public listener that terminates TLS for custom hosts only (C5). PROXY handling and the trust lists apply to it as to the plain listener. Pingora is built without TLS here, so the listener wrapper that reads PROXY hands the stream to kn-edge's own acceptor (tokio-rustls's `LazyConfigAcceptor`), which reads the ClientHello before choosing a certificate. <ul><li>TLS 1.2 and 1.3 (rustls), ALPN `http/1.1` only. The SNI is normalized as `Host` is (lowercase, no trailing dot).</li><li>**A host's certificate.** A ClientHello whose SNI is a host of the registry gets that host's certificate. The edge reads the certificate through R18 on first use, one read per host in flight. It caches the entry only if the read's `generation` is still the registry's, keeping at most `edge.tls.certificate-cache-entries` entries. The host's next delivery drops the entry. The edge reads one host's key at most once per `edge.tls.key-read-min-interval-seconds`, and a handshake that would need a read inside that interval fails. So cycling SNI cannot flood the reads or the audit. A certificate past its `notAfter` is never presented.</li><li>**The ACME challenge.** A ClientHello with ALPN `acme-tls/1` and the SNI of a registry host gets RFC 8737's challenge certificate, built from R17's digest, and nothing else. The digest is read on each such handshake (one read per host in flight) and never cached, so a refused probe cannot block the CA's validation.</li><li>Any other SNI, no SNI, or a failed read: the handshake fails with the alert `unrecognized_name`. No default certificate exists.</li><li>After the handshake, the normalized `Host` must equal the SNI, else `421 MISDIRECTED_REQUEST`. So must every later request on the connection. A request whose host has left the registry since the handshake also answers `421`.</li><li>On the plain listener, a request for a custom host answers `421 MISDIRECTED_REQUEST`.</li></ul> Without `KN_EDGE_TLS_PORT`, custom hosts are served on the plain listener, for a deployment that terminates their TLS in front of the edge, and Kelta issues no certificates (R15). | reference: none (the operator's job, unbuilt) |
| R23 | **The host node in the assertion.** Every forwarded request on a custom host carries the assertion claim `hnid`, the host node, signed with the rest. Core uses it only to bind a guest (R33). It never changes a signed-in caller's binding, which is still the credential's (02 R26). kn-identity ignores it. | 02 R26 |
| R24 | **The shell learns its host.** `GET /ui/shell/host.json` (route `edge.custom-host`, handler `custom-host`, `customHosts: shared`) answers on a custom host `200`, `{"slug": "<slug>"}`, `Content-Type: application/json`, `Cache-Control: no-store`. On a platform host it answers `404 NOT_FOUND`. It names no node, no tenant id and no other host. It is a static UI file, as `config.json` is, so rule 2's JSON:API format does not apply to it. | `WhoAmIController.java:23-31` (an authenticated call the UI made without a token) |
| R25 | **A custom host is not an authorization boundary.** A credential minted through a custom host works on every host of its tenant, and any credential of the tenant works on the custom host. The host chooses defaults (branding, the preferred assignment, a guest's node), never what a signed-in caller may reach (C10). | 02 R26 |

### The shell

| # | Rule | Reference |
|---|---|---|
| R26 | **Custom-host mode.** At boot, after `config.json`, kn-shell reads `/ui/shell/host.json`. <ul><li>A `200` puts it in custom-host mode: the workspace is the whole host, with root `''`. The slug comes from `host.json`, not the path. The workspace chooser is gone, and `/` opens the app. Every page path (`login`, `auth/callback`, `auth/home`, `app`, route rows) drops the slug.</li><li>The API base stays `https://<host>/{slug}/api`, and the realtime socket `https://<host>/{slug}/ws/realtime` (R21's explicit slug). So JSON:API links (`/{slug}/api/…`, spec p2/40 D8), `Location` headers, kn-sdk-web's base URL and module UIs work unchanged, on the custom host's origin.</li><li>The redirect URI is `https://<host>/auth/callback`. Token and revocation requests go to `https://<host>/oauth2/token` and `/oauth2/revoke`, so the refresh cookie is first-party (C8, R28). Authorization and end-session use the issuer's discovered endpoints, with a post-logout URI on the custom host. Sign-out first revokes on the custom host, which clears its cookie, and then redirects to end-session.</li><li>The shell stores the slug it booted with. When `host.json` names a different slug (the host changed tenant, R12), it clears the origin's local storage, session storage, IndexedDB and service workers before it boots.</li><li>A `404` keeps today's mode.</li><li>Any other answer, or a slug that fails `SLUG_PATTERN`, stops boot with the config error page.</li></ul> | `TenantContext.tsx:58-78, 142-172`; `App.tsx:1659-1690` |

### kn-identity

| # | Rule | Reference |
|---|---|---|
| R27 | **Redirect and post-logout URIs.** A first-party client whose redirect rule is `origin-tenant-callback` also accepts exactly `https://<host>/auth/callback`, with no query, where `<host>` is an `ACTIVE` custom host **of the issuer's tenant** (in kn-identity's registry, R19). For such a client only, its `redirect-origin` post-logout rule also accepts any path and query on `https://<host>` for such a host. Clients with other rules gain nothing. Both apply spec p1/09a's refusal list. Another tenant's host, a host not in the registry, `http`, or another path is refused as any unlisted URI is. | `PlatformRedirectUriValidator.java:66-76, 201-217` (any tenant's domain, any scheme: a reference bug) |
| R28 | **Origins and the refresh cookie.** `https://<host>` of an `ACTIVE` custom host of the issuer's tenant is an allowed origin for that tenant, beside `identity.cors.allowed-origins`. That covers the token, revocation, userinfo, discovery and JWKS CORS answers, and the refresh cookie's `Origin` check (spec p1/09b → Refresh cookie). It is never an origin for another tenant. On a `refresh` route (R21), kn-identity reads `X-Forwarded-Host`, which the edge always replaces (p1/10 → Forwarding). When it names an `ACTIVE` custom host of the issuer's tenant, the refresh cookie that kn-identity sets or clears has `Path=/oauth2/` and no `Domain`, so it lives on that host. Otherwise the cookie is as p1/09b sets it. Tokens keep `iss` = the tenant's issuer either way (C7). | spec p1/09b |
| R29 | **The host node.** kn-identity keeps R19's registry. An authorization request whose validated `redirect_uri` is on a custom host records that host's node on its pending state as `host_node`, beside 08 R15's hint and never merged with it. The end-session page takes the host node of its validated `post_logout_redirect_uri` the same way, and is branded by it (08 R16's rendering). A registry that has not loaded keeps kn-identity not ready, so a custom host's URI is never judged against an empty registry. | 08 §4 |
| R30 | **Branding** (amends 08 R15). `pages::branding_node` picks, in order: <ul><li>(a) the picked assignment's node;</li><li>(b) the request's `kn_org_node`, when the request has no `host_node`, or when the hint names `host_node` or a node below it;</li><li>(b′) `host_node`;</li><li>(c) a page's `kn_org_node` outside an authorization;</li><li>(d) the root.</li></ul> On a customer's host, a stale hint from another customer never shows another customer's brand. 08 R16 holds unchanged: the branding node changes only how the page looks. | 08 R15 |
| R31 | **The preferred assignment** (amends 02 R11). With a `host_node`, 02 R11's automatic picks (b) and (c) consider only the live assignments at `host_node` or below it. <ul><li>(b): the one used last among them, when the method allows it.</li><li>(c): the only one among them.</li><li>Otherwise the picker shows every live assignment, those at or below `host_node` first, then 02 R12's order. `prompt=none` that needs the picker answers `account_selection_required` (02 R14).</li></ul> The hint never takes part. | 02 §4 |

### Guests and mail

| # | Rule | Reference |
|---|---|---|
| R32 | **Placement through the host.** A signed-in caller's create on a custom host is placed by 03 R24 from its own binding, never from `hnid`. | 03 R24 |
| R33 | **A guest on a custom host** (§5 Q2). <ul><li>Core binds a guest request carrying `hnid` at that node (`NodeBinding::node`, 03 R1), not at the root. The guest reads that node's reach and creates there, under spec p2/25's grants and budgets.</li><li>The node is read in the request's `TenantTx`, as 02 R26 reads an assignment. A node that is gone, or effectively suspended (01 R14), answers what a tenant without guest access answers (`401 UNAUTHORIZED`, `Missing Authorization header`, spec p2/25 C11).</li><li>A guest on a platform host binds at the root (03 R38), unchanged.</li></ul> The `ROOT_BINDINGS` scan (03 R38) lists the guest's root label with "platform hosts only". | 03 §5 Q2 |
| R34 | **A From address per node** (§5 Q3, decided). `notify.relay.from-address` (spec p5/12) gains the `org-node` scope, in kn-notify's packaged definitions. At each delivery attempt through the tenant's relay, kn-notify reads it at the message's node (08 R19) through 08 R21, with the internal client's timeout. A failed read retries the attempt, as 08 R20 does for the name. With the platform relay, the From address stays `notify.from.address` (p5/12 C10). The relay decides which senders it accepts. The definition is not `nodeAdminEditable` (08 §5 Q2): a node admin never sets it. This replaces 08 §5 Q4's premise that a node's From address needs a domain Kelta verifies: the tenant's own relay verifies its senders, so no Kelta proof is needed. Slice 09's verified email domains could later require one. | 08 §5 Q4; spec p5/12 |

### Isolation and events

| # | Rule | Reference |
|---|---|---|
| R35 | **Tenant isolation.** <ul><li>Another tenant's domain or check is `404` by id.</li><li>Another tenant's node, or another tenant's domain in a check, is `400 reference`.</li><li>No answer to a tenant reveals another tenant's row: an add never conflicts across tenants (R3), and `IN_USE` and `TAKEOVER_PENDING` name nobody (R12).</li><li>The internal routes serve platform callers only, and the certificate route only kn-edge (R18).</li><li>A credential of another tenant is `401` on a custom host (R20).</li></ul> | CLAUDE.md rule 4 |
| R36 | **Events and audit.** Every pipeline write emits its record event. Each also emits one security audit event (spec p2/11): `org-node-domain.added`, `.verified`, `.lapsed` (with its reason `proof-missing`, `taken-over` or `reserved`), `.expired`, `.moved` (old and new node), `.removed`, `domain-certificate.issued`, `.renewed`, `.failed`, `.revocation-failed` and `.key-read`. A `taken-over` event goes to the losing tenant's log and names only its own row and host. | 01 R22 |
| R37 | **The tenant's lifecycle.** <ul><li>A suspended tenant's hosts answer as its slug does (R20), and its jobs order and renew nothing. Its rows, keys and holdings stay.</li><li>A decommission releases every host the tenant holds (R6: keys out of the vault, certificates revoked) and deletes its domains, before its nodes. So R7's `RESTRICT` never blocks it, and no key outlives the tenant.</li><li>A sandbox copy carries no domain (`org-node-domains` is not config).</li><li>`kn-migrate-from-kelta` imports today's domains as `PENDING` rows with new tokens and record names. The customer publishes the new proof, and R12 decides the holder.</li></ul> | — |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A domain belongs to a node; a tenant-level domain is the root's.** | yes | The README's model. One table, one API for both. A tenant with one node sees a tenant-level domain, as today. |
| C2 | **A pending row claims nothing.** Any tenant may add any host. Only a proof makes a holder, and the DNS owner decides between two tenants (R12). | yes | The reference's `UNIQUE(domain)` over every row let any tenant squat a host forever, and its pre-check could not see other tenants' rows through row-level security, so a duplicate answered `500`. A conflict at add time would also tell one tenant that another uses a host. |
| C3 | **The proof must stay published.** Re-checks lapse a host whose proof is gone (R14). | yes | A domain that changes owners must not keep routing to the old tenant, or keep a certificate the old tenant controls. The grace period (`domains.lapse-after-hours`) and the rule that DNS errors never lapse a host keep a resolver outage from taking customers offline. |
| C4 | **Takeover by the DNS owner.** A verified row of another tenant replaces a holder whose proof is gone, at once (R12). | yes | The DNS owner moving to another provider tenant should not wait for a lapse. A holder whose proof is still published is never displaced: the owner must remove it first. |
| C5 | **Kelta issues the certificates, and the edge terminates TLS for custom hosts** (R15–R17, R22). The platform's own hosts keep TLS at Traefik (p1/10 Q9). | yes | <ul><li>Every deployment gets the job, the compose stacks included, and it is testable black-box against a test CA.</li><li>One ACME client in core, under the job queue, is safe with many replicas. The reference's plan, a Traefik route and a cert-manager `Certificate` per domain, was never built, needed Kubernetes API access from the worker, and Traefik's own ACME is not safe with replicas.</li><li>Terminating in the edge lets it check SNI against `Host` (R22).</li><li>Traefik needs one static rule: pass TLS through, by SNI, for any host it does not terminate. The cost is a TLS listener in the edge (rustls) and private keys read by the edge from core (R18).</li></ul> |
| C6 | **`tls-alpn-01` only.** | no | It needs only port 443, which already reaches the edge, and no `/.well-known` path on the customer's host. `dns-01` would need write access to the customer's DNS. `http-01` would need port 80 routed to the edge for every custom host. |
| C7 | **One issuer per tenant, on every host.** A custom host is never an issuer. Tokens keep `iss` = `{issuer base}/{slug}`, and the edge accepts no other. | yes | The README's model (one authN boundary). The reference took the issuer from each request's host. Its gateway then fetched keys from `https://<any verified domain>/oauth2/jwks` without checking the domain's tenant, so a tenant admin could mint tokens for another tenant. |
| C8 | **Sign-in pages stay on the issuer's host; the refresh path is on the custom host** (R21's `refresh`, R26). | yes | <ul><li>kn-identity's pages and session cookie stay on their own origin (spec p1/09a Topology 2, finding 23).</li><li>The SPA's refresh cookie is `SameSite=Strict` (spec p1/09b), so it must be first-party to the app's host. A custom host is cross-site to the issuer, so only token and revocation move.</li><li>A script on the app origin can already call the token endpoint with the cookie today (it is same-site and allowed by CORS), so moving it adds no new power.</li></ul> Sign-in itself stays on the issuer's host in this slice (§5 Q1, decided). |
| C9 | **The slug is implied on a custom host** (R21). The edge adds it to the forwarded target. | yes | Users see `portal.customer.example/app`, not the provider's slug. Upstreams keep one path shape. The edge already rewrites targets for an issuer base with a path (p1/10 → Path). |
| C10 | **A custom host is not an authorization boundary** (R25). | yes | Every tenant route is also reachable on the platform host. A host-based restriction would be cosmetic, and a provider could mistake it for isolation. Isolation is the binding (slices 02 and 03). |
| C11 | **The proof is shared with slice 09; the collections are not** (§1 → The seam). | no | One DNS check, one lapse machine. The two proofs prove different things and have different uniqueness. |
| C12 | **The host node is trusted; the hint is not** (R29–R31). | yes | The host node comes from a redirect URI validated against an active host of the tenant. So it may prefer an assignment (R31) and, from slice 09, choose an identity provider. The unsigned hint stays looks-only (08 R16). |
| C13 | **A per-node From address goes only through the tenant's relay** (R34). | yes | A custom host proves nothing about mail. With the platform relay, a customer's From domain would fail SPF and DMARC (p5/12 C10). The tenant's relay, for example SES, already refuses senders its owner has not verified. |
| C14 | **Unknown hosts behave as today.** | no | Only `ACTIVE` custom hosts change behavior. Refusing every other host would break dev stacks and service names. The TLS listener already refuses every host it holds no certificate for. |
| C15 | **`customHosts` is route data** (R21). | no | Rule 7: what a custom host serves comes from the registry, never a hand-kept list in the edge. |
| C16 | **ASCII A-labels only** (R1). | yes | The A-label is what DNS, SNI and `Host` carry. Showing it avoids homograph confusion in the admin's own list. A client may display the U-label. |
| C17 | **The TXT value is matched exactly**, after joining the record's character-strings. | yes | The reference stripped quotes. A resolver returns the strings already unquoted, and a long value may be split into several strings. |
| C18 | **Holdership is a platform table** (R12, R18). | no | A host has one holder across tenants, so deciding it reads across tenants. Rule 4 allows that only on platform data, never on tenant rows in one transaction. `custom_host` holds just the routing facts (host, tenant, domain, node, generation). The registry, the edge and kn-identity read only that table, and each tenant row changes only in its own `TenantTx`. |
| C19 | **The holder's slug may stay in the path on its own host** (R21 step 2, R26). | yes | JSON:API links are path-absolute with the slug (spec p2/40 D8), and kn-sdk-web, module UIs and `Location` headers rely on it. Accepting `/{slug}/…` on the host keeps all of them working with no change, and the address bar still shows slug-free page paths. Another tenant's slug is just a page path there, so it reaches only the holder's shell. |

### The shape

```sql
-- kn-core migration (C1, R3, R7, R12). treeScope: root (03 R13): a catalog exception with that reason.
CREATE TABLE org_node_domain (
    tenant_id      uuid NOT NULL,
    id             uuid NOT NULL,                      -- UUIDv7
    host           text NOT NULL CHECK (host = lower(host) AND length(host) <= 253),
    org_node_id    uuid NOT NULL,
    status         text NOT NULL CHECK (status IN ('PENDING', 'ACTIVE', 'LAPSED')),
    token          text NOT NULL CHECK (length(token) = 43),
    record_name    text NOT NULL,                      -- fixed at add (R9)
    proof_missing_since  timestamptz,
    last_checked_at      timestamptz,
    last_check_result    text,
    lapsed_reason        text CHECK (lapsed_reason IN ('proof-missing', 'taken-over', 'reserved')),
    status_changed_at    timestamptz NOT NULL,
    -- the certificate's state, mirrored from custom_host_certificate by the job (R15)
    certificate_status   text NOT NULL DEFAULT 'NONE' CHECK (certificate_status IN ('NONE', 'PENDING', 'ISSUED', 'FAILED')),
    certificate_not_after timestamptz, certificate_error_type text, certificate_error_detail text,
    -- the four audit columns of every system collection
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, host),
    CHECK ((status = 'LAPSED') = (lapsed_reason IS NOT NULL)),
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT
);
CREATE INDEX ix_org_node_domain_node ON org_node_domain (tenant_id, org_node_id);
CREATE INDEX ix_org_node_domain_due ON org_node_domain (tenant_id, status, last_checked_at);
-- org_node_domain_check (the last `domains.check.history-size` per domain, R11) and
-- org_node_domain_adds (tenant_id, day, n) (R8): tenant tables with row-level security.

-- Platform tables (C18): no row-level security, written only in the labelled PlatformTxs of R12.
CREATE SEQUENCE custom_host_generation;
CREATE TABLE custom_host (
    host        text PRIMARY KEY,
    tenant_id   uuid NOT NULL,
    domain_id   uuid NOT NULL,
    org_node_id uuid NOT NULL,
    generation  bigint NOT NULL,                       -- nextval at each change of holder
    contender_domain_id uuid, contender_seen_at timestamptz,   -- R12's pending takeover
    UNIQUE (tenant_id, domain_id)
);
-- The certificate (R15, R16): the chain is public; the key is a vault reference, never a column value.
CREATE TABLE custom_host_certificate (
    host text NOT NULL REFERENCES custom_host (host) ON DELETE CASCADE,
    generation bigint NOT NULL,
    status text NOT NULL CHECK (status IN ('PENDING', 'ISSUED', 'FAILED')),
    chain_pem text, not_after timestamptz, key_ref uuid, error_type text, error_detail text,
    next_attempt_at timestamptz, attempts int NOT NULL DEFAULT 0,
    PRIMARY KEY (host)
);
```

An `org-node-domains` resource as a reader sees it:

```json
{ "type": "org-node-domains", "id": "0193…",
  "attributes": {
    "host": "portal.customer.example", "status": "ACTIVE",
    "verification": { "recordName": "_kn-challenge.portal.customer.example", "recordType": "TXT",
                      "recordValue": "kn-domain-verification=Q2xh…" },
    "routing": { "cnameTarget": null },
    "lastCheckedAt": "…", "lastCheckResult": "VERIFIED", "proofMissingSince": null,
    "lapsedReason": null,
    "certificate": { "status": "ISSUED", "notAfter": "…", "error": null } },
  "relationships": { "orgNode": { "data": { "type": "org-nodes", "id": "0193…" } } } }
```

How a request on `https://portal.customer.example/api/accounts` flows:

1. Traefik passes the TLS bytes through by SNI.
2. The edge's TLS listener presents the host's certificate, then checks that `Host` equals the
   SNI.
3. The registry resolves the host to (tenant T, node N).
4. The route is core's tenant `/api/**` route (`customHosts: tenant`). The edge forwards `/{slug}/api/accounts` with
   `X-Forwarded-Host: portal.customer.example` and an assertion carrying `hnid` N.
5. Core runs the request as it would on the platform host. A guest is bound at N.

### Settings

Each is a platform setting (scope P, `protected: true`), owned by kn-core, except the quotas
(P and T, tier values; §5 Q4), the `edge.*` keys (owned by kn-edge) and
`notify.relay.from-address` (kn-notify's). Each takes effect at the next read, with no deploy (rule 1).

| Key | Schema, default | Read by |
|---|---|---|
| `domains.challenge.label` | `^_[a-z0-9-]{1,62}$`, `_kn-challenge` | R9 |
| `domains.dns.resolvers` | ≤ 8 `ip:port`, `[]` (the OS resolver) | R10 |
| `domains.dns.timeout-ms` | 100–10000, `2000` | R10 |
| `domains.dns.attempts` | 1–3, `2` | R10 |
| `domains.check.min-interval-seconds` | 1–3600, `10` | R11, R13 |
| `domains.check.deadline-ms` | 1000–25000, `10000` (below core's request deadline) | R10 |
| `domains.check.history-size` | 1–100, `20` | R11 |
| `domains.takeover.confirm-seconds` | 0–86400, `300` | R12 |
| `domains.check.pending-interval-minutes` | 1–1440, `5` | R13 |
| `domains.pending-ttl-hours` | 1–2160, `168` | R13 |
| `domains.recheck-interval-hours` | 1–168, `24` | R14 |
| `domains.lapse-after-hours` | 1–720, `72` | R14 |
| `domains.lapsed-retention-days` | 1–365, `30` | R14 |
| `domains.reserved-suffixes` | ≤ 100 hosts (R1's shape), `[]` | R2 |
| `domains.routing-target` | a host (R1's shape) or `null`, `null` | R3 |
| `domains.acme.directory-url` | an `https` URL or `null`, `null` (no issuance) | R15 |
| `domains.acme.terms-of-service-agreed` | boolean, `false` | R15 |
| `domains.acme.contact` | ≤ 4 `mailto:` URIs, `[]` | R15 |
| `domains.acme.http-timeout-ms` | 1000–60000, `10000` | R15, R6 |
| `domains.acme.order-timeout-seconds` | 30–3600, `300` | R15 |
| `domains.acme.activation-delay-seconds` | 0–600, `10` | R15 |
| `domains.acme.renew-before-days` | 1–60, `30` | R16 |
| `domains.acme.max-orders-per-hour` | 0–1000, `50` | R15 |
| `domains.acme.backoff-initial-minutes` | 1–1440, `60` | R15, R6 |
| `domains.acme.backoff-max-hours` | 1–168, `24` | R15, R6 |
| `domains.acme.revocation-attempts` | 1–20, `5` | R6 |
| `edge.tls.certificate-cache-entries` | 1–100000, `10000` | R22 |
| `edge.tls.key-read-min-interval-seconds` | 0–3600, `60` | R22 |
| `edge.custom-hosts.read-timeout-ms` | 100–30000, `5000` | R19, R22 |
| `quota.max-custom-domains` | integer ≥ 0 or `null`; `count` counter; tier values FREE `0`, above FREE `25` | R8 |
| `quota.custom-domain-adds-per-day` | integer ≥ 0 or `null`; tier values FREE `0`, above FREE `20` | R8 |
| `notify.relay.from-address` | unchanged schema; scopes T **and org-node** | R34 |

Bootstrap values (CLAUDE.md rule 6: they cannot change while running):

- kn-edge's optional `KN_EDGE_TLS_PORT` (R22).
- kn-core's optional `KN_DOMAINS_ACME_CA_FILE`: extra roots trusted for the ACME directory's own
  TLS. Only the test stacks set it, for Pebble. A production deployment uses the web PKI roots.

## 4. Not in this slice

| What | Why | Where instead |
|---|---|---|
| Sign-in pages on the customer's domain | §5 Q1: a sign-in host per domain needs kn-identity to serve pages, cookies and form checks on many hosts | a later slice, when a provider asks (§5 Q1, decided 2026-12-13) |
| Per-host issuers | One issuer per tenant (C7) | never |
| Node admins managing their own domains | Delegated administration | slice 07, if a provider asks: a domain changes the tenant's redirect URIs |
| Wildcard hosts (`*.customer.example`) | A wildcard needs `dns-01` (C6) and makes every subdomain route to one node | a later slice, when a provider asks |
| Certificates the customer uploads | ACME covers the job | a later slice, when a provider asks |
| ACME external account binding (for CAs that need it) | The default CAs do not need it | a setting with a credential reference, when an operator needs it |
| A check that the host points at the platform before activation | The proof decides control. Pointing is the customer's routing, and `certificate.status` shows when it is wrong | — |
| Links in mail opening the node's custom host | Mail links open the platform host; identity links carry the node (08 R17) | a later slice: a node's primary host |
| `HTTP/2` on custom hosts | The edge's listener is HTTP/1.1 only (p1/10 A2) | the edge's own roadmap |
| Plain-HTTP redirects to `https` on custom hosts | The deployment's port-80 entrypoint redirects every host | deployment |
| Verified email domains and home-realm discovery | Customer-brought identity | slice 09, on the seam in §1 |
| A per-host `apple-app-site-association` | No job yet | — |

## 5. Open questions

For Craig: product calls only, each with a recommendation. All four are decided as recommended:
Craig, 2026-12-13, "Accept all four".

- **Q1. Sign-in on the customer's own domain?** ✅ Decided as recommended (Craig, 2026-12-13): in
  this slice, sign-in stays on the tenant's issuer host (C8). Users of a customer's host see the provider's
  issuer host (for example `auth.<platform>/<slug>/…`) while they sign in, wearing their
  customer's brand (R30).
  - **Recommendation: not in this slice.** The app, the API and the refresh path are on the
    customer's host. The sign-in pages stay on the tenant's issuer host (C8).
  - The alternative: each domain has a second host for sign-in (`login.customer.example`), on the
    same registrable domain so the refresh cookie stays same-site. kn-identity then serves its
    pages, cookies and form checks on that host for the one issuer. It is a sizeable change to
    kn-identity, and needs a second proof and certificate per customer.
  - Today's Kelta did put sign-in on the custom domain, by deriving the issuer from each host. But
    nothing ever routed a custom domain's traffic, so no user had the job, and that design let one
    tenant mint tokens for another (C7). It can follow as its own slice when a provider asks.
- **Q2. Does a guest on a customer's host read and create at the host node?** ✅ Decided as
  recommended (Craig, 2026-12-13): yes (R33).
  - **Recommendation: yes** (R33). A customer's public form files its records at the customer's
    node, and the form's reads show only that customer's records.
  - It narrows a guest and isolates nothing: a guest can still call the platform host and read at
    the root, under the same grants (C10).
  - The alternative keeps every guest at the root (03 R38) and leaves placement to a flow.
- **Q3. A From address per node, through the tenant's own relay only?** ✅ Decided as recommended
  (Craig, 2026-12-13): yes (R34).
  - **Recommendation: yes** (R34, C13). `notify.relay.from-address` takes the `org-node` scope.
    The tenant's relay decides which senders it accepts, as it does for the tenant's own address
    today, and the platform relay keeps the platform's address.
  - Kelta proves nothing about mail domains in this slice. Slice 09's verified email domains could
    later require one for a node's From address.
- **Q4. Who may have custom domains, and how many?** ✅ Decided as recommended (Craig,
  2026-12-13): the tier values below (R8), changeable per tenant.
  - **Recommendation:** `quota.max-custom-domains` is `0` on FREE and `25` on every tier above it,
    and `quota.custom-domain-adds-per-day` is `0` on FREE and `20` above it. Both are tier values
    a platform admin can change per tenant (spec p2/06).
  - Each domain costs a certificate order and a daily DNS check. The CA's own limits are per
    registered domain, so they fall on the customer.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/domains.spec.ts` and `custom-hosts.spec.ts`
(every case `forSlice('p9/10')`). Cases that need DNS or a CA read `DNS_STAND_IN_URL`, the stack's
Pebble and the edge's TLS listener ([`../../acceptance/org-tree/README.md`](../../acceptance/org-tree/README.md))
and skip without them. Internal rules are tests the implementer writes. The names below are the
ones this spec expects; the PR may rename them by updating this table.

| Rule | Test | Where |
|---|---|---|
| R1, C16 | `domains.spec.ts › a host that is not an ASCII host name is refused`, `domains.spec.ts › upper case is folded`; `core_tenancy::domains::host::tests::label_rules`, `…::a_bad_a_label_is_refused`, `…::reserved_hyphen_labels_are_refused`, `…::empty_is_required`, `…::ip_literals_are_refused` | black-box; kn-core unit tests |
| R2 | `domains.spec.ts › a public suffix and the platform's own hosts are reserved`; `core_tenancy::domains::host::tests::reserved_suffixes_cover_subdomains`, `…::public_suffixes_from_both_sections`, `…::special_use_names_are_reserved`, `…::the_routing_target_is_reserved`; `kn_core::domains_it::a_host_that_becomes_reserved_lapses` | black-box; kn-core unit and DB tests |
| R3, C2 | `domains.spec.ts › an add is pending and names its proof`, `domains.spec.ts › one row per host per tenant`, `domains.spec.ts › two tenants may add the same host` (needs tenant B) | black-box |
| R4 | `domains.spec.ts › a member neither adds nor reads domains` (needs `MEMBER_TOKEN`); `kn_core::authz_it::domains::domains_are_root_only`, `…::view_setup_reads_domains`; `kn_edge_core::tree_guard::tests::domains_are_not_on_the_allow_list` | black-box; kn-core DB and kn-edge unit tests |
| R5 | `domains.spec.ts › a domain moves to another node and keeps its host`; `kn_core::domains_it::a_move_updates_custom_host_first` | black-box; kn-core DB test |
| R6 | `domains.spec.ts › a removed domain is gone` (its checks go too), `custom-hosts.spec.ts › a removed host stops routing`; `kn_core::domains_it::removal_releases_then_deletes`, `…::removal_deletes_the_key_and_enqueues_revocation`, `…::revocation_retries_then_audits_failure`, `…::a_crash_between_release_and_delete_is_reconciled` | black-box; kn-core DB tests |
| R7 | `domains.spec.ts › a node with a domain is not deleted`; `kn_core::schema::tests::a_node_with_a_domain_is_not_deleted_by_sql` | black-box; kn-core DB test |
| R8 | `domains.spec.ts › quota.max-custom-domains refuses an add at the limit` (needs `PLATFORM_TOKEN`, `ALLOW_MUTATION=1`); `kn_core::domains_it::adds_per_day_count_deletes_too` | black-box; kn-core DB test |
| R9 | `domains.spec.ts › an add is pending and names its proof` (name, shape); `core_tenancy::domains::proof::tests::tokens_are_43_chars_and_distinct` | black-box; kn-core unit test |
| R10, C17 | `domains.spec.ts › a check without the record finds it missing`, `domains.spec.ts › a check with the record activates the host` (both need `DNS_STAND_IN_URL`); `core_tenancy::domains::proof::tests::strings_are_joined`, `…::servfail_is_dns_error`, `…::nxdomain_is_missing`, `…::a_lookup_is_bounded_by_the_timeout` (a resolver that never answers), `…::a_check_is_bounded_by_its_deadline`, `…::truncated_udp_retries_over_tcp`, `…::names_are_absolute`, `…::resolvers_that_disagree_are_dns_error` | black-box; kn-core unit tests |
| R11 | `domains.spec.ts › checks are throttled per domain`, `domains.spec.ts › a check with the record activates the host` (the check is listed), `domains.spec.ts › another tenant's domain is not found` (a check naming it is `400 reference`); `kn_core::domains_it::only_the_history_size_is_kept`, `…::scheduled_checks_never_throttle_a_person` | black-box; kn-core DB tests |
| R12, C4, C18 | `domains.spec.ts › a published holder keeps the host`, `domains.spec.ts › the DNS owner moves the host to another tenant` (both need tenant B and `DNS_STAND_IN_URL`); `kn_core::domains_it::concurrent_verifies_leave_one_holder`, `kn_core::scans::claim_is_the_only_path_to_custom_host` (scan), `kn_core::domains_it::takeover_needs_a_confirming_check`, `…::the_holders_proof_seen_again_clears_the_contender`, `…::takeover_lapses_the_loser_in_its_own_tenant_tx`, `…::status_is_reconciled_with_custom_host`; the same scan pins the labels `domain claim`, `custom-host release`, `custom-host move`, `custom-host registry`, `custom-host certificate` | black-box; kn-core DB tests and scan |
| R13 | `kn_core::domains_it::pending_rows_are_checked_on_schedule`, `…::an_old_pending_row_expires`, `…::the_job_runs_one_tenant_tx_per_tenant` | kn-core DB tests (a loopback DNS stand-in, `core_tenancy::domains::dns::testing::FakeDns`; the clock is the rows' backdated timestamps) |
| R14, C3 | `kn_core::domains_it::missing_proof_lapses_after_the_grace`, `…::dns_errors_never_lapse`, `…::a_lapse_releases_first`, `…::a_lapsed_row_returns_through_the_claim`, `…::an_old_lapsed_row_expires` | kn-core DB tests (the same stand-in and backdated rows) |
| R15, C5, C6 | `custom-hosts.spec.ts › the host gets a certificate from the CA` (needs Pebble and `EDGE_TLS_URL`); `core_tenancy::domains::acme::tests::orders_use_tls_alpn_01`, `kn_core::domains_it::the_keys_are_platform_credentials` (not listed by `/api/credentials`), `…::one_account_under_concurrent_jobs`, `…::an_order_of_an_old_generation_is_not_stored`, `…::a_release_ends_the_open_order`, `…::a_failed_order_backs_off`, `…::orders_respect_the_hourly_cap`, `…::an_unconfigured_acme_issues_nothing`, `…::every_acme_call_is_bounded`, `kn_core::protection::it::custom_host_keys_are_counted_and_rewrapped` (`kn-core protection status` and `rewrap`) | black-box; kn-core unit and DB tests |
| R15 (at activation, `User-Agent`) | `kn_core::domains_it::{activation_queues_the_certificate_order, a_worker_orders_for_an_activation, an_activation_and_the_sweep_order_once, a_turn_overtaken_by_another_orders_nothing, status_is_reconciled_with_custom_host}`, `kn_core::certificates::transport::tests::every_request_carries_a_user_agent` | kn-core unit and DB tests |
| R16 | `kn_core::domains_it::renews_in_the_ari_window`, `…::renews_before_the_threshold_without_ari`, `…::a_failed_renewal_keeps_the_old_certificate` | kn-core DB tests (Pebble in `domains_it`) |
| R17 | `kn_core::internal_it::custom_hosts::the_challenge_is_served_while_open`, `…::an_old_generations_challenge_is_404`; `kn_edge_core::tls::tests::alpn_challenge_certificate_matches_rfc_8737`, `…::challenge_digest_is_never_cached` | kn-core DB test; kn-edge unit tests |
| R18 | `kn_core::internal_it::custom_hosts::lists_only_holders`, `…::certificate_needs_the_edges_system_call` (the internal token alone, and kn-identity's system call, are `403`), `…::certificate_is_no_store_and_never_logged`, `…::certificate_read_is_audited`, `…::every_change_emits_one_config_changed`, `…::reads_no_tenant_row` | kn-core DB tests |
| R19 | `custom-hosts.spec.ts › a pending host is not a custom host`; `kn_edge_core::hosts::tests::changes_only_in_the_handler`, `…::not_ready_before_the_first_load`, `…::reads_are_bounded`; `kn_identity::it::hosts::not_ready_before_the_first_load` | black-box; kn-edge unit and kn-identity DB tests |
| R20 | `custom-hosts.spec.ts › an active host serves its tenant without the slug`, `custom-hosts.spec.ts › another tenant's credential is refused on the host` (needs tenant B); `kn_edge_core::pipeline::tests::a_custom_host_takes_its_tenant_from_the_registry` | black-box; kn-edge unit test |
| R21, C9, C15, C19 | `custom-hosts.spec.ts › an active host serves its tenant without the slug` (with and without the holder's slug), `custom-hosts.spec.ts › only the refresh path of the issuer answers on the host`, `custom-hosts.spec.ts › the shell's files and host.json are shared`; `kn_routes::tests::custom_host_attribute_validates_literal_first_segments`, `kn_edge_core::routing::tests::custom_host_matching_steps` (table: explicit slug, shared, refresh with an issuer path, tenant, `none`, 3a), `…::the_slug_is_inserted_into_the_target`, `kn_core::domains::hooks::tests::reserved_first_segments_are_refused`, `kn_core::tenancy::tests::custom_host_segments_are_reserved` | black-box; kn-sdk-rust, kn-edge and kn-core unit tests |
| R22 | `custom-hosts.spec.ts › SNI must match Host` (needs `EDGE_TLS_URL`), `custom-hosts.spec.ts › the host gets a certificate from the CA`, `custom-hosts.spec.ts › a removed host stops routing`; `kn-edge` `proxy_it::tls_unknown_sni_fails_with_unrecognized_name`, `…::tls_plain_listener_misdirects_a_custom_host`, `…::tls_expired_certificate_is_never_presented`, `…::tls_cache_is_dropped_by_a_delivery`, `…::tls_stale_generation_is_not_cached`, `…::tls_key_reads_are_single_flight_and_spaced`, `…::tls_a_host_that_left_misdirects_on_an_open_connection`, `…::tls_sni_is_normalized` | black-box; kn-edge integration tests |
| R23 | `kn_edge_core::assertion::tests::hnid_on_custom_host_routes_only`; `kn_core::authz_it::owner_guest::hnid_never_rebinds_a_signed_in_caller` | kn-edge unit and kn-core DB tests |
| R24 | `custom-hosts.spec.ts › the shell's files and host.json are shared` | black-box |
| R25, C10 | `custom-hosts.spec.ts › an active host serves its tenant without the slug` (the platform's token works on the host) | black-box |
| R26 | `kn-shell src/boot/host.test.ts › custom-host mode drops the slug from page paths`, `…› the API base keeps the slug on the host's origin`, `…› a 404 keeps the path mode`, `…› a bad slug stops boot`, `…› a changed slug clears origin storage`; `src/auth/login.test.ts › the callback and token endpoint are on the custom host`, `src/auth/logout.test.ts › sign-out revokes on the host before end-session` | kn-shell unit tests (vitest) |
| R27 | `custom-hosts.spec.ts › the SPA accepts its callback on an active host only`; `kn_identity::oidc::redirect::tests::custom_host_needs_https_and_the_exact_path`, `…::another_tenants_host_is_refused`, `…::post_logout_hosts_only_for_origin_tenant_callback_clients` | black-box; kn-identity unit tests |
| R28 | `custom-hosts.spec.ts › the refresh cookie lives on the host` (redeem and refresh through the host: `Set-Cookie` `Path=/oauth2/`, `iss` the tenant's issuer); `kn_identity::it::hosts::token_origin_accepts_the_tenants_host`, `…::another_tenants_host_is_not_an_origin`, `…::cookie_path_follows_a_custom_forwarded_host_only` | black-box; kn-identity DB tests |
| R29, C12 | `custom-hosts.spec.ts › the sign-in page wears the host node's brand` (needs p9/08 built); `kn_identity::it::hosts::host_node_is_kept_apart_from_the_hint`, `…::end_session_is_branded_by_the_post_logout_host` | black-box; kn-identity DB tests |
| R30 | `custom-hosts.spec.ts › the sign-in page wears the host node's brand` (a sibling's hint is ignored); `kn_identity::pages::branding::tests::branding_node_order` | black-box; kn-identity unit test |
| R31 | `custom-hosts.spec.ts › the host node prefers its own assignment` (redeemed through the host); `kn_identity::it::picker::host_node_orders_the_picker`, `…::the_hint_never_picks` | black-box; kn-identity DB tests |
| R32 | `kn_core::authz_it::owner_guest::hnid_never_places_a_signed_in_create` | kn-core DB test |
| R33 | `kn_core::authz_it::owner_guest::a_guest_on_a_custom_host_binds_at_the_host_node`, `…::a_suspended_host_node_answers_401`, `…::a_platform_guest_stays_at_the_root`; `scan::root_bindings` lists the guest label | kn-core DB tests and scan |
| R34, C13 | kn-notify `worker::tests::from_address_at_the_messages_node`, `…::the_platform_relay_keeps_its_address`, `settings::tests::relay_from_address_takes_the_org_node_scope` | kn-notify DB and unit tests |
| R35 | `domains.spec.ts › another tenant's domain is not found` (needs tenant B), R3's and R20's tenant B cases | black-box |
| R37 | `kn_core::domains_it::a_suspended_tenant_orders_nothing`, `…::decommission_releases_and_deletes_before_nodes` (body `authz_it::sandboxes`); `kn-migrate-from-kelta` `domains::tests::imports_as_pending_with_new_tokens` | kn-core DB tests; kn-migrate unit test |
| R36 | `kn_core::domains_it::every_transition_audits_once`, `…::taken_over_is_audited_to_the_loser_only` | kn-core DB tests |
| C1 | R3's and R7's tests | black-box |
| C7 | `custom-hosts.spec.ts › the refresh cookie lives on the host` (`iss`); `kn_edge_core::jwt::tests::a_custom_host_issuer_is_refused` | black-box; kn-edge unit test |
| C8 | R21's and R26's tests | — |
| C11 | `core_tenancy::domains::proof::tests::machine_is_generic` | kn-core unit test |
| C14 | `kn_edge_core::pipeline::tests::an_unknown_host_resolves_as_today` | kn-edge unit test |

## 7. Contracts touched

kn-protocol, in the implementation PR:

- `openapi/core/org-node-domains.yaml` (new): `/api/org-node-domains[/{id}]` and
  `/api/org-node-domain-checks[/{id}]`, with `x-kn-agent` (reads `allow`, writes `plan`). Its
  schemas `schemas/core/org-node-domain.v1.schema.json` and `org-node-domain-check.v1.schema.json`.
- `openapi/internal/custom-hosts.yaml` (new): R17's and R18's routes, the certificate route
  with its `Kn-System-Call` requirement (`sub` `kn-edge`). Its schemas
  `schemas/internal/custom-host.v1`, `custom-host-certificate.v1` (the key marked
  `x-kn-secret: true`) and `acme-challenge.v1`.
- `asyncapi`: the platform resource `custom-hosts` of `kn.config.<resource>.changed` (R18).
- `schemas/internal/edge-route.v1.schema.json` (kn-routes): `customHosts` (R21). Its validation,
  on literal first segments, is in `kn-routes`.
- `schemas/internal/kn-assertion.v1.schema.json` (kn-sdk-rust's signing crate): the optional claim
  `hnid` (R23).
- `errors.yaml`: `MISDIRECTED_REQUEST` (421), and the field codes `invalidHost`, `reservedHost`
  and `reservedPath`.
- `modules/kn-edge/package/routes.json`: `edge.custom-host`, and `customHosts: shared` on
  `edge.robots` (R21, R24).
- `modules/kn-shell/package/routes.json`: `customHosts: shared` on `shell.assets` (R21).
- `modules/kn-identity/package/routes.json`: the new routes `identity.token` and
  `identity.revoke`, `customHosts: refresh` (R21).
- `modules/kn-edge/package/platform/setting-definitions.json`: the `edge.*` settings of §3.
- `modules/kn-notify/package/platform/setting-definitions.json`: `notify.relay.from-address`'s
  scopes (R34).
- `openapi/identity/oidc.yaml`: the redirect-rule, origin and refresh-cookie notes (R27, R28).

kn-sdk-web needs no change: on a custom host its base URL keeps the slug (R26, C19).

kn-core's own package: `metadata/system/collections/org-node-domains.json` and
`org-node-domain-checks.json`, the permission `MANAGE_DOMAINS` (System Administrator holds it), the
settings of §3, and the job types `domain-checks`, `domain-certificates`,
`domain-certificate-revocation`, `custom-host-released` and `custom-host-certificate`.

## 8. Docs to update

In the implementation PR:

- `.github/security-paths.yaml` (spec p9/10), then `scripts/codeowners.py`. New entries:
  - `/kn-core/crates/core-tenancy/src/domains/`: the proof, the claim across tenants, the ACME
    client and the certificate keys.
  - `/kn-core/metadata/system/collections/org-node-domains.json` and
    `org-node-domain-checks.json`: who adds a host that changes the tenant's redirect URIs.
  - `/kn-protocol/openapi/internal/custom-hosts.yaml` and its schemas, and
    `/kn-protocol/openapi/core/org-node-domains.yaml`.
  - `/kn-protocol/schemas/internal/edge-route.v1.schema.json` and
    `/kn-protocol/schemas/internal/kn-assertion.v1.schema.json`: `customHosts` decides what a
    custom host exposes, and `hnid` binds a guest.
  - `/kn-protocol/modules/kn-edge/package/routes.json`, `/kn-protocol/modules/kn-shell/package/routes.json`
    and `/kn-protocol/modules/kn-identity/package/routes.json`: their `customHosts` values.
  - `/compose/overlays/domains.yaml` and Pebble's test CA material: a test CA, like the existing
    test CAs.
  - Already listed: kn-edge, kn-identity and kn-notify whole; kn-core's
    `/kn-core/crates/kn-core/src/internal/` (R17 and R18 go there); kn-shell's `src/boot/` and
    `src/auth/`; `kn-routes`, the assertion signer, `core-vault`, `core-authz` (the guest's
    binding).
- kn-edge `CLAUDE.md` and `docs/operations.md`: the TLS listener, `KN_EDGE_TLS_PORT`, the Traefik
  passthrough rule, the host registry and `421`. `docs/routes.md`: `customHosts`.
- kn-core `CLAUDE.md`, `docs/schema.md`, and a runbook `docs/runbooks/custom-domains.md`: the ACME
  settings, the CA's terms, the account key, and what lapse and takeover look like.
- kn-identity `.claude/docs/`: the redirect rule, origins, `host_node`, the branding order.
- kn-shell `CLAUDE.md`: custom-host mode.
- kn-notify `CLAUDE.md`: the From address at a node.
- `.claude/docs/stacks.md`: the `domains` overlay (Pebble, `pebble-challtestsrv` as the DNS
  stand-in, the edge's TLS port). Its fixtures set `domains.dns.resolvers` to the stand-in, the
  `domains.acme.*` settings to Pebble, and `domains.takeover.confirm-seconds` to a few seconds,
  so the takeover case runs in under a minute.
- [`../p1/10-edge.md`](../p1/10-edge.md) Q9 and Matching (a pointer to R21's custom-host steps), and
  [`../p1/09a-identity-core.md`](../p1/09a-identity-core.md) redirect rules: a pointer to this
  spec. [`03-data-plane-enforcement.md`](03-data-plane-enforcement.md) R38 and
  [`08-node-settings-and-branding.md`](08-node-settings-and-branding.md) R15: a pointer to R33 and
  R30. 08's §4 row for the From address already points here (R34).
- `acceptance/org-tree/README.md` and `.claude/docs/acceptance.md`.
- `inventory/features.yaml`: `core.tenancy.custom-domains` and `edge.custom-domain-routing` turn
  green, with the tests above. Their notes name Kelta Next's routes; `owns` keeps the reference's items as history (`inventory/README.md`).
- [`README.md`](README.md): slice 10's row.
- This status line.

## 9. Reviewer bot

Security slice. The reviewer bot reviewed this spec and its cases at `53954718b`. That commit
merged as the draft (#1038), and the findings are posted there. It found 2 blockers, 12 major,
14 minor and 6 nits. Each is answered below; the follow-up PR that records Craig's §5 decisions
carries the changes. "Accepted" means the spec or the cases changed as named.

| # | Finding | Disposition |
|---|---|---|
| 1 | Blocker: any `KN_INTERNAL_TOKEN` holder can read every TLS key (R18) | Accepted. The certificate route also needs a `Kn-System-Call` from kn-edge (`sub` `kn-edge`, `aud` the route, signed with its assertion key, as p5/03). It answers with `no-store`, its body is never logged, and the audit names the call's `jti`. Test `…::certificate_needs_the_edges_system_call`. |
| 2 | Blocker: matching on a custom host is undefined; `none` and the validation contradict R26 and the cases (R21) | Accepted. R21 now gives the matching steps: no base selection, the explicit slug, `shared` and `refresh` by literal first segment, then base-root tenant routes with `/{slug}` implied; `none` routes are never candidates. Validation compares literal first segments. `/` and every page reach `shell.pages`. Discovery and authorize reach the shell's not-found page, never kn-identity, and case h4 asserts exactly that. |
| 3 | Major: JSON:API links, kn-sdk-web and module UIs need `/{slug}` | Accepted, by a different fix. The holder's slug may stay in the path on its own host (R21 step 2, C19), and the shell keeps its API base at `https://<host>/{slug}/api` (R26). Page paths in the address bar drop the slug. kn-sdk-web needs no change (§7). Case h2 now expects `200` with the slug. |
| 4 | Major: the refresh cookie's path and clearing on a custom host | Accepted. kn-identity reads `X-Forwarded-Host`, which the edge always replaces, and on an `ACTIVE` custom host of the issuer's tenant sets the cookie with `Path=/oauth2/` and no `Domain` (R28). Sign-out revokes on the host before end-session (R26). New case `the refresh cookie lives on the host` redeems and refreshes through the host and checks the cookie and `iss`. |
| 5 | Major: rule 4, tenant rows read and written across tenants in a `PlatformTx` | Accepted. The new platform table `custom_host` holds only the routing facts and is the one source of routing (R12, C18). The claim, release and move write it in labelled `PlatformTx`s, and every tenant row changes only in its own `TenantTx`. A takeover lapses the loser through the job `custom-host-released`. The registry routes read only platform tables, and the job reconciles status. No rule 4 amendment is needed. |
| 6 | Major: where the keys sit in the vault, and a double account | Accepted. The keys are platform credentials in the vault's platform envelope (slots `kn-core/acme-account-key`, `kn-core/custom-host-tls-key`), with no tenant scope, never listed or usable by a flow. The account is created under an advisory lock (R15). |
| 7 | Major: a takeover rests on one unauthenticated DNS answer | Accepted, except DNSSEC. A check asks every resolver, and answers that differ are `DNS_ERROR`. A truncated UDP answer is retried over TCP. Names are absolute. A takeover needs a second check at least `domains.takeover.confirm-seconds` later (`TAKEOVER_PENDING`), and the holder's proof seen again cancels it (R10, R12). DNSSEC validation is the configured resolver's job (a validating resolver in `domains.dns.resolvers`), not a second validator in core. |
| 8 | Major: an order outlives lapse, takeover or delete | Accepted. Each order is bound to the host's `generation`, a certificate is stored only for the current one, otherwise its key is deleted and revoked, and a release ends the open order. R17 answers only the current generation (R15, R17). |
| 9 | Major: no tenant lifecycle | Accepted. New R37 covers suspension, decommission (domains released before nodes), sandbox copies (none) and migration (`PENDING`, new tokens). |
| 10 | Major: the 10 s negative cache lets anyone block issuance | Accepted. The challenge digest is read on each `acme-tls/1` handshake, single-flight, and never cached (R22). |
| 11 | Major: `xn--zz-${RUN}` is sometimes a valid A-label | Accepted. The case uses `xn--a`, which decodes to U+0080, a disallowed control character in every run. The run id is in another label. |
| 12 | Major: the TLS helpers reuse sockets, read the peer late, and count a refused connection as no certificate | Accepted. `agent: false`, the peer certificate read on `secureConnect`, and `handshake()` returns `refused` only for a TLS alert and throws for anything else. |
| 13 | Major: the suite exhausts the recommended quota | Accepted. `checkDomainHeadroom` in `beforeAll` fails at once with the reason when either quota leaves fewer than 70; the README says so. |
| 14 | Major: does a scheduled check count toward the throttle? | Accepted. Only API checks count, and the job skips a row checked within the interval (R11, R13). `checkUntil` waits out a `429` without counting it. |
| 15 | §8 misses security paths | Accepted. Added the three `routes.json`, `edge-route.v1`, `kn-assertion.v1` and `org-node-domain-checks.json`; named kn-core's `src/internal/` and kn-shell's `src/boot/` as already listed. |
| 16 | §7 schema paths are wrong or missing | Accepted. Corrected the paths; added kn-identity's two new routes, kn-shell's route, kn-edge's setting definitions, and why kn-sdk-web needs no change. |
| 17 | Changing the challenge label renames every proof | Accepted. The record name is fixed on the row at add (R9, `record_name`). |
| 18 | Rule 8: missing timeouts, an unbounded check, a revocation lost on a crash | Accepted. `edge.custom-hosts.read-timeout-ms` for the edge's reads; kn-identity's internal client timeout; `domains.check.deadline-ms` for a whole check; revocation is a job enqueued in the release's transaction, with retries (R6, R10, R19). |
| 19 | Rule 3: the certificate cache | Accepted. Single-flight reads, an insert only at the registry's current generation, and one key read per host per `edge.tls.key-read-min-interval-seconds` (R22). |
| 20 | R2 reserves too little | Mostly accepted. Reserved: `domains.routing-target` and the special-use names; the claim applies R2 again; a host that becomes reserved lapses (`reserved`). Declined: client redirect and CORS origins, since a tenant's own client may rightly use its custom host. `test` and `example` stay allowed for test stacks and docs. |
| 21 | R22 edge cases and the acceptor | Accepted. SNI normalized as `Host`; `X-Forwarded-Proto` is the listener's scheme; `421` on an open connection whose host has left; issuance needs `KN_EDGE_TLS_PORT` (R15). The acceptor is named (tokio-rustls `LazyConfigAcceptor` behind the PROXY wrapper). |
| 22 | The post-logout rule is too wide | Accepted. Only clients whose redirect rule is `origin-tenant-callback` gain custom-host post-logout URIs (R27). |
| 23 | R34 contradicts 08 §5 Q4's premise | Accepted. Craig decided Q3 here. R34 says it replaces 08's premise (the tenant's relay verifies its senders), and 08's §4 row now points to R34. |
| 24 | Browser storage outlives a takeover | Accepted. The shell clears origin storage when `host.json` names a different slug (R26). |
| 25 | A check naming another tenant's domain is unspecified; the case's comment claims a PATCH it does not send | Accepted. `400 reference` at `/data/relationships/domain` (R11, R35); the case asserts it and now sends the PATCH. |
| 26 | `test.setTimeout` lowers the suite's 300 s | Accepted. The active-host cases use `300_000 + CERT_BOUND_MS`. |
| 27 | Test-map gaps | Accepted. `view_setup_reads_domains` (R4, DB test: no suite token holds only `VIEW_SETUP`); the removal case checks the checks go; R33 stays DB tests (a guest needs p2/25's grants, which the suite does not set up); `iss` through the host is in the new refresh-cookie case. |
| 28 | h11 redeems on the issuer host | Accepted. It redeems through `https://<host>/oauth2/token`. |
| 29 | Nit: hardcoded values | Accepted for the history size, the backoff and the test spacing (`domains.check.history-size`, `domains.acme.backoff-*`, `CHECK_SPACING_MS`). The 10 s cache is gone (finding 10). Declined for the page size: 500 is the internal contract's page size, a protocol constant like the other internal routes'. |
| 30 | Nit: how the Public Suffix List is refreshed | Accepted in R2: it is the `psl` crate's data, updated with that dependency, and `domains.reserved-suffixes` covers an urgent addition without a deploy. |
| 31 | Nit: `host.json` and rule 2 | Accepted. R24 says it is a static UI file, like `config.json`. |
| 32 | Nit: the quota case counts one page of rows | Accepted. It reads `meta.usage`. |
| 33 | Nit: inventory `status: complete` | Declined. That field copies the reference's own `status.md` (`inventory/README.md`); the stub provisioner is recorded in this spec's header and the row's notes. |
| 34 | Nit: the empty host, `--` labels, and a CHECK on `lapsed_reason` | Accepted. Empty is `400 required`; a `--` label that is not a valid A-label is `invalidHost` (R1); the shape has `CHECK ((status = 'LAPSED') = (lapsed_reason IS NOT NULL))`. |
