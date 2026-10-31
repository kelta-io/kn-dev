# Spike (g): crypto compatibility with today's Kelta

**Verdict: PASS.** Rust decrypts every `enc:v1:` AES-GCM ciphertext and verifies every
`{bcrypt}` / bare-bcrypt hash today's code writes. It also reads or reproduces every other
persisted, handed-out or verified crypto format in the inventory below: 47 of 53 formats are
checked against Java-generated vectors, and the other 6 need no crypto compatibility (§2).
Nothing is unreadable. There is one deliberate policy divergence: Spring's `{noop}` and other
legacy encoder ids are refused, and Kelta never wrote them (§3). There is one dependency risk:
`rsa` 0.9 carries RUSTSEC-2023-0071 (§5).

Re-run (about 1 minute; regenerates all vectors from the reference classes, then verifies them in Rust):

```bash
cd ~/GitHub/kn-dev/spikes/g-crypto-compat
java/gen-vectors.sh                                   # KELTA_REF=<snapshot>, KN_JAVA_HOME=<jdk 25>
CARGO_BUILD_JOBS=6 ~/.cargo/bin/cargo test            # 16 vector tests + 6 unit tests
CARGO_BUILD_JOBS=6 ~/.cargo/bin/cargo clippy --all-targets -- -D warnings
```

Reference: today's Kelta at main `ef88109646df22b979fea913a0791732a4f6e0df` (read-only snapshot).
Every vector file pins that commit, and the Rust tests refuse a mismatch.

Stack:
- Rust: rustc 1.99.1, edition 2024, `unsafe_code = "forbid"`. Crates: aes-gcm 0.10.3,
  hmac 0.12, sha2/sha1 0.10, hkdf 0.12, rsa 0.9.10, p256 0.13.2, ed25519-dalek 2.2,
  x509-cert 0.2.5, jsonwebtoken 11.1 (`rust_crypto`), bcrypt 0.19.3, argon2 0.6.0, totp-rs 6.0.0.
- Java harness: OpenJDK 25, spring-security-crypto 7.0.8, nimbus-jose-jwt 10.4, dev.samstevens
  totp 1.7.1, bcprov 1.82, all from `~/.m2`.

## 1. How the vectors were made

`java/gen-vectors.sh` compiles the reference sources straight from the snapshot (read-only,
`-sourcepath`) together with a small harness (`java/src/io/kelta/spike/VectorGen.java`). It then
writes `vectors/*.json` (13 files).
- **Reference classes run as-is:** `EncryptionService`, `FieldEncryptionService`,
  `PortalTokens`, `TrackingTokenService`, `VisitTokenService`, `MailboxVerpService`,
  `GenericHmacInboundAdapter`, `FlowWebhookPolicy`, `WebPushCrypto`, `StripeSignatureVerifier`,
  `ModuleAssertionSigner`, `ModuleSignatureVerifier`, `SnsSignatureVerifier`,
  `SamlCertificates` and `LiveKitTokenService`. Private and package-private methods are reached
  through bridge classes in the same package (`java/src/io/kelta/{worker,auth,modules}/…`) or
  through reflection. The APNs and FCM `createSignedJwt` methods are called that way.
- **Configured exactly like kelta-auth:** password hashes use Spring's real
  `DelegatingPasswordEncoder` with BCrypt as the default-for-matches encoder
  (`AuthorizationServerConfig:423-434`). TOTP uses the real dev.samstevens generator and
  verifier with `TotpService`'s parameters. OIDC tokens use Nimbus `RSASSASigner`, the signer
  behind `NimbusJwtEncoder`.
- **Transcribed (a heavyweight Spring bean around a tiny formula):**
  - PAT and SCIM token generation and hashing.
  - The ALTCHA challenge `issue()`.
  - `WebPushProvider.vapidToken`.
  - `ArchiveService.toCanonicalJson`, copied verbatim.
- **Self-checked:** every value is verified against the reference before it is written, so a
  bad vector aborts the run.
- **Synthetic only:** keys, secrets and data are synthetic, seeded `SHA1PRNG` plus `keytool`
  for the SNS and SAML RSA keystores. No production secret, cluster or database was touched.

## 2. Format inventory

Path prefixes:
- `W` = `kelta-worker/src/main/java/io/kelta/worker`
- `A` = `kelta-auth/src/main/java/io/kelta/auth`
- `G` = `kelta-gateway/src/main/java/io/kelta/gateway`
- `RC` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta`
- `RI` = `kelta-platform/runtime/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration`
- `BI` = `kelta-modules/billing/src/main/java/io/kelta/modules/billing`

kelta-ai and kelta-mcp have no crypto of their own. They authenticate through the gateway with
the PAT and JWT formats below. SQL migrations use no `pgcrypto`.

### 2a. Persisted in the database

| # | Format | Where | Algorithm + parameters | Rust crate | Vector |
|---|---|---|---|---|---|
| 1 | `enc:v1:` envelope (credentials, OAuth tokens, IdP and connected-app client secrets, TOTP secrets, tenant SMTP, mailbox inbound secrets, module service-principal secrets) | `RC/crypto/EncryptionService.java:22-25,50-107`; key wiring `RC/crypto/EncryptionAutoConfiguration.java:42`; writers `W/listener/CredentialEncryptionHook.java:139,148`, `W/listener/OidcProviderSecretHook.java:95`, `W/controller/TenantEmailSettingsController.java:209`, `W/service/ModuleServicePrincipalService.java:277`, `W/service/mailbox/MailboxSecretService.java:114`, `A/service/TotpService.java:105`; readers `W/service/credential/CredentialResolverImpl.java:141`, `A/federation/DynamicClientRegistrationRepository.java:162`, `A/service/TotpService.java:253`, `W/service/ModuleServicePrincipalService.java:387` | AES-256-GCM, random 12-byte IV, 128-bit tag, no AAD. Layout `enc:v1:` + b64(iv) + `:` + b64(ct‖tag), padded standard base64. Key `KELTA_ENCRYPTION_KEY` is base64 of exactly 32 bytes and is shared by worker and auth. No key id, no rotation. Columns: `credential.data_enc`, `credential_oauth_token.access_token_enc` / `refresh_token_enc`, `oidc_provider.client_secret_enc`, `connected_app.client_secret_enc`, `user_totp_secret.secret` | `aes-gcm` + Java-lenient `base64` | yes: 8 plaintexts from 0 to 5000 chars, an unpadded input, 6 negatives |
| 2 | Per-tenant field encryption (**dormant**) | `RC/runtime/service/FieldEncryptionService.java:26,41-88`; switched off at `RC/runtime/config/KeltaRuntimeAutoConfiguration.java:157` (passes `null`) | Key = HMAC-SHA256(master, tenantId UTF-8). BYTEA layout iv(12)‖ct‖tag, AES-256-GCM | `aes-gcm`, `hmac` | yes: 32- and 48-byte masters, two tenants |
| 3 | `{bcrypt}` hashes (`user_credential.password_hash`, `password_history`, `oauth2_registered_client.client_secret`, sandbox admins) | encoder `A/config/AuthorizationServerConfig.java:423-434`; writers `A/service/PasswordResetService.java:198`, `A/controller/PasswordController.java:91,110`, `A/controller/ForcePasswordChangeController.java:145,167`, `A/service/PasswordPolicyService.java:235`, `A/config/InternalClientRegistrar.java:99`, `A/config/ConnectedAppRegistrar.java:202`, `W/service/SandboxProvisioningService.java:68,431` | `{bcrypt}$2a$10$…` (cost 10). BCrypt is the default for un-prefixed hashes. Encode refuses >72 bytes (`IllegalArgumentException`); match truncates to 72 | `bcrypt` | yes: ASCII, wrong password, non-ASCII, cost 12, `$2b$`, `$2y$`, 72 and 87 bytes |
| 4 | Bare `$2a$10$` hashes (`connected_app.client_secret_hash`, module service principals, seeded baseline admin) | `A/service/ConnectedAppRegisteredClientRepository.java:175-180` (prepends `{bcrypt}` before matching); `W/service/ModuleServicePrincipalService.java:204,277`; `A/config/BaselineAdminPasswordInitializer.java:42` | `new BCryptPasswordEncoder()`, cost 10, no prefix | `bcrypt` | yes: both match paths and the public `BASELINE_HASH` |
| 5 | Empty `password_hash` = unusable credential | `W/listener/TenantProvisioningHook.java:54`; `V204__invalidate_default_tenant_admin_passwords.sql` | `""` never matches | none | yes |
| 6 | Spring-only encoder ids (`{noop}`, `{argon2}`, `{pbkdf2}`, `{scrypt}`, `{sha256}`, `{MD5}`, …) | `AuthorizationServerConfig.java:427` (`createDelegatingPasswordEncoder`) | Accepted on read, never written by Kelta | `argon2` for `{argon2}`; the others are refused (§3) | yes: `{noop}`, `{argon2}`, unknown `{foo}` |
| 7 | MFA recovery codes (`user_recovery_code.code_hash`) | `A/service/TotpService.java:39-41` and its verify path | 8 codes `xxxx-xxxx` over `[a-z0-9]`, stored `{bcrypt}`. The presented code is `trim().toLowerCase()`d first | `bcrypt` | yes, incl. normalisation |
| 8 | TOTP secret and codes | `A/service/TotpService.java:62,81,105,253` | 32-char base32 secret (160 bits) from `DefaultSecretGenerator`, stored `enc:v1:` of the base32 text. SHA1, 6 digits, 30 s period, ±1 period | `totp-rs` | yes: RFC 6238 secret and 2 generated ones, 5 instants, ±2-period windows |
| 9 | PAT (`user_api_token.token_hash`, `token_prefix`) | `W/controller/PersonalAccessTokenController.java:46,226-228,487`; `G/auth/PatAuthenticationFilter.java:66,136,327` | `klt_` + 40 `[A-Za-z0-9]` (SecureRandom). Hash = SHA-256 hex of the whole token; prefix = first 8 chars | `sha2` | yes |
| 10 | Portal login and invite tokens (`portal_login_token.token_hash`) | `W/service/PortalTokens.java:21,27`; `A/service/PortalLoginService.java:229-238` | 32 random bytes as 64 hex chars in the link; stored as SHA-256 hex | `sha2` | yes |
| 11 | SCIM bearer (`scim_client.token_hash`) | `W/scim/filter/ScimAuthenticationFilter.java:96-98` | SHA-256 hex. No issuer exists in code: rows are inserted out of band | `sha2` | yes |
| 12 | Connected-app token ledger (`connected_app_token.token_hash`) | `A/service/ConnectedAppTokenRecorder.java:84,109` | SHA-256 hex of the JWT `jti` | `sha2` | yes |
| 13 | SMS OTP (`sms_verification.code_hash`) | `W/service/sms/DefaultSmsService.java:73,125,152` | 6-digit code (100000–999999), **unsalted** SHA-256 hex, `MessageDigest.isEqual` | `sha2` | yes |
| 14 | Web-push device token (`push_device.device_token`) | `W/service/push/DefaultPushService.java:111-115` | SHA-256 hex of the endpoint URL | `sha2` | yes |
| 15 | Web-push subscription keys (`push_device` p256dh / auth) | `W/service/push/WebPushProvider.java` (`decode`) | base64url (padding tolerated): a 65-byte P-256 point and a 16-byte auth secret | `base64`, `p256` | yes (RFC 8291 inputs) |
| 16 | Module JAR signing keys and signatures (`tenant_module_signing_key`, `tenant_module.jar_signature`) | `W/module/ModuleSignatureVerifier.java:145,226-280` | SPKI PEM; fingerprint = SHA-256 hex of the SPKI DER. Algorithm is a JCA name: `Ed25519`, `SHA256withRSA` or `SHA256withECDSA` (DER signature). Signature is base64 | `ed25519-dalek`, `rsa`, `p256` | yes, all 3 algorithms + tamper |
| 17 | SAML IdP certificate (`saml_provider.idp_certificate`) | `A/federation/SamlCertificates.java:27` | X.509 PEM | `x509-cert` | yes (same parser as the SP cert) |
| 18 | Telehealth archive pin (`sha256` on archive rows) | `W/service/telehealth/ArchiveService.java:146-147,214,276-362` | SHA-256 hex of canonical JSON. Keys sorted in Java `TreeMap` (UTF-16) order; custom escaping with `\u%04x` | `sha2` + `canonical_json` | yes (UTF-16 order case, U+2028, emoji, controls) |
| 19 | Content checksums (JAR, UI bundle, manifest, API spec, idempotency, raw mail) | `W/module/ModuleJarService.java:135`, `W/module/ExternalModuleUiBundles.java:65,103`, `W/module/ExternalModuleRegistry.java:441`, `RI/api/OpenApiSpecParser.java:87`, `W/service/api/JdbcIdempotencyStore.java:88`, `RI/handlers/CallApiActionHandler.java:464`, `W/service/mailbox/inbound/MailboxIngestService.java:273` | SHA-256 lowercase hex of bytes or UTF-8 text | `sha2` | yes (same primitive as #9–14; no per-site vector) |
| 20 | Mailbox inbound secrets | `W/service/mailbox/MailboxSecretService.java:52-54,83,104-118` | 32 random bytes as base64url (43 chars), stored as `{"secret":…}` inside an `enc:v1:` credential. Current and previous secret are both kept | `envelope` + `webhooks` | yes |
| 21 | Plaintext private keys in `tenant.settings` (`push.fcm.privateKey`, `push.apns.authKey`) | `W/service/push/TenantPushSettings.java:69-90` | PKCS#8 PEM (RSA / P-256) in JSONB, **unencrypted** | `rsa`, `p256` (#30, #31) | yes (key formats) |
| 22 | Plaintext one-time tokens (`user_credential.reset_token`, invites, `platform_user.email_verification_token`, `tenant_custom_domain.verification_token`) | `A/service/PasswordResetService.java:144`, `W/service/UserInviteService.java:71`, `A/controller/EmailVerificationController.java:66`, `W/controller/TenantDomainController.java:291` | Random UUID or string stored as-is; the domain check is a `kelta-verify=` TXT value | none (string compare) | n/a, no crypto |
| 23 | Flow webhook secret | `W/service/FlowWebhookPolicy.java:120` (from the flow's `triggerConfig`) | Plaintext string in flow metadata | none | n/a, no crypto (see #49 for the signature) |
| 24 | Spring AS `oauth2_authorization` / consent rows | Spring Authorization Server JDBC tables | Token values | dropped at cutover (ROADMAP Phase 7) | n/a |

### 2b. Key material outside the database (env, files) that must carry over

| # | Format | Where | Algorithm + parameters | Rust crate | Vector |
|---|---|---|---|---|---|
| 25 | `JWK_SET` (OIDC signing key) | `A/config/AuthorizationServerConfig.java:384-404`; `kelta-auth/src/main/resources/application.yml:103` | Nimbus JWK set JSON with private RSA members and a `kid`; RS256 through `NimbusJwtEncoder`. When unset, a random in-memory RSA key is made per boot | `rsa` + `jsonwebtoken` | yes: byte-exact re-sign |
| 26 | `KELTA_MODULE_SIGNING_KEY` | `W/module/ModuleAssertionSigner.java:215-260`; worker `application.yml:84` | One or more PKCS#8 P-256 PEM blocks; literal `\n` allowed; SEC1 refused; the first key signs. kid = RFC 7638 thumbprint; the JWKS lists all keys | `p256` + `jsonwebtoken` | yes: two keys, JWKS equal |
| 27 | HMAC secrets: `CAMPAIGN_TRACKING_SECRET`, `KELTA_TELEHEALTH_VISIT_SECRET`, `KELTA_MAILBOX_VERP_SECRET`, `kelta.auth.bot-challenge.hmac-key` | worker `application.yml:274,279,347`; `A/service/botchallenge/AltchaBotChallengeVerifier.java` | The env string's **UTF-8 bytes** are the key. They are never base64-decoded, although the Makefile mints them with `openssl rand -base64 48` | `hmac` | yes |
| 28 | `KELTA_PUSH_VAPID_PRIVATE_KEY` / `_PUBLIC_KEY` | `W/service/push/WebPushProvider.java:252` | base64url raw scalar `d`, read as `BigInteger`, so it may be 31 bytes. The public key is base64url of `0x04‖X‖Y` | `p256` | yes, incl. a 31-byte scalar |
| 29 | APNs `.p8` key | `W/service/push/ApnsPushProvider.java:304` | PKCS#8 P-256 PEM | `p256` | yes |
| 30 | FCM service-account key | `W/service/push/FcmPushProvider.java:295` | PKCS#8 RSA PEM. `RSA PRIVATE KEY` markers are stripped, but a PKCS#1 body fails | `rsa` | yes |
| 31 | `KELTA_LIVEKIT_API_SECRET` | `W/service/telehealth/LiveKitTokenService.java:47-60` | UTF-8 bytes; HS256 | `hmac`, `jsonwebtoken` | yes |
| 32 | SAML SP signing cert and key (`kelta.auth.saml.sp-signing-*`) | `A/federation/SamlSpCredentials.java`, `A/federation/SamlCertificates.java:45` | X.509 PEM and a PKCS#8 RSA PEM | `x509-cert`, `rsa` | yes: byte-exact RSA-SHA256 |
| 33 | `KELTA_INTERNAL_TOKEN` | `W/controller/InternalPortalSignupController.java:76`, `A/controller/InternalSessionRevocationController.java:68`, `W/controller/InternalEmailController.java:183` | Static shared bearer. `String.equals` (not constant-time) at `:76` | `subtle` | n/a, no crypto |

### 2c. Tokens handed out (URLs, emails, outbound headers)

| # | Format | Where | Algorithm + parameters | Rust crate | Vector |
|---|---|---|---|---|---|
| 34 | Campaign open and click token | `W/service/campaign/TrackingTokenService.java:36,54,66` | `b64url(recipientId) . b64url(HMAC-SHA256(recipientId))` | `hmac` | yes |
| 35 | Unsubscribe (address) token | `TrackingTokenService.java:39,77` | Payload `tenantId \n lower(strip(email))`. The MAC covers `email-unsub:v1:` + payload, which separates the two token domains | `hmac` | yes, incl. cross-domain rejection |
| 36 | Telehealth visit link | `W/service/telehealth/VisitTokenService.java:34,64,71` | `b64url(tenant\|appt\|user\|exp) . b64url(HMAC)`. Expired iff `now > exp` | `hmac` | yes, incl. the `now == exp` boundary |
| 37 | Support-mailbox VERP Reply-To | `W/service/mailbox/MailboxVerpService.java:42,46` | `<local>+t<uuid>.<first 8 hex of HMAC(lower uuid)>@<domain>`, matched case-insensitively | `hmac`, `regex` | yes, incl. forged tag |
| 38 | ALTCHA bot challenge | `A/service/botchallenge/AltchaBotChallengeVerifier.java:58,105-240` | Salt `hex?expires=N`; challenge = SHA-256(salt + number) hex; signature = HMAC hex. A Redis replay key enforces single use | `hmac`, `sha2` | yes |
| 39 | OIDC access and ID tokens | `A/config/AuthorizationServerConfig.java:403`; verified by `G/auth/DynamicReactiveJwtDecoder.java`, `G/auth/JwtAuthenticationFilter.java` | RS256 with the `kid` from #25 | `jsonwebtoken`, `rsa` | yes |
| 40 | External-module request assertion | `W/module/ModuleAssertionSigner.java:155` | ES256, `typ: JWT`, kid. Claims: `iss`, `aud`=module id, `sub`=install id, `tenant_id`, `tenant_slug`, `htm`, `htu` (fragment stripped), `body_sha256` (b64url), `iat`, `exp = iat + 60`, `jti`, `act` | `jsonwebtoken`, `p256` | yes: Java token verified; Rust token verified against Java's JWKS |
| 41 | LiveKit access token | `LiveKitTokenService.java:74` | HS256. Claims: `iss` = API key, `sub`, `nbf = now − 10`, `exp`, `name`, `video` grant | `jsonwebtoken` | yes |
| 42 | APNs provider token | `W/service/push/ApnsPushProvider.java:236` | ES256 over hand-built `{"alg","kid"}` / `{"iss","iat"}` JSON; DER converted to R‖S | `p256` | yes: signing input byte-identical |
| 43 | FCM OAuth assertion | `W/service/push/FcmPushProvider.java:273` | RS256 over hand-built JSON; `exp = iat + 3600` | `rsa` | yes: whole token byte-identical |
| 44 | Web Push VAPID JWT | `W/service/push/WebPushProvider.java:221` | ES256 with header `{"alg":"ES256"}`. Claims: `aud` = push-service origin, `exp`, `sub` | `p256`, `jsonwebtoken` | yes |
| 45 | Web Push payload | `W/service/push/WebPushCrypto.java:44,78` | RFC 8291 `aes128gcm`: P-256 ECDH, HKDF-SHA256, AES-128-GCM, rs 4096, one record with delimiter `0x02` | `p256`, `hkdf`, `aes-gcm` | yes: byte-identical (RFC 8291 §5), plus browser-side decrypt |

### 2d. Verified on input

| # | Format | Where | Algorithm + parameters | Rust crate | Vector |
|---|---|---|---|---|---|
| 46 | `Stripe-Signature` (billing module) | `BI/StripeSignatureVerifier.java:41,55-140` | `t=…,v1=…[,v1=…]`; HMAC-SHA256 over `"<t as long>.<raw body>"`; any `v1` may match; ±300 s | `hmac` | yes: window edges, rotation, `v0` only |
| 47 | `X-Kelta-Signature` (generic inbound mail) | `W/service/mailbox/inbound/GenericHmacInboundAdapter.java:34-101` | HMAC over the **raw** `t` text + `.` + body; hex compared case-insensitively; current or previous secret; ±300 s | `hmac` | yes: previous secret, upper-case hex |
| 48 | Flow webhook `?sig=` / `X-Kelta-Webhook-Secret` | `W/service/FlowWebhookPolicy.java:45-46,139-209` | Hex HMAC over the canonical query: decoded params minus `sig`, sorted by key then value in UTF-16 order, `k=v` joined with `&`. Alternatively the header carries the secret itself | `hmac` | yes: Unicode, `+`, repeats, empties, case |
| 49 | AWS SNS (SES inbound) | `W/security/SnsSignatureVerifier.java:32-147` | `SignatureVersion` 1 = SHA1withRSA, 2 = SHA256withRSA, over AWS's canonical string. Cert URL must match `^sns\.[a-zA-Z0-9-]{1,20}\.amazonaws\.com$` (https); optional topic pin | `rsa`, `x509-cert`, `sha1` | yes: v1/v2 × Subject, confirmation, tampered |
| 50 | LiveKit webhook | `LiveKitTokenService.java:106` | HS256 JWT in `Authorization` (`Bearer ` optional); `sha256` claim = base64 SHA-256(body); `exp` checked | `hmac` | yes |
| 51 | PKCE | Spring AS (S256); `kelta-web/packages/cli/src/auth/pkce.ts` | `b64url(SHA-256(verifier))` | `sha2` | yes (RFC 7636 App. B) |
| 52 | External IdP tokens (federation) | `A/service/ExternalTokenValidator.java:91` | RS256/384/512 against the IdP's JWKS | `jsonwebtoken` | no: standard JOSE against a remote key, nothing persisted |
| 53 | SAML responses (XML-DSig) | `A/federation/DynamicRelyingPartyRegistrationRepository.java:171` (OpenSAML) | RSA-SHA256 XML signatures | `samael` | no: spike (f) owns it; the key material is #17/#32 |

**Count: 53 formats.** 47 are vector-covered. 6 need no compatibility work: #22–24 and #33
hold no crypto (or are dropped), #52 is standard JOSE with nothing persisted, and #53 belongs
to spike (f).

## 3. What Rust cannot (or will not) read, and the fix

No persisted value is unreadable. Each place where Java accepts more than Rust does is listed
here. In every case Kelta has never produced the extra input. The migrator should assert that.

| Java accepts | Rust | Why it is safe | Migrator check |
|---|---|---|---|
| `{noop}`, `{pbkdf2}`, `{scrypt}`, `{sha256}`, `{MD5}`, `{ldap}`, … password ids | `Verdict::RefusedScheme` (deliberately) | Kelta writes only `{bcrypt}`, bare `$2a$` and `""` | `SELECT count(*) FROM user_credential WHERE password_hash <> '' AND password_hash !~ '^(\{bcrypt\})?\$2[aby]\$\d\d\$'` (repeat for `password_history`, `user_recovery_code.code_hash`, `oauth2_registered_client.client_secret`, `connected_app.client_secret_hash`) must be 0 |
| Minor-less `$2$` bcrypt | no match | never written | covered by the regex above |
| Any GCM IV length in `enc:v1` | 12 bytes only (`Unsupported` otherwise) | `EncryptionService` only writes 12 | Decrypt every `enc:v1` value once during the rehearsal (dry run): 0 failures |
| Module signing algorithm: any JCA name or curve | `Ed25519`, `SHA256withRSA`, `SHA256withECDSA` on P-256 | the UI and Makefile produce only these. The JAR SPI is being removed anyway | `SELECT DISTINCT algorithm FROM tenant_module_signing_key` ⊆ those three |
| HS384/HS512 headers on LiveKit webhooks (Nimbus `MACVerifier`) | HS256 only | LiveKit signs HS256 | none |
| A `Double` in the archive canonical JSON | integers only | the archive holds strings, `Integer`, `Long` and booleans | none; re-hash the stored bytes, don't re-serialize |

## 4. What `kn-migrate-from-kelta` must know

**Carry these values over byte for byte** (env or secrets, not the database):
- `KELTA_ENCRYPTION_KEY`. It is base64 of 32 bytes; Java's decoder tolerates missing padding,
  and so does `java::BASIC`. The same key serves worker and auth. Without it every `enc:v1`
  column is lost: credentials, OAuth tokens, IdP and connected-app secrets, TOTP secrets, SMTP
  settings, mailbox secrets.
- `JWK_SET`. Keep the `kid` and the key, so relying parties and tenant frontends that cache
  `/oauth2/jwks` keep validating. If the set holds one RSA key with private members (as
  today), `parse_oidc_jwk_set` takes it as-is; the CRT members are recomputed. Note that
  Spring's `NimbusJwtEncoder` refuses a set with more than one matching signing key unless
  the header names a `kid`, so today's set holds exactly one.
- `KELTA_MODULE_SIGNING_KEY`. External modules pin its JWKS. The kid is the RFC 7638
  thumbprint, so the same PEM gives the same kid with no stored state.
- The four HMAC secrets: tracking, visit, VERP and ALTCHA. Use the raw env string as the key
  and **never base64-decode it**, even though it looks like base64. Unsubscribe links in sent
  campaigns and VERP replies on old threads keep arriving for months; rotating either secret
  breaks them. Only the ALTCHA key (10-minute challenges) can rotate freely.
- `KELTA_PUSH_VAPID_*`. Browsers bind each push subscription to the VAPID public key
  (`applicationServerKey`), so a new key silently orphans every `push_device` row. `d` is a
  `BigInteger`-style scalar and may decode to 31 bytes; left-pad it (`vapid_key_from_d`).
- `KELTA_LIVEKIT_API_SECRET` (UTF-8 bytes), and the APNs `.p8` and FCM service-account keys
  (PKCS#8 only).
- SAML SP cert and key (PKCS#8 only). IdPs hold the SP cert from today's metadata.

**Copy as-is (no transformation):**
- PAT `token_hash` / `token_prefix`. These are unkeyed SHA-256 hex, so PATs survive, as the
  roadmap requires.
- `scim_client.token_hash`, `connected_app_token.token_hash`, `portal_login_token.token_hash`,
  `push_device` (device token, p256dh, auth).
- All bcrypt columns, including `connected_app.client_secret_hash`, which is bare `$2a$`: the
  `{bcrypt}` prefix is added only at match time. Rust's `password::verify` accepts both forms.
- `user_totp_secret.secret`: `enc:v1` of the base32 **text**, not the raw bytes. The Rust TOTP
  path decrypts and then base32-decodes case-insensitively, like commons-codec.
- `user_recovery_code.code_hash`. Normalise the presented code (`trim` + lowercase) before
  matching; the hashes were made from the lowercase form.
- `tenant_module_signing_key` and `tenant_module.jar_signature`, only if the JAR SPI is still
  present at cutover. Otherwise archive them.

**Fix while migrating** (security debt found by the inventory; none blocks compatibility):
1. **Plaintext private keys in `tenant.settings`** (`push.fcm.privateKey`,
   `push.apns.authKey`, #21). Move them into the vault (a credential row, encrypted) and strip
   them from the JSONB.
2. **Plaintext flow-webhook secrets** in `triggerConfig` (#23). Move them to the vault and
   keep a reference in the flow.
3. **Plaintext one-time tokens** (reset, invite, email verification, #22). Either expire them
   at cutover, which is simplest because everyone signs in again anyway, or hash them in place
   with SHA-256 and switch lookups to the hash, like PATs and portal tokens.
4. **`ENCRYPTED` fields are stored in plaintext today** (#2). `FieldEncryptionService` is never
   wired (`KeltaRuntimeAutoConfiguration.java:157` passes `null`), so tenant columns of type
   `ENCRYPTED` hold cleartext. If Kelta Next implements the type, the migrator must encrypt those
   columns in place. If Kelta Next keeps the dormant format, `field::FieldMasterKey` already reads it.
5. **No key id on `enc:v1`.** Write a versioned envelope in Kelta Next (for example
   `enc:v2:<kid>:<iv>:<ct>`, with AAD = table/column/row id) and keep reading `v1`. A
   background re-encrypt can retire `v1` later. Never reuse `v1` for a second key.
6. **SMS OTP is unsalted SHA-256 of a 6-digit code** (900 000 values, trivially reversible).
   Rows are short-lived, so drop in-flight codes at cutover. Kelta Next should store
   HMAC(server key, code) or rely on TTL plus attempt limits.
7. **`KELTA_INTERNAL_TOKEN` is compared with `String.equals`** at
   `InternalPortalSignupController.java:76`. Use `java::ct_eq` (constant time) in Kelta Next.
8. **Baseline admin hash.** The seeded `BASELINE_HASH` is the public hash of `password` (the
   reference publishes it). V204 invalidated it on default tenants. Assert that no
   `user_credential.password_hash` equals it after migration.

**Drop** (per the roadmap): `oauth2_authorization` and consent rows, sessions and refresh
tokens. Everyone signs in once. Connected-app and registered-client **client secrets** survive
(#3, #4), so client-credentials integrations keep working.

**Java behaviours the Rust code reproduces** (`src/java.rs`). Each one silently changes a MAC
or a match if it is missed:
- `Base64.getDecoder()` is lenient: padding is optional and non-canonical trailing bits are
  accepted. The `base64` crate's `STANDARD` engine rejects both. Use `java::BASIC` / `java::URL`.
- `String.compareTo` is **UTF-16 code-unit order**. It differs from Rust `str` order once
  non-BMP characters meet U+E000–U+FFFF (emoji vs. `ﬁ`). Both the flow-webhook canonical query
  and the archive JSON depend on it.
- `URLDecoder` decodes `+` as a space, decodes runs of `%XX` as UTF-8 (lossy), and fails on a
  bad escape.
- `String.split` drops trailing empty strings. `String.trim` strips only chars ≤ U+0020.
  `getMimeDecoder` skips non-alphabet characters.
- `new String(bytes, UTF_8)` replaces malformed input with U+FFFD rather than failing.
- bcrypt over 72 bytes: Spring 7 refuses to **encode** it but **matches** by truncation, and
  `bcrypt::verify` truncates the same way. Kelta Next writes argon2id (`{argon2}` PHC, verified
  here), which has no 72-byte limit.

## 5. Dependency notes

- **RUSTSEC-2023-0071 (Marvin attack) on `rsa` 0.9.** It allows timing-based private-key
  recovery and has no patched 0.9 release (see `rsa-0.9.10/README.md`). Verifying RSA
  signatures (SNS, JAR keys, the gateway checking RS256) is not affected. Signing with the OIDC
  RSA key in `kn-identity` is. Options:
  - **(a)** Use jsonwebtoken's `aws_lc_rs` backend for the identity signer (constant-time RSA).
  - **(b)** Switch OIDC signing to ES256 with a new kid, publish the RSA key for verification
    only during an overlap, then retire it.
  - **(c)** Wait for `rsa` 0.10 stable.

  `cargo-deny` will flag this. Decide before Phase 2.
- **Two RustCrypto generations.** jsonwebtoken 11 (`rust_crypto`) is built on p256 0.13, rsa 0.9
  and sha2 0.10, so this crate keeps the asymmetric stack, `aes-gcm` 0.10 and `hmac` 0.12 on
  that generation. `totp-rs` 6 and `argon2` 0.6 pull in the newer generation (digest 0.11, sha2 0.11,
  hmac 0.13) internally. Both generations compile into the binary. That is harmless, but
  `cargo-deny` `multiple-versions` needs an allow-list entry until jsonwebtoken moves.
- The roadmap's integration crates `async-stripe`, `livekit-api`, `web-push`, `a2` and
  `altcha-lib-rs` all take their keys in the encodings this spike verified: UTF-8 secret bytes,
  a base64url VAPID scalar, and PKCS#8 `.p8` files. Phase 6 should still run this crate's vector
  tests against whichever crate it adopts, because formats drift in exactly those edges.

## 6. Layout

```
spikes/g-crypto-compat/
  java/gen-vectors.sh                      Java harness: compiles the reference sources + VectorGen
  java/src/io/kelta/spike/VectorGen.java   vector generator (self-checks against the reference)
  java/src/io/kelta/{worker,auth,modules}/…Spike.java   package bridges into private methods
  vectors/*.json                           13 vector files (synthetic keys, pinned commit)
  crates/kn-crypto-compat/src/
    envelope.rs       enc:v1 (#1)                  field.rs        dormant per-tenant AES-GCM (#2)
    password.rs       DelegatingPasswordEncoder    digest.rs       SHA-256 token digests
    signed_tokens.rs  tracking / visit / VERP / ALTCHA
    webhooks.rs       Stripe / generic HMAC / flow webhook / SNS
    jose.rs           OIDC, module assertion, APNs, FCM, VAPID, LiveKit, PKCE
    totp.rs  webpush.rs  module_jar.rs  saml.rs  canonical_json.rs
    java.rs           the Java behaviours the formats depend on
  crates/kn-crypto-compat/tests/vectors.rs one or more tests per vector file (16)
```

Results on this machine (2026-10-31):
- `cargo test`: 16/16 vector tests and 6/6 unit tests pass.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` are clean.
- A full regenerate-then-test cycle (`java/gen-vectors.sh && cargo test`) passes. Signatures
  and real-clock fields (generic-mail `t`, LiveKit `exp`, APNs/FCM `iat`) change on each
  generation, and the tests read them from the vectors.
