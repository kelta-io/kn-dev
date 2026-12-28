# Runbook: field keys

An `encrypted` field's value is stored as a `KF` version-2 envelope (AES-256-GCM) under a random
data key (DEK) of its tenant, bound to its tenant, collection, record, field and part. The envelope
names its DEK by a 16-byte id. A DEK is stored wrapped (`data_key`, `platform_data_key`) by a key
encryption key (KEK): the `local` provider derives it from `KELTA_ENCRYPTION_KEY` (the old
`KELTA_ENCRYPTION_KEY_PREVIOUS` ring stays readable), the `kms` provider asks an external KMS over
the adapter protocol (`kn-protocol/openapi/external/kms-adapter.v1.yaml`, `KN_KEY_PROVIDER=kms`,
`KN_KMS_ENDPOINT`, `KN_KMS_TOKEN`, `KN_KMS_CA_FILE`). Spec p10/18; contract p2/21 (Annex C).

The vault's secrets (spec p3/05, `docs/vault.md`) use the same ring under their own key domain
(`kn-core/vault/v1`): each `credential_secret` row (any tenant, decommissioned ones included) and
each `platform_credential_secret` row is a `KV` envelope bound to its owner, credential, type and
binding. The commands below cover them with the fields, so one rotation moves both. The module
signing keys (kn-dev spec p4/02 C2, `module-signing.md`) are sealed with the vault's platform
envelope too, and the commands cover them without `--tenant`.

The commands below are `kn-core`'s. On an all-in-one install run the same ones with `kn`
(`kn protection status`). Their output holds ids and counts, never a value, ciphertext or key.

| Command | Does | Exit |
|---|---|---|
| `protection key-id` | Prints the `kid` of a Base64 key read from stdin (a ring key; DEK ids are in `keys`). | `0`, `78` |
| `protection keys (--tenant <slug> \| --platform) [--json]` | Lists data keys: id, purpose, state, provider, KEK. Never a key byte. | `0` |
| `protection status [--tenant <slug>] [--json]` | Rows per DEK id of every protected column and vault secret; `0` when every row is on its owner's active DEK. | `0`, `1` |
| `protection rewrap [--tenant <slug>] [--batch-size <n>]` | Seals every row off its owner's active DEK under it. No `updatedAt`, version or event. Resumes after a crash: rerun it. | `0` nothing left, `1` rows remain |
| `protection rotate (--tenant <slug> \| --platform) [--purpose field\|vault\|documents]` | New active DEK per purpose; the old one keeps decrypting. Then run `rewrap`. | `0` |
| `protection rewrap-keys --tenant <slug>` | Moves the tenant's key rows onto the configured KEK; values are not touched. | `0` |
| `protection revoke --tenant <slug>` | Every DEK of the tenant `REVOKED`: no seal succeeds, no open past the cache bound. Deletes nothing. | `0` |
| `protection restore --tenant <slug>` | After the provider allows the KEK, revoked DEKs back. | `0`, `1` |
| `protection destroy --tenant <slug> --confirm-dek-id <id>...` | Crypto-shredding, IRREVERSIBLE. The ids must be exactly the revoked DEKs, revoked at least `protection.destroy.min-revoked-days` ago, with no value still sealed under them. | `0`, `1` |
| `protection clear --tenant <slug> --collection <id> --field <id> [--part <suffix>] --record <id> [--unmatched-kid <kid>]` | Empties one column of one record whose value is lost. Refuses a value that opens and a plain field. A value under a key outside the ring needs the exact `kid`. | `0`, `1` |
| `protection clear --module-signing-key <id> [--unmatched-kid <kid>]` | Removes one module signing key that does not open or whose public half differs from its private key, fills its ring again, broadcasts `module-signing-keys` and audits `platform-credential.secret-cleared` (reason `unopenable`, target `module-signing-key`), in one transaction under the ring's lock. Refuses a key that opens and matches. | `0`, `1` |
| `protection clear (--tenant <slug> \| --platform) --credential <id> [--unmatched-kid <kid>]` | Removes one credential's secret that is lost, and audits `vault-credential.secret-cleared` or `platform-credential.secret-cleared` (reason `unopenable`, actor system) in the same transaction. Same refusals as a field. The credential keeps its properties; its `secretSet` is then `false`. | `0`, `1` |

`status --json` prints `protection-status-line.v1` (kn-protocol). `known: false` is a `kid` outside
this process's ring; `keyId: null` is a value too short to carry one.

The vault adds lines of its own. Text: `vault tenant <id> key <kid> known <bool> rows <n>`, or
`vault platform …` for the platform's rows. JSON: `{"scope":"vault","tenantId":<id or null>,
"keyId":…,"known":…,"rows":…}`. `status` exits `0` only when every field line and every vault line
is on the current key. With `--tenant`, the platform's rows are left out (status, rewrap). `rewrap`
re-seals a vault row without touching its `secretUpdatedAt`. A vault row `rewrap` cannot open is
printed `unreadable: vault <owner> credential <id> reason <reason>`, where the reason is the open
failure, or `unknown-type` when no embedded credential type has the row's type. A lost secret is
resolved like a lost field value (below): a credential manager sets a new secret through the API,
or the operator runs `clear --credential`.

The tenant's vault counts also include protected browser devices (`notify.push_device`, migration
0014, P6.14). Rewrap preserves the enrollment revision and metadata. An unreadable browser device
stays counted and blocks destruction of its DEK; output names only the tenant and device id.
Recovery requires restoring its exact envelope or an authorized device revocation followed by
fresh browser enrollment, when that public path is available.

Form documents (kn-dev spec p6/17) seal their answers, their reviews (content and unsigned PDF), their
evidence and the signed PDF (`document_content.sealed`) under the tenant's data key of the purpose `documents`. Status adds one line per tenant and key, JSON
`{"scope":"documents","tenantId":…,"keyId":…,"known":…,"rows":…}`, where `rows` counts sealed values,
one per column of a row; `rotate --purpose documents` and `rewrap` cover them. A value `rewrap` cannot
open is printed `unreadable: documents tenant <id> table <t> row <id> part <column> reason <reason>`.
While the key is revoked or its KMS is out, a form's read answers `503 DOCUMENT_KEY_UNAVAILABLE`. A lost
value has no `clear`: a draft is deleted and started again; a signed PDF or its evidence comes back only
with its key, so never destroy a `documents` key that `status` still counts.

The module signing keys print `vault platform purpose module-signing key <kid> known <bool> rows
<n>` (JSON: `"purpose":"module-signing"`, `tenantId` null). `rewrap` re-seals them under each ring's
lock; neither half of a signing key changes, so no replica reloads. A key it cannot open is printed
`unreadable: module-signing <purpose> key <id> kid <kid> reason <reason>`.

## Alerts

| Alert | Means | Go to |
|---|---|---|
| `kn_field_open_failures_total{reason="unknown-key"}` above zero | A row's key is outside the ring: a wrong key, or a rotation step skipped | [A wrong key](#a-wrong-key) |
| `kn_field_open_failures_total{reason="tag"}` or `{reason="malformed"}` above zero | A stored value was altered, moved or truncated | [A row rewrap cannot open](#a-row-rewrap-cannot-open) |

A failed open answers `200` with the value left out and named in `meta.unavailableFields`, so a
wrong key is quiet. Run `status` after every key change: a secret is never opened on a read, so for
a tenant with only secrets `status` alone shows it.

## Who holds the key

Each service reads its own `KELTA_ENCRYPTION_KEY`. `kn-core` uses it for fields, and kn-identity for
sealed delivery intents (spec p2/17), which have no ring, and for its users' TOTP seeds (kn-dev
spec p5/05 C5: HKDF salt `kn-identity/mfa-totp-seed/v1`, `identity.mfa_factor.key_id`), which ride
the same ring: kn-identity reads `KELTA_ENCRYPTION_KEY_PREVIOUS` too, opens a seed under the previous
key and rewraps it at the next successful challenge or with `kn identity-mfa-rewrap`. kn-notify derives the unsubscribe token key
from its ring (kn-dev spec p5/13 C7: salt `kn-notify/unsubscribe/v1`) and opens only the tokens it
sealed; kn-edge does not read it. No value sealed by one service is opened by another, so in a split
install `kn-core` and kn-notify each rotate their own ring. That needs a value per service:
`compose.split.yaml` shares one anchor, so an install copying it must split it first, or follow
step 3. All-in-one `kn` is one process with one variable, so step 3 applies to it.

## Rotation (data keys, spec p10/18)

A scheduled job rotates a DEK older than `protection.dek.max-age-days` (`core.protection.rotate-keys`),
another re-seals values under the active DEK (`core.protection.rewrap-values`), another moves key rows
onto the configured KEK (`core.protection.rewrap-keys`). By hand: `protection rotate`, then
`protection rewrap` until `status` exits `0`. A KEK rotation (the ring's current key or
`protection.kek-ref`) needs only `protection rewrap-keys` or the job: key rows only.

## Rotation (legacy ring order; the ring still wraps `local` KEKs)

1. Generate the new key K2 and, there, note its `kid` with `protection key-id`.
2. Roll K2 into `KELTA_ENCRYPTION_KEY_PREVIOUS` on every `kn-core`. Every pod can now read it.
3. Where identity shares the variable: stop identity's producers and drain sealed intents (spec
   p2/17) first, and keep them stopped until every identity pod runs K2.
4. Roll `KELTA_ENCRYPTION_KEY=K2`, `KELTA_ENCRYPTION_KEY_PREVIOUS=K1` on every `kn-core`.
5. Once no pod on the old value remains, run `protection status`. For a line with `known: false` and
   a `keyId` a held key matches, put that key in the ring first. Run `protection rewrap --to-kid
   <K2's kid>`, then `status`, until `status` exits `0`. Rows that stay behind are handled below;
   nothing else ends this step.
6. Wait at least 30 days after step 4 before removing K1, and never rotate twice within 30 days
   (kn-dev spec p5/13 C7): the one-click unsubscribe links in bulk mail sealed under K1 open only
   while K1 is in kn-notify's ring, and `status` counts rows, not mailed links, so nothing shows
   them. On a split install, kn-notify's `KELTA_ENCRYPTION_KEY_PREVIOUS` keeps K1 as long.
   Before K1 leaves kn-identity's ring, run `kn identity-mfa-rewrap` (kn-dev spec p5/05 C5; every
   tenant, `DATABASE_*` and the ring) until it reports nothing left to rewrap and exits `0`: it
   prints the rewrapped, already current and unreadable counts, and exits `1` while a seed is
   unreadable. A seed sealed under a key that has left the ring makes its factor usable only with
   a recovery code (`ERROR` `mfa.seed_unreadable`), and its user needs an admin reset.
   Remove K1 from the ring, then run `status` again: a line with K1's `kid` (a late write, a restored
   backup) puts K1 back and returns to step 5. A key that must still read legacy values stays in the
   ring until Phase 7 ends, unless it is compromised. Keep K1 in cold storage until no live row or
   kept backup carries its `kid`.

Step 2 before step 4 is the read-before-write rule: no pod meets a `kid` it cannot open. Skipping it
costs unavailable values for the roll's duration, never a loss.

## A row rewrap cannot open

With reason `unknown-key` and a key someone holds, put that key in the ring. With `tag` or
`malformed`, a `keyId: null`, or a `kid` no held key matches (an altered row), the value is lost:
record the ids and tell the owner. Each is resolved before step 6: the owner writes a new value or
deletes the record, or the operator runs `protection clear`, which also reaches what the API cannot:
a silent owner, a `DECOMMISSIONED` tenant, an inactive field. Left in place, the row would count as
`unknown-key` on every read once K1 leaves, hiding a real wrong key, and block the next rotation.

## Abandoning a rotation

While no pod has had K2 as current and `status` shows no row under it, drop K2. Otherwise K2 stays in
the ring until `status` shows none: follow [A wrong key](#a-wrong-key), with K1 as the right key.
Either way, restart stopped producers once every identity pod runs one key.

## A wrong key

Every read loses its values while writes seal under the wrong `kid`. Recovery loses no field value:
put the right key back as current and the wrong one in the ring, then rewrap to the right key's
`kid`. Where identity shared the variable, intents sealed under the wrong key cannot open: they
expire and are reissued.

## A compromised key

Run the rotation at once. While a compromised key is in the ring, its holder with database write can
forge a value that opens, so it leaves as soon as `status` exits `0`, lost rows cleared, and never
stays for a legacy read. Rotation does not undo a forgery already made: rewrap re-seals it under the
new key, so after a compromise with database write, values are trusted only by comparison with a
backup from before it. Old backups stay exposed to it.
