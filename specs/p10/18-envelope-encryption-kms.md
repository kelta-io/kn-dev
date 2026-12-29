# P10.18 — Envelope encryption with an external KMS: per-tenant data keys, rotation, revoke

> **Amended by [p6/17](../p6/17-form-documents.md) R31 (2026-12-28):** R5, R24, R26, R30: the fixed purpose `documents` and its sealed form columns.
> **Status:** 🟢 Built (2026-12-16): the key hierarchy, v2 envelopes, DB directory, KMS adapter,
> cache and broadcast, jobs, operator commands, the stand-in, the HTTP admin API (`data-keys`,
> `data-key-actions`, R27-R32), the event-type contracts, the compose overlay and the acceptance
> cases. Not emitted yet (catalog and contract only): `data-key.provider-denied`,
> `key-provider.unavailable` and `key-provider.recovered`; the breaker's state is the
> `kn_kms_breaker_state` metric meanwhile. Earlier: ⚪ Draft (2026-12-15). Security slice: it changesSecurity slice: it changes the keys behind every protected
> value, the vault, the module signing keys and the custom-host certificate keys, and adds a trust
> dependency on an external system. Craig reviews the spec; the reviewer bot reviews it too.
> **Repos:** kn-core (`core-protection`, `core-vault`, `core-modules`, `core-jobs`, `kn-core`
> `protection/`), kn-protocol, kn-sdk-rust (`kn-audit` catalog), kn (the `protection` commands),
> compose (a KMS stand-in), kn-dev (acceptance, inventory) · **Extractor session:** the session
> that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature: today's Kelta has one `KELTA_ENCRYPTION_KEY` per deployment
> and no key hierarchy. This spec reads Kelta Next's own code as of `origin/main` `2112f4cbd`:
> kn-core `crates/core-protection/src/{keys,envelope,vault,lib}.rs`,
> `crates/core-vault/src/seal.rs`, `crates/kn-core/src/protection.rs` and
> `protection/{module_keys,certificate_keys}.rs`, `docs/vault.md`, and specs p2/21 (field
> protection, Annex A–C), p3/05 (vault), p4/02 (module signing keys), p9/10 (custom hosts).

"Spec pN/NN" names another slice and its terms are used as defined there. A **field key ring** is
p2/21's `FieldKeys` (`KELTA_ENCRYPTION_KEY` and `KELTA_ENCRYPTION_KEY_PREVIOUS`). In this spec:

- **KMS**: a key management service that holds key-encryption keys and never releases them. Core
  asks it to generate, unwrap and re-wrap data keys. **KEK**: a key-encryption key held in a KMS,
  named by a `kekRef` string.
- **DEK**: a data-encryption key, 32 random bytes, one AES-256-GCM key. A DEK is stored only
  **wrapped** (encrypted by a KEK) in a row of the database. A DEK belongs to one **owner** (a
  tenant, or the platform) and one **purpose**.
- **purpose**: why a key exists. Core has two today: `field` (record fields, p2/21) and `vault`
  (credentials, p3/05), plus the platform's `module-signing` and `certificate` private keys, which
  p9/10 and p4/02 seal with the platform vault envelope. A purpose is a domain-separation label in
  code, not tenant data (§5 Q4).
- **provider**: the adapter core uses to reach a KEK: `local` (the ring, below) or `kms`.

## 1. Scope

Inventory rows: new `core.protection.envelope-kms`, `core.protection.data-key-rotation`,
`core.protection.tenant-key-revoke`.

**The jobs.** Today every protected value in every tenant is sealed under a key that is HKDF-derived
from one deployment-wide master in the environment (`core-protection::keys::tenant_key`, salt
`kn-core/field-protection/v1`, info the tenant id; the vault and the other sealed rows derive
their own domain from the same master). That gives per-tenant keys without per-tenant revocation:
an operator cannot cut one tenant off, cannot show an auditor that a key never leaves a hardware
boundary, cannot rotate without re-encrypting every value, and one leaked environment variable
opens every tenant's data. A tenant (and its auditor) needs:

1. the keys that seal its data to be wrapped by a key in an external KMS, one chain per tenant and
   purpose;
2. rotation that does not re-encrypt data when only the wrapping key changes;
3. a way to **revoke** a tenant's keys at once (reads and writes of its protected values stop) and,
   when the tenant leaves or a regulator demands it, to **destroy** them, so its ciphertext (and
   every backup of it) is unrecoverable;
4. a clear, bounded behavior when the KMS is down;
5. an audit trail of every key event, with no key bytes in it.

**What this slice makes work.**

1. A **key hierarchy**: a KEK (in the KMS, or the local ring) wraps per-owner, per-purpose DEKs
   (rows `data_key`, R1–R6); a DEK seals values (R7–R10).
2. A **provider port** with a `local` adapter (today's ring becomes the local KEK, so an install
   with no KMS still works) and a `kms` adapter that speaks a small documented HTTP protocol
   (R11–R14).
3. **Caching and failure behavior**: unwrapped DEKs live in a bounded per-pod cache; what happens
   past its life while the KMS is down is stated (R15–R20).
4. **Rotation** of the KEK (re-wrap DEKs, no value changes) and of the DEK (new key seals, old
   key only opens, a job re-seals values) (R21–R26).
5. **Revoke, restore and destroy** a tenant's keys (R27–R33).
6. **Audit and metrics** (R34–R36).

Part 1–2 are the foundation; 3–6 build on them. They ship together: nothing is in production, so
there is no expand/contract (§3 C1).

**Out of scope.** Searching or filtering on ciphertext (p2/21 R8 stands). Client-side encryption
where the platform never sees plaintext (the platform seals server-side: it must compute on values,
render them and send them). Per-field or per-subject keys (§5 Q4). A KMS-native signing operation
(p10/19 signs audit blocks with a platform key stored like the module signing keys). kn-identity's
own sealed rows and kn-notify's unsubscribe key stay on the ring (§5 Q5, §4).

**Gate suites moved:** none. Black-box cases in `acceptance/platform/tests/data-keys.spec.ts` and
`acceptance/api/tests/field-protection.spec.ts` (new cases), against a KMS stand-in (R44).

## 2. Behavior

### Key hierarchy and storage

| # | Rule |
|---|---|
| R1 | A **DEK** is 32 bytes from the CSPRNG (`aws-lc-rs`), generated by the provider's `generate` call (R11) and returned to core once as plaintext inside a `Secret<[u8; 32]>` (no `Serialize`, rule 5) beside its wrapped form. Core stores only the wrapped form. No DEK is ever derived from another key, from the tenant id or from a password. |
| R2 | Tenant DEKs live in the table `data_key` (tenant table, `tenant_isolation` forced RLS, spec p9/03 R38's scan list unchanged: it has no `org_node_id`). Columns: `id` (UUIDv7, the **DEK id**), `tenant_id`, `purpose` (`^[a-z][a-z0-9-]{0,31}$`), `state` (R3), `provider` (`local` or `kms`), `kek_ref` (text, the KEK that wrapped it), `wrapped` (bytea, at most 4096 bytes), `seal_count` (bigint, R23), `created_at`, `activated_at`, `retired_at`, `revoked_at`, `destroy_after`. Platform DEKs (the platform vault and the module and certificate keys) live in `platform_data_key`, the same columns without `tenant_id`, as `platform_credential_secret` mirrors `credential_secret` (p3/05). Only `kn_core::protection::keys` (new) names these tables in Rust; a test fails when any other source does (as `no_generic_read_selects_credential_secret` does for the vault). |
| R3 | `state` is one of `ACTIVE` (seals and opens), `DECRYPT_ONLY` (opens; set by a rotation, R22), `REVOKED` (neither; reversible, R27), `DESTROYED` (the wrapped bytes are gone; terminal, R30). Transitions are compare-and-set: `ACTIVE → DECRYPT_ONLY`, `ACTIVE or DECRYPT_ONLY → REVOKED`, `REVOKED → ACTIVE or DECRYPT_ONLY` (back to the state it had, `revoked_from`), `REVOKED → DESTROYED`. A tenant has **at most one `ACTIVE` DEK per purpose** (partial unique index `(tenant_id, purpose) WHERE state = 'ACTIVE'`; the platform's per purpose). |
| R4 | **Binding.** The wrap is bound to `{owner, purpose, DEK id}` as the KMS's *encryption context* (and, in the `local` adapter, as AEAD additional data). A wrapped DEK copied to another tenant's row, another purpose or another id does not unwrap (`unwrap` fails). The owner is the tenant UUID, or the literal `platform`. |
| R5 | **Creation.** A tenant's first `ACTIVE` DEK of a purpose is created when the tenant becomes `ACTIVE` (the tenant-create step, p1/06) for each purpose in code, and lazily before the first seal of a purpose that has none (a tenant created before this slice). Creation runs `generate` **outside any database transaction**, then inserts the row under `pg_advisory_xact_lock(hashtext('data-key'), hashtext(owner‖purpose))`; a concurrent creator that loses the lock reads the winner's row and discards its own key (the discarded wrapped DEK is never stored, and `generate` has no side effect a KMS cannot ignore). |
| R6 | Which KEK wraps a new DEK is the **setting** `protection.kek-ref` (platform, tier and tenant scope, `protected`, string 1–512 characters, seeded default `default`). `default` names the provider's own default KEK (for `local`: the ring's current master; for `kms`: the adapter's configured default). A tenant-scope value is how a tenant brings its own KEK (§5 Q1); the platform must hold permission to use it at the KMS, or `generate` fails (R17). Changing it does not touch existing DEKs: they keep their `kek_ref` until a KEK re-wrap (R21). |

### Sealing values

| # | Rule |
|---|---|
| R7 | **The envelopes change; what is sealed does not.** `KF` (field) and `KV` (vault) go to version 2: the 8-byte key id header member is replaced by the 16-byte **DEK id**, so the header is 31 bytes, and the DEK id is bound in the AAD exactly where the key id was (p2/21 Annex A; p3/05 C5). Everything else is as p2/21 R3, R18 and p3/05: AES-256-GCM, a fresh CSPRNG 12-byte nonce per seal, the 16-byte tag, the slot AAD (tenant, collection, record, field, part, storage type, codec version). The version-1 envelope and `FieldKeys::sealing_key`'s HKDF tenant key are removed (§3 C1, §4). |
| R8 | **Seal** picks the owner's `ACTIVE` DEK of the purpose from the cache (R15) and seals under it; a purpose with no `ACTIVE` DEK triggers R5. **Open** reads the DEK id from the envelope header and takes that DEK in any state but `REVOKED` or `DESTROYED`: the id picks the key, never a trial (as p2/21 R3). An id with no row is `unknown-key`; a row `REVOKED` is `key-revoked`; `DESTROYED` is `key-destroyed`. |
| R9 | **Failures stay per value** (p2/21 C11): an unreadable value is left out of the answer and named in `meta.unavailableFields`, now with the reason `key-unavailable` (the KMS did not answer, R17), `key-revoked` or `key-destroyed`, beside the existing reasons. The read is `200`. A list page, a record's edit form and a client in a retry loop are never taken down by one tenant's key state. |
| R10 | **Writes.** A write that must seal a value (an encrypted field is set, or the vault stores a secret) and cannot get its `ACTIVE` DEK is refused and commits nothing: `503 KEY_UNAVAILABLE` with `Retry-After` when the KMS did not answer within its deadline (R17, R18), `409 TENANT_KEY_REVOKED` when the tenant's DEK is `REVOKED` or `DESTROYED` (R29). A write that touches no protected field is never affected. |

### The provider port

| # | Rule |
|---|---|
| R11 | The port `KeyProvider` (kn-core `core-protection::provider`) has four operations, each a method with a deadline argument: `generate(kek_ref, context) -> {plaintext: Secret<[u8;32]>, wrapped}`, `unwrap(kek_ref, wrapped, context) -> Secret<[u8;32]>`, `rewrap(old_kek_ref, new_kek_ref, wrapped, context) -> wrapped` (the plaintext need not reach core when the KMS supports it; an adapter without it unwraps and wraps), and `check(kek_ref) -> {usable: bool, reason}` (used by status and by the revoke preview). Errors are a closed enum: `Unavailable` (timeout, connection, 5xx, breaker open), `Denied` (the KMS refuses this KEK for this caller: access revoked, key disabled), `NotFound`, `Invalid` (the context or bytes do not verify). No error holds key bytes or the wrapped value. |
| R12 | **The `local` adapter.** The KEK is `HKDF-SHA256(master, salt = "kn-core/kek/v1", info = kek_ref)` of the ring's master (`KELTA_ENCRYPTION_KEY` for `default`; a previous key opens, as today, picked by key id), wrap is AES-256-GCM with the R4 context as AAD and a fresh nonce. A `local` `kek_ref` other than `default` derives a different KEK from the same master (one master, many refs: enough to test revoke and rotation without a KMS). `local` is a supported production provider for an install with no KMS (§5 Q3); its trust is exactly today's (the environment variable), and the docs say so. |
| R13 | **The `kms` adapter speaks the KMS adapter protocol** (kn-protocol `openapi/external/kms-adapter.v1.yaml`, new; §5 Q2): `POST /v1/generate`, `POST /v1/unwrap`, `POST /v1/rewrap`, `GET /v1/keys/{kekRef}`, JSON bodies with Base64 members, the context as a flat string map, bearer-authenticated. A deployment runs an adapter (a sidecar, or a small service in front of its cloud KMS or its transit-style secrets engine) that translates to its KMS's own API. Core embeds no cloud SDK. It is not a JSON:API: rule 2 covers the platform's own `/api/**` routes, and this is an outbound integration contract whose OpenAPI document is the contract (rule 9). To confirm with Craig that rule 2 reads that way (§5 Q2). |
| R14 | **Bootstrap config** (rule 6): `KN_KEY_PROVIDER` (`local`, the default, or `kms`), and for `kms`: `KN_KMS_ENDPOINT` (an `https` URL; `http` only to a loopback host, refused otherwise at startup with exit `78`), `KN_KMS_TOKEN` (a `Secret`, the adapter's bearer token), `KN_KMS_CA_FILE` (optional extra trust root; goes through `kn-egress`, so the `net.egress.*` host rules and `KN_TLS_EXTRA_CA_FILE` apply). A `kms` install with a missing value refuses to start. The ring variables stay required (kn-identity and kn-notify still derive from them, §4); in `kms` mode core uses the ring only for `local`-wrapped DEKs that still exist, and warns once at startup when any remain. These are the only secrets needed before the vault is reachable (spec p1/04 Q14); no KEK, DEK or adapter token is a setting. |

### The DEK cache and the KMS being down

| # | Rule |
|---|---|
| R15 | **One per-pod cache** of unwrapped DEKs, keyed by DEK id, in `Secret`s (best-effort zeroized on eviction, as p2/21's crate doc says). It holds at most `protection.dek-cache.max-entries` keys (seeded 10 000, 100–1 000 000, platform scope), evicting the least recently used. An entry **expires** `protection.dek-cache.ttl-seconds` after it was unwrapped (seeded 300, 0–86 400; `0` means every use unwraps). A miss unwraps at the provider, **single-flight per DEK id**: concurrent misses on one id make one call. The cache is a derived cache, not a configuration registry: it never decides state, and every state decision reads the `data_key` row (rule 3 is met by R19's broadcast). |
| R16 | **No remote call under a lock.** A KMS call never runs while a database row lock or an open `TenantTx` that holds one is waiting on it. A read that needs a DEK not in the cache resolves it before its row is projected (an unwrap outside the transaction, with the deadline of R17), and the write pipeline resolves the `ACTIVE` DEK before it opens its `TenantTx`. (To confirm in the implementation: the response projection of a read runs after its transaction has ended; if any path projects inside one, it takes the cache-fill step first.) |
| R17 | **Every KMS call has a deadline** (rule 8): `kms.timeout-ms` (platform, seeded 2000, 100–30 000), and at most `kms.max-concurrent-calls` (seeded 16, 1–256) in flight per pod; a call past the cap waits at most the deadline for a slot and then fails as `Unavailable`. A circuit breaker opens after `kms.breaker.failures` (seeded 5) consecutive `Unavailable` results and half-opens after `kms.breaker.open-seconds` (seeded 15): while it is open every call fails at once as `Unavailable` without a request. |
| R18 | **Behavior while the KMS is `Unavailable`**, by what the request needs: (a) a DEK in the cache and not expired: **nothing changes**; (b) an expired entry: the unwrap is tried, and if it fails the entry **stays usable for `protection.dek-cache.stale-seconds`** past its expiry (seeded 900, 0–86 400; `0` disables serving stale), then is dropped: reads continue on a held key for a bounded time, never for ever; (c) no usable entry: a read leaves the value out with `key-unavailable` (R9), a write that must seal is `503 KEY_UNAVAILABLE` (R10), a vault read for a capability is `422 CREDENTIAL_UNAVAILABLE` (p3/05: the reason is internal, not new), and a flow step that reads a protected value fails as the read does. A pod **starts** with no KMS call: it needs the KMS only when a protected value is first met, so a KMS outage never stops a deploy or fails readiness (`/ready` stays as p1/10 defines it; the KMS state is a metric and an alert, R36, not a probe). |
| R19 | **Cache eviction is broadcast.** A state change of a DEK (R22, R27–R30) enqueues, through the outbox in the same transaction, `kn.inval.data-key.<tenantId>` on `KN_INVAL` (`{dekId, state}`; for the platform the tenant segment is `platform`), and each pod's handler evicts the entry (rule 3: the cache mutates only in the handler, and the writing pod's own eviction is additional). A pod that missed the message (a restart, `KN_INVAL`'s 5-minute retention) holds a stale entry for at most `protection.dek-cache.ttl-seconds`: that is the **revocation latency bound**, stated in the docs and shown in `GET /data-keys` (`cacheTtlSeconds`). A revoke (R27) additionally takes effect at once on the pod that wrote it, and the state read in R8 is the row, not the cache, on every **seal**; only an **open** can ride the cache for the TTL. (§5 Q6 asks whether an open should also read the state.) |
| R20 | **Reads of state are cheap.** The `ACTIVE` DEK id of an owner and purpose is cached too, with the same TTL, and re-read from the row on a `data-key` invalidation. Opening needs no state read (the id is in the header) except through R19's bound. |

### Rotation

| # | Rule |
|---|---|
| R21 | **KEK rotation** is a re-wrap of the DEK rows, not of values. Two causes: the KMS rotated its key material (most KMSs rotate behind a stable `kekRef` and need nothing from core, and `rewrap` can still be asked), or the setting `protection.kek-ref` changed. The job `core.protection.rewrap-keys` (core, tenant scope, `runsAs: system`, a seeded `scheduled-jobs` row `data-key-rewrap`, 04:11 UTC, `overlap: skip`; and `kn protection rewrap-keys`) walks every DEK row of every tenant whose `kek_ref` differs from the tenant's effective `protection.kek-ref`, calls `rewrap` (R11), and stores the new `wrapped` and `kek_ref` in one `TenantTx` per row, under the row lock, without touching a value or an event. It is idempotent and resumable; a failed row stays and is retried; it ends with a count of rows still on an old ref. |
| R22 | **DEK rotation.** A new `ACTIVE` DEK of a purpose is created (R5's path) and the previous becomes `DECRYPT_ONLY`, in one transaction under the R5 lock. Triggers: an operator action (R28), the setting `protection.dek.max-age-days` (seeded 365, `0` is never; the job `core.protection.rotate-keys`, seeded `scheduled-jobs` row `data-key-rotate`, 04:17 UTC, rotates a DEK older than that), and `protection.dek.max-seals` (seeded 1 073 741 824, 1 000 000–4 294 967 296: the AES-GCM random-nonce budget; R23). New writes seal under the new DEK at once; old values still open under their own DEK. |
| R23 | **The seal counter.** `seal_count` is the approximate number of seals under a DEK, maintained without a hot row: each pod counts seals per DEK in memory and adds its delta in one batched update per DEK every `protection.dek.count-flush-seconds` (seeded 30) and at shutdown. A crash can lose one flush interval's count, so the rotation threshold is half of the hard budget (the seeded default is 2^30 of the 2^32 bound; the maximum a tenant may set is the bound). The metric `kn_data_key_seals_total{purpose}` is exact per pod. |
| R24 | **Re-sealing values** onto the `ACTIVE` DEK is p2/21 Annex C's rewrap, now as the job `core.protection.rewrap-values` (core, tenant scope; seeded row `data-key-rewrap-values`, 04:23 UTC) and the operator command `kn protection rewrap --to-dek <id>`: the same batch walk (`FOR UPDATE SKIP LOCKED`, a `TenantTx` per batch, `updatedAt`, versions and events untouched, an unlocked count at the end, unopenable rows reported by id and reason and passed). It re-seals every row whose header DEK id is not the owner's `ACTIVE` DEK of that purpose, in the vault tables too. The `--to-kid` argument and the `KELTA_ENCRYPTION_KEY_PREVIOUS` runbook steps become the `local` KEK's rotation only (R25). |
| R25 | **The ring's own rotation (the `local` provider).** Rotating `KELTA_ENCRYPTION_KEY` is now a KEK rotation (R21): add the new master as current and the old as previous, run `core.protection.rewrap-keys` until no DEK is on the old master, then drop the old one. No value is re-encrypted, so the long rewrap of p2/21 Annex C step 5 shrinks to one row per tenant and purpose. The read-before-write rule and the "wrong key is quiet" alerting (`kn_field_open_failures_total{reason="unknown-key"}`) stay. |
| R26 | A DEK is **retired** (its wrapped bytes deleted, state `DESTROYED` with no revoke first) only by an operator action (R30) and only when `kn protection status` shows no row under it (the status walk now groups by DEK id). Retiring a `DECRYPT_ONLY` DEK that still has rows is `409 DATA_KEY_IN_USE` with the count. |

### Revoke, restore and destroy

| # | Rule |
|---|---|
| R27 | **Revoke.** `POST /{slug}/api/admin/data-key-actions` with `action: revoke` and an optional `purpose` (omitted: every purpose of that tenant) sets the tenant's DEKs `REVOKED` in one transaction, enqueues R19's broadcast per DEK, and audits (R34). From the commit on, no seal succeeds for the tenant (R10) and no open succeeds past R19's bound; reads degrade per value (R9); the tenant's flows, search and every non-protected path keep working. Revoke does **not** delete anything. It is idempotent. |
| R28 | **The other actions** are `rotate` (R22, one purpose or all), `restore` (R3's `REVOKED →` previous state; refused `409 DATA_KEY_DESTROYED` when destroyed; it first calls `check` and refuses `409 KEY_PROVIDER_REFUSES` if the KMS no longer allows the KEK), and `rewrap-keys` (R21 for this tenant now). An action is a record of the resource `data-key-actions` (a log collection, kind `log`, platform-tier route, `201` with the finished row: `action`, `purpose`, `tenant`, `status` `DONE`/`FAILED`, `errorCode`, `actor`, `createdAt`, and counts of keys changed). It is never updated or deleted. |
| R29 | **Revoke at the KMS** (the tenant's own lever when it brought its KEK, §5 Q1): when the KMS refuses a tenant's KEK (`Denied`), every unwrap of that tenant's DEKs fails the same way; core treats `Denied` and `NotFound` as **`key-revoked`** (not `key-unavailable`), writes get `409 TENANT_KEY_REVOKED`, and the first such result per DEK per hour is audited `data-key.provider-denied`. It is the same observable state as R27 and ends when the KMS grants again and the cache entry expires; the row's `state` is not changed by the KMS (core does not guess). |
| R30 | **Destroy** (`action: destroy`, crypto-shredding): allowed only for a DEK `REVOKED` at least `protection.destroy.min-revoked-days` ago (seeded 7, 0–365, platform scope, `protected`), with `confirmDekIds` listing exactly the ids to destroy (a stale list is `409 CONFIRMATION_MISMATCH`). It deletes the `wrapped` bytes (set to an empty `bytea`, state `DESTROYED`, `destroyed_at`) in one transaction and broadcasts R19. It is **irreversible** and says so in the action's `detail`. After it every value sealed under that DEK is unrecoverable, in the database and in every backup, replica and export of it. Values under an unlisted DEK of the tenant are untouched. |
| R31 | **Who may.** Every action needs a platform admin (kn-core's platform-admin gate, as `/admin/platform-credentials`, p3/05 C11) **on a signed-in session**: the routes are tagged `session-only` and `root-only` (spec p9/04), core refuses anything but `amr: oidc` again, a PAT, a delegated, a service or an app token is `403`. Reads (`GET /{slug}/api/admin/data-keys`) need the same admin and are not session-only. Agent tier `never`, reason `refused` (a key action is a person's act, spec p8/04 R4). A tenant admin has no route here (§5 Q7). |
| R32 | **`GET /{slug}/api/admin/data-keys`** (JSON:API, read-only collection `data-keys`) lists a tenant's DEKs: `purpose`, `state`, `provider`, `kekRef`, `createdAt`, `activatedAt`, `revokedAt`, `destroyAfter`, `sealCount`, `cacheTtlSeconds`, and the relationship-free `id`. It never serves `wrapped` or any key byte (`Secret`, no `Serialize`). Filter by `purpose` and `state`. |
| R33 | **Tenant lifecycle.** A tenant moving to `DECOMMISSIONED` (p1/06 C4) does not destroy keys by itself (data may be restored); a platform admin runs `revoke` then `destroy` as part of decommissioning, and the decommission runbook says so. The org-node purge (p9/12) erases rows, not keys: a node's values sit under its tenant's DEKs, so shredding a subtree by key is not offered (per-subtree keys are §5 Q4). |

### Audit and metrics

| # | Rule |
|---|---|
| R34 | New audit entries in `event-types` (spec p2/11, kn-protocol's catalog first; category `key`, scope tenant except where noted): `data-key.created`, `data-key.rotated` (details `purpose`, `from`, `to`), `data-key.revoked`, `data-key.restored`, `data-key.destroyed` (severity `critical`), `data-key.rewrapped` (a batch: counts only, one event per job run per tenant), `data-key.provider-denied` (R29, coalesced), `key-provider.unavailable` and `key-provider.recovered` (**platform** scope, coalesced as p2/11 C7: one window per outage). The actor is the platform admin (`actorType` `platform-admin`, no ids on a tenant event, p2/11 C11, with the platform row naming who) or `system` for a job. `details` hold DEK ids, purposes, states, `kekRef` (not a secret) and counts: **never** a key, a wrapped value, a nonce or a plaintext (a test greps every payload). Audit rows are written in the action's transaction, so an action and its audit commit or roll back together (p2/11 C4). |
| R35 | Setting values read: every setting in this slice is a definition in `setting-definitions.json` with a seeded default, `category: protection`, scope as stated, and `protected` where R6 or R30 say so (a PAT cannot change a protected setting, spec p2/40). |
| R36 | Metrics (spec p8/09 conventions): `kn_kms_calls_total{op, outcome}`, `kn_kms_call_seconds{op}`, `kn_kms_breaker_state`, `kn_data_key_cache_total{result}` (`hit`, `miss`, `stale`), `kn_data_key_seals_total{purpose}`, `kn_data_keys{state}`, and the existing `kn_field_open_failures_total{reason}` with the three new reasons. The runbook alerts on `kn_kms_breaker_state` open for more than `protection.dek-cache.ttl-seconds`, on `kn_field_open_failures_total{reason="unknown-key"}` above zero and on `kn_data_keys{state="REVOKED"}` above zero. |

### The platform's other sealed keys

| # | Rule |
|---|---|
| R37 | **The vault** (`credential_secret`, `platform_credential_secret`) seals under the owner's `vault` DEK with R7's envelope; `core-vault::seal` and `core_protection::vault` change their key lookup only (the AAD binds the binding digest, credential, type and scope as today). `kn protection status`, `rewrap` and `clear --credential` keep working, by DEK id. |
| R38 | **The module signing keys** (p4/02 C2) and **the custom-host certificate keys** (p9/10) seal under the platform's `vault` DEK (the platform slot's `module-signing` and `certificate` purposes use the vault key domain today; they now take the `platform_data_key` of purpose `vault`). Their commands (`protection/module_keys.rs`, `certificate_keys.rs`) re-wrap through R24. Neither signing key changes, so no replica reloads. |
| R39 | **Not covered here**, and said so in the docs: kn-identity's sealed delivery intents and MFA secrets, and kn-notify's unsubscribe token key, which derive from the ring (`core_protection::keys::UNSUBSCRIBE_SALT`, kn-identity `mfa/seal.rs`); they are short-lived or per-service and keep the ring until a follow-up slice (§5 Q5). The decommission and "who holds a key" paragraphs of p2/21 Annex C are amended to say so. |

### Migration and compatibility

| # | Rule |
|---|---|
| R40 | **One change, no expand/contract.** The migration `data_key`/`platform_data_key`, the version-2 envelopes, the removal of the tenant HKDF seal path and the provider port land in one PR. Nothing is in production: the test and dev stacks are rebuilt (their volumes are disposable); `kn migrate` has no step that converts a version-1 value, and a version-1 header is `malformed` on open. The legacy readers (`enc:v1`, the tenant-derived `BYTEA`, p2/21 R4) are removed with it: they exist only for Phase 7 data import (§4), whose importer seals fresh under R8. (To confirm: `kn-migrate-from-kelta` calls `legacy` only to read; it is moved with the importer.) |
| R41 | **Install modes.** All-in-one `kn` and the split stack read the same bootstrap values (R14). `compose.yaml` and `compose.split.yaml` default to `local`; a new overlay `compose/overlays/kms.yaml` adds the stand-in (R44) and sets `KN_KEY_PROVIDER=kms`. |
| R42 | `kn protection status` gains the DEK id and state, the `kekRef` and the provider per group, and a `kms` line (`check` of the default KEK). Exit codes are as p2/21 Annex C: `0` every row on its owner's `ACTIVE` DEK and every DEK on its effective `kek_ref`, `1` otherwise, `78` bad config. |

### Contracts and tests' support

| # | Rule |
|---|---|
| R43 | **Security paths.** `core-protection` is not whole on the list today (only `src/vault.rs`, `protection/module_keys.rs`, `protection/certificate_keys.rs` are, `.github/security-paths.yaml`). This slice adds, with spec `p10/18` and a reason each: `/kn-core/crates/core-protection/` (whole), `/kn-core/crates/kn-core/src/protection/` (whole), the new `keys` module and its migration, the `compose/kms-stand-in/` fixture (its CA and token decide what a test stack's core trusts as a KMS), and `/kn-protocol/openapi/external/kms-adapter.v1.yaml`. `scripts/codeowners.py` regenerates CODEOWNERS in the same PR. |
| R44 | **The KMS stand-in** (`compose/kms-stand-in/`): a small HTTP service implementing the adapter protocol over an in-memory key set, with control endpoints `POST /_control/{down,up,deny,allow,rotate}` the acceptance suite calls to simulate an outage, a revoked KEK and a KMS-side rotation. It is test-only, bound to the test network, its token and CA are test values in the compose files. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Version-2 envelopes keyed by a DEK id; the tenant HKDF key and the version-1 `KF`/`KV` readers are removed in one change. | storage; operators | Per-tenant, per-purpose keys with real revocation need a key per owner, not a derivation from one master. Nothing is in production, so there is no dual-read period. |
| C2 | Keys are wrapped rows, not derived: a tenant's DEK is random and stored wrapped. | operators | R1, R4. A derived key cannot be revoked per tenant. |
| C3 | The ring (`KELTA_ENCRYPTION_KEY`) becomes the `local` KEK, not the data key. Rotating it re-wraps DEK rows instead of re-encrypting every value. | operators | R12, R25: rotation cost drops from every protected row to one row per tenant and purpose. |
| C4 | `meta.unavailableFields` gains the reasons `key-unavailable`, `key-revoked`, `key-destroyed`. | yes | R9: a client and an admin can tell a KMS outage from a revoke from a lost key. |
| C5 | New refusals `503 KEY_UNAVAILABLE` and `409 TENANT_KEY_REVOKED` on a write that must seal, `409 DATA_KEY_IN_USE`, `409 DATA_KEY_DESTROYED`, `409 KEY_PROVIDER_REFUSES`, `409 CONFIRMATION_MISMATCH`. | yes | One code per refusal a client or an operator can act on. |
| C6 | Seven new settings (`protection.kek-ref`, `protection.dek.*`, `protection.dek-cache.*`, `protection.destroy.min-revoked-days`, `kms.*`) with seeded defaults; four job types' schedules. | yes (settings, jobs) | Rule 1: how long a key lives, how stale a cache may be and how long a revoke waits before destroy are things two tenants want different. |
| C7 | The platform's own sealed rows (module signing, certificate keys) move to the platform DEK. | no | One hierarchy; R38. |

## 4. Not ported

Nothing from today's Kelta (its single environment key and its `FieldEncryptionService` fallback to
a random key are already gone, p2/21 C2). Removed from Kelta Next by this change: the version-1
`KF`/`KV` envelope and the HKDF tenant key, and the two legacy readers (`enc:v1`, the tenant
`BYTEA`), which p2/21 R4 kept only for Phase 7's data import (R40). Not built: client-side or
per-subject encryption, KMS-native signing, kn-identity's and kn-notify's keys on the hierarchy,
searchable encryption.

## 5. Open questions

For Craig. Each has my recommendation.

1. **Bring your own KEK per tenant?** R6 lets a tenant name its KEK by setting, and R29 lets the
   tenant revoke at its own KMS. Cost: the platform's adapter must be allowed to use that KEK, and a
   tenant that revokes takes its own data offline. *Recommend allowing it, off by default*: the
   default `default` KEK is the platform's, and a tier or tenant value is an operator choice. The
   protocol (R13) already carries `kekRef`, so nothing else changes.
2. **Adapter protocol or native cloud adapters?** R13 defines an HTTP adapter protocol and embeds
   no cloud SDK. *Recommend the protocol*: it keeps core free of vendor SDKs and their release
   cadence, it is testable with the stand-in, and a reference adapter for a given KMS lives in its
   own repo. The cost is one more hop (a sidecar) and a service to run.
3. **Is `local` a supported production provider?** R12. *Recommend yes*: an install with no KMS gets
   per-tenant revocation and cheap rotation anyway, and its trust is no worse than today's. The
   docs must say a `local` revoke is a software control, not a hardware one.
4. **Finer keys: per field class, per collection, per org subtree?** The `data_key` table already
   has a `purpose` text column, so a purpose per `keyGroup` field attribute, or per org node for
   p9/12-style crypto-shredding, needs only a field attribute and a lookup. *Recommend not now*:
   per-tenant, per-purpose revoke covers the stated need. A subtree purge is a delete (p9/12), and
   per-subject erasure is p10/08's anonymization, not a key destroy.
5. **kn-identity and kn-notify onto the hierarchy?** R39. *Recommend a follow-up slice*: their
   values are short-lived (intents, MFA seeds) or low-value (an unsubscribe token), they are
   separate services with their own rings, and moving them needs an internal key-read route and a
   service-to-core dependency they do not have today.
6. **Should an open check the DEK's state, not only the cache?** R19 bounds revocation by the cache
   TTL (seeded 5 minutes). A strict mode, `protection.dek-cache.verify-state: true`, would read the
   `data_key` row on every open and so make a revoke immediate everywhere, at the cost of one
   indexed read per protected value (batched per page). *Recommend off by default*, available as a
   tenant setting for a regulated tenant; confirm the default.
7. **Can a tenant admin revoke its own keys?** R31 says no: only a platform admin, session-only.
   *Recommend no*: revoke takes a tenant's data offline, and the tenant's lever is its own KMS
   (R29). A tenant-admin route with a second approver (p3/11) can follow if wanted.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R4 | `core_protection::provider::tests::a_wrapped_key_copied_to_another_owner_or_purpose_does_not_unwrap`; `::generate_returns_a_secret_with_no_serialize` (compile-fail) | kn-core unit |
| R2, R3 | `kn_core::protection::keys::it::one_active_key_per_owner_and_purpose`; `::state_transitions_are_compare_and_set`; `::no_other_source_names_the_key_tables` | kn-core DB; unit |
| R5 | `kn_core::protection::keys::it::concurrent_first_seal_creates_one_key`; `data-keys.spec.ts › a new tenant has an active key per purpose` | kn-core DB; `acceptance/platform` (black-box) |
| R6 | `data-keys.spec.ts › the kek-ref setting applies to new keys only, rewrap-keys moves the rest` | black-box |
| R7, R8 | `core_protection::envelope::tests::v2_frozen_vectors` (`specs/p2/fixtures/21-field-envelope-v2-vectors.json`, replaces the v1 file), `::a_v1_header_is_malformed`, `::dek_id_picks_the_key_never_a_trial`; `core_vault::seal::tests::v2_vectors` | kn-core unit |
| R9, C4 | `field-protection.spec.ts › a revoked, an unreachable and a destroyed key leave the value out and name the reason` | black-box |
| R10, C5 | `field-protection.spec.ts › a write that must seal is 503 while the KMS is down and 409 once the key is revoked`; `data-keys.spec.ts › a write that touches no protected field still works` | black-box |
| R11, R12 | `core_protection::provider::local::tests::wrap_roundtrip_binds_context`, `::previous_master_still_unwraps`, `::distinct_refs_give_distinct_keks` | kn-core unit |
| R13, R14 | `kn_core::protection::kms::tests::adapter_protocol_golden_requests`; `kn_core::config::tests::kms_bootstrap_refuses_http_non_loopback_and_missing_token` (exit `78`, no value printed); kn-protocol lint of `kms-adapter.v1.yaml` | kn-core unit; protocol |
| R15, R16 | `core_protection::cache::tests::single_flight_per_dek_id`, `::ttl_expiry_and_lru`; `kn_core::protection::it::no_kms_call_while_a_row_lock_is_held` | kn-core unit; DB |
| R17 | `kn_core::protection::kms::tests::deadline_and_concurrency_cap`, `::breaker_opens_and_half_opens` | kn-core unit |
| R18 | `data-keys.spec.ts › reads continue on a cached key, then on a stale one, then degrade, while the KMS is down` (stand-in `down`; settings ttl and stale lowered); `::a pod starts and is ready with the KMS down` | black-box (`compose/overlays/kms.yaml`) |
| R19, R20 | `kn_core::protection::it::revoke_broadcast_evicts_every_pod`; `data-keys.spec.ts › a missed invalidation ends at the cache ttl` | kn-core DB with NATS; black-box |
| R21, R25 | `data-keys.spec.ts › a kms-side rotation and a kek-ref change re-wrap keys and change no value`; `kn_core::protection::it::rewrap_keys_is_resumable_and_touches_no_event_or_version` | black-box; DB |
| R22, R23 | `kn_core::protection::it::rotation_creates_one_active_and_demotes_the_old`; `::seal_count_flushes_in_batches`; `data-keys.spec.ts › rotate: new writes use the new key, old values still read` | DB; black-box |
| R24, R26 | `kn_core::protection::it::rewrap_values_reseals_by_dek_id_and_ends_with_an_unlocked_count`; `data-keys.spec.ts › a dek with rows cannot be retired` | DB; black-box |
| R27, R28, R31 | `data-keys.spec.ts › revoke stops seals and opens for the tenant only, restore brings them back, and a PAT is refused`; `acceptance/authz › data-key actions need a platform admin session` | black-box; `acceptance/authz` |
| R29 | `data-keys.spec.ts › a KMS that denies the KEK reads as revoked` (stand-in `deny`) | black-box |
| R30 | `data-keys.spec.ts › destroy needs a seven-day-old revoke and the exact id list, and nothing reads afterwards`; `kn_core::protection::it::destroy_empties_the_wrapped_bytes` | black-box; DB |
| R32 | `data-keys.spec.ts › the list serves no key byte`; `kn_core::protection::keys::tests::wrapped_has_no_serialize` | black-box; unit |
| R33 | `docs` check only (the runbook names revoke then destroy) | doc review |
| R34 | kn-protocol `schemas/events/examples/audit.data-key.*.json` validate (`scripts/audit-contract.test.mjs`); `kn_core::protection::it::audit_payloads_hold_no_key_bytes` (greps the sentinel DEK and nonce); `data-keys.spec.ts › every action is audited with its actor` | protocol; DB; black-box |
| R35 | `core_settings::seed::tests::protection_and_kms_settings_have_seeded_defaults` | kn-core unit |
| R36 | `kn_core::protection::tests::metric_names_and_labels` | kn-core unit |
| R37, R38 | `field-protection.spec.ts › the vault, module signing keys and certificate keys survive a DEK rotation`; `kn_core::protection::module_keys::it::rewrap_keeps_both_halves` | black-box; DB |
| R40, R41 | `kn::tests::kms_overlay_declares_the_bootstrap_values`; `core_protection::envelope::tests::a_v1_header_is_malformed` | kn unit; kn-core unit |
| R42 | `kn_core::protection::cli::tests::status_groups_by_dek_and_exits_nonzero_off_the_active_key` | kn-core unit |
| R43 | `scripts/codeowners.py --check` in CI; `core_protection::tests::security_paths_list_the_crate` (reads `.github/security-paths.yaml`) | CI; kn-core unit |
| R44 | the stand-in's own `compose/kms-stand-in/tests` (the control endpoints answer as R13) | compose test |
| C1–C7 | the cases of their rules; kn-protocol `errors.yaml` check for the six new codes | protocol |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `openapi/external/kms-adapter.v1.yaml` (new, R13), `openapi/core/data-keys.yaml` (new:
`data-keys`, `data-key-actions`, tagged `session-only`/`root-only`, `x-kn-agent` `never`/`refused`),
`errors.yaml` (`KEY_UNAVAILABLE`, `TENANT_KEY_REVOKED`, `DATA_KEY_IN_USE`, `DATA_KEY_DESTROYED`,
`KEY_PROVIDER_REFUSES`, `CONFIRMATION_MISMATCH`), `schemas/events/event-types.v1.yaml` (the nine
`data-key.*` and `key-provider.*` entries, with `examples/audit.*.json`), `schemas/events` for the
`kn.inval.data-key.*` payload, `schemas/records/` for the `meta.unavailableFields` reason enum,
the platform `setting-definitions.json`, the seeded `job-types.json` and `scheduled-jobs.json`
rows, and `specs/p2/fixtures/21-field-envelope-v2-vectors.json`. kn-core: migrations for
`data_key` and `platform_data_key` (and the drop of the version-1 path), the provider port, the
cache, the job types, the `protection` commands. kn-sdk-rust: `kn-audit` catalog and typed
details. `.github/security-paths.yaml` and the regenerated CODEOWNERS (R43). Compose: the KMS
overlay and stand-in. Generated types by `pnpm generate`.

## 8. Docs to update

`kn-core/docs/vault.md` (sealing, the platform slot), `kn-core/CLAUDE.md` (package map: the
provider, the cache, the key tables), `kn-core/docs/schema.md`, `kn-core/docs/events.md`
(`kn.inval.data-key.*`), `kn-core/docs/settings.md`, `runbooks/field-keys.md` (the new rotation,
revoke, destroy and KMS-outage runbooks; Annex C of p2/21 gets a pointer here and its steps 3–6
amended to the KEK/DEK split), `.claude/docs/stacks.md` (the KMS overlay), `.claude/docs/kn-binary.md`
(`kn protection` commands), the specs index in `specs/p10/README.md`, p2/21's status line (amended
by this slice), `inventory/features.yaml` (three rows), this status line. A **security PR**: it
changes `core-protection`, `core-vault`, the module and certificate key paths and adds list
entries (R43), so it waits for Craig's review (CLAUDE.md rule 10).


## Implementation outcomes (2026-12-16)

- **R16.** A write's ensure (`FieldKeys::ensure_seal`) runs at the start of create and update,
  before any row is read or locked; a read's projection runs in the read transaction and holds no
  row lock. Startup steps that seal through the cache-only path (module signing keys) warm the
  platform's vault key first (`Rings::load`, `rotate`); the test harness attaches a real
  `DbDirectory` with the local KEK.
- **R19 payload.** The broadcast is the generic `CacheInvalidated {cache: "data-key", key: <owner>}`
  on `kn.inval.data-key.<tenantId|platform>`, not `{dekId, state}`: a receiver clears the owner's
  entries and reads the state again. Contract: `cache-invalidated.v1.schema.json`.
- **Platform key creation** happens at startup before the outbox is loaded: it commits without an
  audit entry or broadcast. Tenant key creation, rotation, revoke, restore, destroy and rewrap emit
  their `data-key.*` audit entry in the state-change transaction.
- **Admin API.** `tenant` is the URL tenant; a refusal is logged as a `FAILED` action row and
  answered 409 (`CONFIRMATION_MISMATCH`, `DATA_KEY_IN_USE`, `DATA_KEY_DESTROYED`,
  `KEY_PROVIDER_REFUSES`) or 503 `KEY_UNAVAILABLE` with `Retry-After`. `destroy` reuses
  `keys_in_use` (R26). Revoke sets `destroy_after` from `protection.min-revoked-days`; restore
  clears it.
- **R14 warning.** In `kms` mode, startup logs one `warn` with the count of keys still wrapped by
  the `local` provider (`DbDirectory::warn_local_wrapped`).
- **R36.** `kn_kms_breaker_state` and `kn_data_key_cache_total{result}` are observable instruments
  registered at startup (`protection::metrics`).
