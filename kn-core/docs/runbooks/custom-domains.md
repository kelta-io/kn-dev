# Runbook: custom domains

A tenant adds a host to a node of its org tree (`org-node-domains`, kn-dev spec p9/10). The row is
`PENDING` until a DNS check finds its proof, a TXT record `<domains.challenge.label>.<host>` with
the value the row's `verification.recordValue` shows. A match claims the host in the platform
table `custom_host`, the only source of routing: kn-edge and kn-identity read it through
`GET /internal/custom-hosts` and follow `kn.config.custom-hosts.changed`. The row then turns
`ACTIVE`. A row whose proof stays missing past `domains.lapse-after-hours`, or whose host another
tenant took over (R12), turns `LAPSED` and releases the host first.

Run the queries below as `kn_platform` (or a superuser) on the primary: `custom_host`,
`custom_host_certificate` and `custom_host_revocation` have no policy, and a tenant's rows need a
transaction that binds it.

## Before the first domain

Set, as platform settings (`kn config` or `/api/admin/setting-values`):

| Setting | Why |
|---|---|
| `domains.dns.resolvers` | the resolvers every check asks (`host` or `host:port`). Empty: every check is `DNS_ERROR`, which never lapses a row. Ask at least two, on different networks: a host moves only when every resolver agrees. |
| `domains.routing-target` | the CNAME target the add's `routing.cnameTarget` shows customers. |
| `domains.reserved-suffixes` | hosts the platform keeps (its own domains). The hosts of `platform.public-base-url`, `platform.ui-base-url`, the routing target and the issuer are always reserved. |
| `domains.acme.directory-url`, `domains.acme.terms-of-service-agreed` | the CA's ACME directory (`https`) and the operator's agreement to its terms (below). Until both are set no certificate is ordered and every domain shows `certificate.status` `NONE`. |
| `domains.acme.contact` | the account's `mailto:` contacts, sent once when the account is created. |

The quotas `quota.max-custom-domains` and `quota.custom-domain-adds-per-day` are `0` on the
`FREE` tier: a tenant on it cannot add a domain.

## A domain that stays PENDING

1. Read the row's last checks: `GET /{slug}/api/org-node-domain-checks?filter[domain]=<id>`.
   - `RECORD_MISSING`: the TXT record is not published, or not yet visible to the resolvers.
     Ask the customer to check `dig TXT <recordName>` against each configured resolver.
   - `DNS_ERROR`: a resolver timed out or answered an error. Check `domains.dns.resolvers`,
     `domains.dns.timeout-ms` and the network path from the core pods.
   - `IN_USE`: another domain holds the host and its proof is still published. Nothing names the
     holder to the tenant. Find it: `SELECT tenant_id, domain_id FROM custom_host WHERE host = '<host>'`.
   - `TAKEOVER_PENDING`: the holder's proof is gone and this domain's is present. The host moves
     on a check at least `domains.takeover.confirm-seconds` later.
2. A customer may ask for a check now: `POST /{slug}/api/org-node-domain-checks` (at most one per
   `domains.check.min-interval-seconds` per domain; `429` with `Retry-After` otherwise).
3. A `PENDING` row older than `domains.pending-ttl-hours` is deleted by the job
   `core.domain-checks` (audited `org-node-domain.expired`).

## A row whose status disagrees with the registry

`core.domain-checks` (every five minutes, per tenant) reconciles each row with `custom_host`: an
`ACTIVE` row that holds nothing lapses (`taken-over`), a row that holds its host turns `ACTIVE`,
and a holding whose node differs from the row's follows the row. To force it, run the scheduled
job `domain-checks` now (`POST /{slug}/api/job-runs`, the job's `run now`).

## Releasing a host by hand

Delete the row through the API (`DELETE /{slug}/api/org-node-domains/{id}`): the release runs
first, in the labelled `PlatformTx` `custom-host release`, removes the certificate's key from the
vault and emits `kn.config.custom-hosts.changed`. Never delete a `custom_host` row in SQL: the
edge would keep serving the host until its next full reload, and the key would stay in the vault.

## A tenant's lifecycle

- A suspended tenant's hosts answer as its slug does, and its domain jobs check nothing.
- A decommission (`tenants.status` `DECOMMISSIONED`) releases every host the tenant holds and
  deletes its domains before the status commits.
- A sandbox copy carries no domain.

## Certificates (ACME)

Core orders each held host's certificate from the CA of `domains.acme.directory-url` (RFC 8555),
for exactly the host, with `tls-alpn-01` only (RFC 8737): kn-edge answers the challenge from
`GET /internal/custom-hosts/{host}/acme-challenge`, and core tells the CA the challenge is ready
only after that route serves it. A host that turns `ACTIVE` is ordered at once: the same transaction
queues `core.custom-host-certificate`, due `domains.acme.activation-delay-seconds` (10) later, so the
edge knows the host before the CA validates. Raise it where the edge is slow to take a change. Every
request to the CA carries `User-Agent: kelta-next-acme`. Two scheduled jobs, per tenant: `core.domain-certificates` (every five
minutes: retries, renewals, any first order the activation's job missed, the tenant row's
`certificate`) and
`core.domain-certificate-revocation` (every ten: revocations and abandoned authorizations).

**The CA's terms.** Setting `domains.acme.terms-of-service-agreed` to `true` is the operator's
agreement to the terms the directory's `meta.termsOfService` names; core sends it once, when it
creates the account. Read them before you set it. A new directory URL is a new account.

**The account key** is created on the first order for a directory, under an advisory lock, and kept
sealed in `acme_account` (vault slot `kn-core/acme-account-key`, `docs/vault.md`). Deleting the
row makes core create a new account on the next order; the old account's certificates stay valid
but can then be revoked only by their own key.

**Outbound.** Every ACME call goes through kn-egress with the `net.egress.*` policy, bounded by
`domains.acme.http-timeout-ms`, each order by `domains.acme.order-timeout-seconds`. Core refuses any
URL off the directory's origin. A private CA (Pebble in the test stacks) needs its root in
`KN_DOMAINS_ACME_CA_FILE` (PEM), read at startup; unset, the webpki roots.

| Setting | Effect |
|---|---|
| `domains.acme.renew-before-days` | renew this long before `notAfter` when the CA serves no renewal window (ARI, RFC 9773); with ARI, renew from the window's start |
| `domains.acme.max-orders-per-hour` | the platform-wide cap; past it orders wait for the next run (`acme_order_start` counts them) |
| `domains.acme.backoff-initial-minutes`, `domains.acme.backoff-max-hours` | after a failed order the host waits, doubling to the maximum |
| `domains.acme.revocation-attempts` | after this many failed revocations the job audits `domain-certificate.revocation-failed` and drops it |

**A certificate that stays `PENDING` or `FAILED`.** The tenant row's `certificate.errorType` and
`errorDetail` name the CA's problem. Find the host's order:

```sql
SELECT generation, status, not_after, attempts, error_type, next_attempt_at, order_generation,
       order_started_at, challenge_digest IS NOT NULL AS waiting_on_challenge
FROM custom_host_certificate WHERE host = '<host>';
```

`waiting_on_challenge` long after `order_started_at`: the CA cannot reach kn-edge on 443 for the
host (DNS, a proxy in front that terminates TLS, a firewall). `urn:kn:acme:timeout`: the CA did not
answer in time. To retry at once, clear the backoff:
`UPDATE custom_host_certificate SET next_attempt_at = now() WHERE host = '<host>';`.
A failed renewal keeps serving the stored chain until its `notAfter`.

**Revocations.** A release or a takeover deletes the host's keys at once and queues its chain
(and any open authorization) in `custom_host_revocation`; the revocation job revokes with reason
`cessationOfOperation`. A row that keeps failing is in that table with its `attempts`.

## Email domains (kn-dev spec p9/09)

A tenant proves a mail domain for a node of its tree (`org-node-email-domains`, setup page
`core.email-domains`) so that a provider bound to that node (or above it) may sign its people in
and provision them there. The proof, the resolvers, the clocks and the grace are the custom
domains' above; the job `core.domain-checks` walks both collections. What differs:

- An email domain is unique per tenant only. Two tenants may both hold `example.com` `ACTIVE`;
  nothing is claimed in a platform table, and there is no takeover or `taken-over` lapse.
- The checks' log is `GET /{slug}/api/org-node-email-domain-checks?filter[domain]=<id>`; a check
  now is `POST /{slug}/api/org-node-email-domain-checks`.
- A lapsed or removed domain fails the next sign-in through a node-bound provider with reason
  `email-domain-not-verified` (audit `sign-in.failed`), and its JIT create with `409
  PROVISIONING_DOMAIN_NOT_VERIFIED`. Restore the TXT record and run a check.
- The quotas are `quota.max-email-domains` and `quota.email-domain-adds-per-day`.
- Inspect a tenant's rows as `kn_platform`:
  `SELECT domain, org_node_id, sign_in_method, status, lapsed_reason, last_check_result FROM org_node_email_domain WHERE tenant_id = '<id>'`.
- A decommission deletes the tenant's email domains, node setting values, node-bound methods and
  node-bound providers before its nodes; a sandbox copy carries none of them.
