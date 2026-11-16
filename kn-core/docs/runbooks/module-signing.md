# Runbook: module signing keys

Core signs every call to a module with an ES256 assertion (kn-dev spec p4/02 C7–C12), and every
request for a module principal's token with a grant assertion that only kn-identity verifies
(C19, C20). Each has its own ring of P-256 keys in the platform table `module_signing_key`:

| Ring (`purpose`) | Signs | Published at |
|---|---|---|
| `module-call` | the `kn-module-call+jwt` assertion on each module call | `GET /api/modules/.well-known/jwks.json` (public, RFC 7517, `modules.jwks.max-age-seconds`) |
| `principal-grant` | the `kn-principal-grant+jwt` request to kn-identity | `GET /internal/modules/principal-grant-jwks` (`KN_INTERNAL_TOKEN`, kn-identity only) |

Each ring holds three states. `next` is published but does not sign yet. `current` signs. `previous`
signed until the last rotation and stays published one more period. A module that caches the JWKS
therefore knows `next` a whole rotation period before it signs.

The private keys are vault credentials (C1, C2), never settings or variables. Each is sealed with the
vault's platform envelope (type `kn-core/module-signing-key`, credential = the row's `id`, binding
`{kid, purpose}`) under `KELTA_ENCRYPTION_KEY`'s ring. No answer, log, event, audit entry, export or
command carries one, and nothing imports or exports one. Only `current`'s private key stays in a
replica's memory.

## Who writes keys

- **`serve`** (each core replica): the startup task `module signing keys` takes each ring's advisory
  lock and fills a missing `current` and `next` (a fresh install, or a ring a `clear` emptied). Then
  it reads and opens both rings. It is not ready until both rings open and every row's `public_jwk`
  and `kid` match its private key. After start, a replica reads the rings again only in its
  `ConfigChanged` handler for `module-signing-keys`, its reconnect `reloaded` included (rule 3).
- **`kn migrate`** writes no key: it holds no field key.
- **Rotation**: three ways, below.
- **`kn protection`**: `rewrap` and `clear`, below.

## Rotation

A rotation runs in one platform transaction under the ring's lock. It fills a missing state first.
Then it deletes `previous`, moves `current` to `previous` and `next` to `current`, and generates a
fresh `next`. It enqueues `ConfigChanged` and the audit entry `module-signing-key.rotated` in that
transaction. Rotation rows (`module_signing_key_rotation`) are append-only.

| Way | Who | Notes |
|---|---|---|
| The background task `module signing rotation` | every replica, every 10 min | Rotates a ring whose `current.activated_at`, read again under the lock, is older than `modules.signing.rotation-days` (default 30). A replica that does not get the lock does nothing. |
| `POST /{slug}/api/admin/module-signing-key-rotations` | a platform admin on a session | Body `purpose` (required), `emergency`, `reason` (≤ 500 characters). `201` with the rotation; `409 ROTATION_TOO_SOON` (below). |
| `kn modules keys rotate [--purpose module-call\|principal-grant] [--emergency] [--reason <text>]` | the operator | Without `--purpose` it rotates both rings. Reads `DATABASE_*` and `KELTA_ENCRYPTION_KEY` / `KELTA_ENCRYPTION_KEY_PREVIOUS`, as `kn protection` does. Prints one JSON line per ring: ids and `kid`s only. Exit `0`, `1` (refused or failed), `2` (usage), `78` (configuration). |

A normal rotation less than `modules.signing.min-rotation-interval-seconds` (default 60) after the
ring's last rotation of any kind is refused: `409 ROTATION_TOO_SOON`, exit `1`, or the scheduled task
skips. Two quick rotations would discard the key a replica that has not reloaded yet still signs with.

### Emergency rotation

Use it when a private key may have leaked: the database together with `KELTA_ENCRYPTION_KEY`, or a
replica's memory. It deletes all three keys and generates a fresh `current` and `next`. Every stored
key is assumed leaked, `next` too. It is never refused as too soon.

1. Run `kn modules keys rotate --emergency --reason "<incident id>"` (both rings), or the admin
   route once per ring.
2. When the vault key may be the source, rotate the field keys too (`field-keys.md` → A compromised
   key), then `kn protection rewrap`.
3. Two windows remain. A module that cached the JWKS accepts a discarded `module-call` key until it
   refetches: at most `min(modules.jwks.max-age-seconds, 1 h)`. A replica that has not reloaded yet
   signs with a discarded key until its handler runs, and modules refuse those calls once they have
   refetched. kn-identity drops a discarded `principal-grant` key in its own `ConfigChanged` handler.

## Field-key rotation

The module signing keys are vault rows, so the field-key rotation (`field-keys.md`) covers them. Run
the commands without `--tenant`:

- `kn protection status` prints `vault platform purpose module-signing key <kid> known <bool> rows
  <n>`. With `--json`: `{"scope":"vault","tenantId":null,"purpose":"module-signing",…}`.
- `kn protection rewrap --to-kid <kid>` seals each key off the current field key again under it,
  under the ring's lock. The signing key itself does not change, so no replica reloads. A key it
  cannot open is printed `unreadable: module-signing <purpose> key <id> kid <kid> reason <reason>`.
- `kn protection clear --module-signing-key <id> [--unmatched-kid <kid>]` removes a key only when it
  does not open, or when its `public_jwk` or `kid` differs from its private key (reason
  `public-key-mismatch`). A key under a field key outside the ring needs that field key's exact
  `kid`. In the same transaction, under the ring's lock, it fills the ring again, enqueues
  `ConfigChanged` and audits `platform-credential.secret-cleared` (reason `unopenable`, target
  `module-signing-key`). Take the id from `GET /{slug}/api/admin/module-signing-keys` or the
  `module_signing.key_mismatch` line.

## A replica that is not ready

The startup task `module signing keys` fails when a row does not open, or when its public half or
`kid` differs from its private key. The `security` line `module_signing.key_mismatch` names the
ring, the row id and the `kid`. A running replica that meets such a row on reload keeps the rings it
has and writes the same line.

1. Check the field keys first: `kn protection status`. A `known: false` line means a field key is
   missing from the ring (`field-keys.md` → A wrong key). Put it back; nothing is lost.
2. Otherwise the key is lost or the row was altered. Run `kn protection clear --module-signing-key
   <id>`. The ring is filled again, and every replica reloads.
3. If the cleared key was `current`, modules meet a new `kid`. They refetch the JWKS once on an
   unknown `kid` (M3), so calls continue.

## Module calls and principal tokens

Every module call is signed with the `module-call` ring's `current` key right before it is sent
(`docs/modules.md`). A call that may use the API also carries the install's principal token, which
core requests from kn-identity's internal listener with a grant request signed by the
`principal-grant` ring (C19–C22).

- `kn-core serve` needs `KN_IDENTITY_INTERNAL_URL` (kn-identity's internal listener, the one that
  serves `GET /internal/jwks` to the edge) and `KELTA_AUTH_ISSUER_URI`; without either it exits `78`.
  The all-in-one `kn serve` uses its loopback listener and refuses the variable.
- A call fails with `MODULE_TOKEN_UNAVAILABLE` (transient: slices 04 and 05 retry it) when
  kn-identity refuses, fails or does not answer within `modules.principal-token.timeout-ms`.
  The call is never sent without its token. A `security` line `module_token.refused` names the
  install, the principal and kn-identity's status.
- `MODULE_SIGNING_UNAVAILABLE`: `platform.public-base-url` is blank (it is the assertion's
  issuer), or the replica has no rings loaded.
- Each replica caches a token until half its lifetime is left. It drops the token when the
  principal changes (`kn.inval.principal.<userId>`, the background task `module token
  invalidations`), when its NATS connection is lost, and on any `401` from kn-identity.

## Alerts

| Signal | Means |
|---|---|
| `kn_module_signing_key_age_seconds{state="current"}` above twice `modules.signing.rotation-days` | Rotation has stopped: no replica runs the task, or every attempt fails |
| `kn_module_signing_rotations_total{trigger="admin"}` or `{trigger="command"}` | A person rotated; the audit entry `module-signing-key.rotated` names them and the reason |
| `security` line `module_signing.key_mismatch` | A row is refused; see above |
| `security` line `module_signing.rotated` with `emergency=true` | An emergency rotation ran; check the incident |
| `kn_module_principal_tokens_total{outcome="failed"}` rising | kn-identity refuses or does not answer the grant; check `module_token.refused` and kn-identity's `service_token.refused` |

## Settings

All are platform-scope guard settings (a PAT or a principal token cannot change them):
`modules.signing.rotation-days` (1–365, 30), `modules.signing.min-rotation-interval-seconds`
(10–3600, 60), `modules.assertion.lifetime-seconds` (10–60, 30), `modules.jwks.max-age-seconds`
(60–3600, 300), `modules.principal-token.timeout-ms` (500–10000, 2000). `platform.public-base-url`
is a guard too: it is the module issuer (C8).
