# NATS KV buckets

Four buckets, one per kind of state, so a flood of anonymous authorization requests fills only
`KN_IDENTITY_PENDING`. NATS ≥ 2.11 (`allow_msg_ttl`), history 1, file storage. Keys hold hashes,
never a raw id, code or token. `kn migrate`'s `provision-identity-buckets` step creates them;
`serve`'s `bucket check` keeps the process not ready until they exist.

| Bucket | Key | Per-key TTL | `max_age` | `max_bytes` |
|---|---|---|---|---|
| `KN_IDENTITY_PENDING` | `p.<sha256(request id)>` | `identity.authorize.pending-ttl-seconds` | 3600 s | 64 MiB |
| `KN_IDENTITY_CODES` | `c.<sha256(code)>` | 300 s issued; the client's longest token lifetime once redeemed | 86400 s | 64 MiB |
| `KN_IDENTITY_SESSIONS` | `u.<tenantId>.<userId>.<sha256(id)>` | `identity.session.max-age-seconds` | 2592000 s | 256 MiB |
| `KN_IDENTITY_TICKETS` | `t.<sha256(ticket)>` (change), `l.<sha256(ticket)>` (sign-out) | `identity.authorize.pending-ttl-seconds` | 3600 s | 64 MiB |

A ticket (spec p1/09b → Forced change at sign-in) holds the tenant, the user, the login, the
pending request its sign-in took, the browser binding and `expiresAt`; it is taken (purged at
the revision read) in the transaction of the change, after the guarded write. Its size bound is
`identity.authorize.max-request-bytes` plus the pending and ticket overheads.

A sign-out ticket (spec p1/09b → Sign-out confirmation, P4/C20) holds the tenant, the browser
binding, `client_id`, the checked post-logout URI, `state` and `expiresAt`; the confirmation's
post takes it at the revision read before it ends the browser's session. Its size bound is
`identity.authorize.max-request-bytes` plus the ticket overhead.

`max_bytes` is the platform value of `identity.stream.<slug>.max-bytes` (spec p1/09a §9 item 2).
`provision-identity-buckets` runs before core serves the settings API, so it reads core's settings
tables with core's job reader (`core_settings::layers::job_registry`, the one core's own
`provision-streams` uses); a key core does not hold answers the package default
(`settings::Values::of_registry`). Core installs kn-identity's definitions from its copy of the
package; a changed value applies at the next `kn migrate` (or `kn-identity migrate`).

Rules for every call (`store::kv`):

- **Expiry is in the value.** Every value carries `expiresAt`; a read past it is a miss. The NATS
  TTL is cleanup only.
- **Single use is a purge at the revision read** (`KV-Operation: PURGE`, `Nats-Rollup: sub`,
  `Nats-Expected-Last-Subject-Sequence`, a `Nats-TTL` on the marker), never a plain delete.
- **Code redemption** is a compare-and-swap publish with `Nats-Expected-Last-Subject-Sequence`
  and a new `Nats-TTL`; a wrong sequence means another request won.
- **Timeouts**: every call is bounded by `identity.kv.timeout-ms`. A failure or timeout answers
  `503` and never signs anyone in or issues a token.
- KV writes are the protocol's own ephemeral state: written directly, not through the outbox.

## Native sign-in keys (kn-dev spec p8/03)

- `KN_IDENTITY_CHALLENGES` `p.<sha256(jti)>`: a DPoP proof's `jti`, taken once (create, never
  update), TTL `identity.dpop.proof-max-age-seconds` plus the clock skew. A KV failure is `503`
  and spends nothing.
- `KN_IDENTITY_PENDING` `dc.<sha256(device_code)>` (the device authorization: client, scope,
  `dpop_jkt`, state, the deciding user, the last poll), `uc.<sha256(normalized user code)>` (a
  pointer to it), both with TTL `identity.device-code.ttl-seconds`; `da.<tenant>.<user>`, the
  failed approvals in `identity.device-code.failure-window-seconds`. Every change is a
  compare-and-swap on the entry's revision (`.claude/docs/native.md`).
