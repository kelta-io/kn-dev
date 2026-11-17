# Signing keys and rotation

`JWK_SET` (bootstrap, today's variable and format) holds RSA keys. Exactly one has private
members and signs; public-only keys are published for a rotation overlap and accepted when
verifying. kn-identity refuses to start (exit `78`) on: no `JWK_SET`, a key under 2048 bits, a
non-RSA key, two private keys, a duplicate `kid`, `use` other than `sig`, or `alg` other than
`RS256`. A key without `kid` gets its RFC 7638 thumbprint. The private key's DER is a
`Secret<Vec<u8>>`; signing is `aws-lc-rs` (`rsa` is banned in `deny.toml`).

Every tenant's `I/oauth2/jwks` and the internal `GET /internal/jwks` serve the same public set
(public members only, tested).

## Rotation runbook (each step is a restart)

1. Add the new key to `JWK_SET` as public-only. Restart. Wait at least the JWKS cache age plus
   the edge's key refresh, so every verifier knows the new key.
2. Make the new key the private one and keep the old key public-only. Restart. New tokens are
   signed with the new key; old tokens still verify.
3. After the longest token lifetime (`accessTokenTtlSeconds` / `idTokenTtlSeconds`, at most
   86400 s), remove the old key. Restart.

Phase 3 moves the set to a vault credential with rotation without a restart (spec Q4).

## Cryptographic inventory (ASVS 5.0 V11.1.2)

| Use | Algorithm | Key or input | Library |
|---|---|---|---|
| Sign ID and access tokens; verify bearer tokens and `id_token_hint` | RS256 (RSASSA-PKCS1-v1_5, SHA-256) | `JWK_SET`: one private key, ≥ 2048 bits, plus public-only keys for rotation | aws-lc-rs |
| Verify the edge's `Kn-Assertion` | ES256 (P-256, SHA-256) | `KN_ASSERTION_PUBLIC_KEYS` (public keys only) | kn-sdk-rust `kn_service::assertion` |
| Client-secret check (platform clients and connected-app secrets; rotating the key invalidates every app secret, `connected-apps.md` → Operations) | HMAC-SHA-256, constant-time compare | `KN_IDENTITY_HASH_KEY` (≥ 32 bytes) | aws-lc-rs |
| Store and key codes, claim tokens, request and session ids | SHA-256 | the 256-bit random value | aws-lc-rs |
| Store passwords | argon2id (`identity.password.argon2`); legacy bcrypt verified, then rehashed | the password | `argon2`, `bcrypt` |
| Every secret value: session, anonymous and request ids, codes, claim tokens, client secrets | CSPRNG, 32 bytes | — | aws-lc-rs |
| Internal route token | constant-time compare | `KN_INTERNAL_TOKEN` | kn-identity `util` |

kn-identity encrypts no data; TLS ends at the edge. Each key is used only for the row above.
