# Spike (f): `samael` as the `kn-identity` SAML service provider

**Verdict: PASS on the pass criterion, with four conditions. Security sign-off is not given.**
`samael` 0.0.22 (xmlsec feature), wrapped in a small axum SP, completes SP-initiated SSO,
IdP-initiated SSO, SP-initiated SLO and IdP-initiated SLO against Keycloak 26.8.1. The
roadmap fallback ("SAML lands last behind its interop suite") is not triggered by the
criterion. The attack corpus (XSW variants, comment injection, foreign-key signature,
entity payloads) was **not run** in this spike (§6). The SAML slice must not ship until it is.

Conditions for the `kn-identity` SAML spec:

1. **Own a wrapper crate.** samael validates a response but leaves policy to the caller.
   The wrapper must add a replay cache, a browser-bound request store, the per-message
   solicited/unsolicited decision, a refusal of IdPs with no signing cert, a future
   `IssueInstant` check, all SLO processing and its own SP metadata (§4). The spike's
   wrapper is 1,552 lines.
2. **Patch or replace three samael gaps** before tenants rely on them (§4.1):
   - The XML signature template hardcodes a SHA-1 digest. Keycloak rejects samael-signed
     POST-binding AuthnRequests (HTTP 400, "Error validating signature"). The spike patches
     the template.
   - Decryption supports only AES-128 (CBC, GCM) with RSA-OAEP-MGF1P/SHA-1 (and RSA 1.5).
     Keycloak's default algorithms (AES-256-GCM, xmlenc11 RSA-OAEP) fail.
   - An encrypted assertion signed only inside the encryption fails. samael verifies
     signatures before it decrypts and never checks a signature inside the decrypted
     assertion.
3. **Accept a non-static image.** xmlsec1, libxml2 and OpenSSL are C libraries. No static
   musl build was achieved. The SP runs on Debian 12 (glibc, xmlsec 1.2.37) and on Alpine
   3.24 (musl, dynamic, xmlsec 1.3.11) with identical results (§5).
4. **Run the attack corpus and a second IdP** as the Phase 5 gate. The harness here is
   library-agnostic over HTTP, so it can host that corpus and test a pure-Rust
   alternative unchanged (§7).

| Criterion item | Result | Evidence |
|---|---|---|
| SP-initiated SSO, signed AuthnRequest, HTTP-Redirect | **PASS** | `sp_init_redirect` |
| SP-initiated SSO, signed AuthnRequest, HTTP-POST | **PASS** after the SHA-256 template patch | `sp_init_post`; unpatched: Keycloak HTTP 400, "Error validating signature" |
| IdP-initiated SSO, accepted only when the provider allows it | **PASS** | `idp_init_allowed`, `idp_init_disallowed` |
| SP-initiated SLO (signed LogoutRequest; IdP's signed LogoutResponse verified) | **PASS** | `slo_sp_initiated`: SP and Keycloak sessions both end |
| IdP-initiated SLO (Keycloak front-channel LogoutRequest; SP answers signed) | **PASS** | `slo_idp_initiated` |

Stack: rustc 1.99.1, edition 2024, `unsafe_code = "forbid"` (zero `unsafe` in the spike's
crates; samael's xmlsec wrapper has 41 `unsafe` sites, plus the `libxml` 0.3.3 FFI crate).
samael 0.0.22, openssl 0.10.81, bindgen 0.72.1, quick-xml 0.41.0, axum 0.8.9, tokio 1.54.1,
reqwest 0.12.28, chrono 0.4.45. Keycloak `quay.io/keycloak/keycloak:26.8.1`. 33 checks,
30 pass. The 3 failures are samael gaps, listed in §4.1. Clippy is clean.

## Re-run

```bash
cd spikes/f-samael-saml
export CARGO_BUILD_JOBS=6
bash scripts/run.sh                    # ~35 s after the first build; writes out/results.json
SP_RUNTIME=alpine bash scripts/run.sh  # same checks, SP as a musl build on Alpine 3.24
KEEP=1 bash scripts/run.sh             # leave kn-spike-f-keycloak / kn-spike-f-sp running
```

The script generates fresh keys and passwords, builds in the `kn-spike-f-builder` image (the
host needs no xmlsec packages), starts Keycloak on 127.0.0.1:18481 and the SP on
127.0.0.1:18480, runs the harness and removes both containers. It creates no volumes or
networks. Override the ports with `SP_PORT` / `KC_PORT`. The three `kn-spike-f-*` images are
kept for re-runs.

## 1. What was built

```
crates/kn-saml-sp      the SP (lib + bin spike-f-sp): axum router over samael
  acs.rs               response validation policy around ServiceProvider::parse_xml_response
  provider.rs          IdP from metadata URL, metadata file, or today's inline columns
  slo.rs               LogoutRequest/Response writing, Redirect + POST verification
  metadata.rs          SP metadata export
  mapping.rs           attribute mapping (today's FederatedUserMapper.mapSamlUser + groups)
  store.rs             pending requests, sessions, replay cache, pending logouts (in memory)
  web.rs xml.rs keys.rs config.rs urls.rs main.rs
crates/saml-harness    spike-f-harness: `gen` writes the Keycloak realm + SP config from one
                       scenario table; `run` drives a scripted browser and a mock IdP
docker/                builder (Debian 12), alpine-build, alpine-runtime Dockerfiles
scripts/               run.sh (one-shot), cargo.sh (cargo inside the builder image)
```

**URL shapes match today's kelta-auth** (Spring Security SAML2 defaults):

| Purpose | Path |
|---|---|
| Start SSO | `GET /saml2/authenticate/{tenantId}:{providerId}` |
| ACS (HTTP-POST) | `POST /login/saml2/sso/{tenantId}:{providerId}` |
| SP metadata | `GET /saml2/metadata/{reg}` and `GET /saml2/service-provider-metadata/{reg}` |
| SP entity id | `{baseUrl}/saml2/service-provider-metadata/{reg}` |
| SLO endpoint (GET Redirect, POST) | `/logout/saml2/slo/{reg}` |
| Logout initiator | `GET /logout/saml2/initiate?post_logout_redirect_uri=…` (same-origin only) |

**Provider settings.** Field names follow today's `saml_provider` columns: `idp_entity_id`,
`sso_url`, `slo_url`, `idp_certificate`, `name_id_format`, `email_attribute`,
`profile_attribute`, `active`. The spike adds `idp_metadata_url`, `idp_metadata_file`, a
certificate *list*, `allow_idp_initiated`, `authn_request_binding`,
`want_encrypted_assertions`, `first_name_attribute`, `last_name_attribute`,
`groups_attribute`, `clock_skew_seconds` and `max_issue_delay_seconds`.

**Keys.** The SP signing pair uses today's format (spike g row 32): X.509 PEM plus PKCS#8
RSA PEM. A second pair decrypts assertions. Today's SP has no decryption key.

**Keycloak realm** (generated): two RSA signing keys (`kn-key-a` priority 200, `kn-key-b`
priority 100), users `alice` and `bob` (`@example.test`), groups `engineering` and `admins`,
and one SAML client per scenario. Every client requires a signed AuthnRequest and maps
email, firstName, lastName and groups.

## 2. Results

All 33 checks, from `out/results.json` (Debian run). The Alpine run is identical.

### 2.1 Flows against Keycloak 26.8.1

| Check | Result | Notes |
|---|---|---|
| SP-initiated, Redirect, signed AuthnRequest | PASS | Keycloak verified the query signature |
| SP-initiated, POST, signed AuthnRequest | PASS | needs the SHA-256 template patch (§4.1) |
| RelayState round trip | PASS | 41-char opaque RelayState echoed; a changed RelayState → `saml_relay_state_mismatch` |
| InResponseTo bound to the browser | PASS | browser B's response posted from browser A → `saml_in_response_to_invalid`; from B → accepted |
| SP-initiated response posted twice | PASS | second post → `saml_no_matching_request` (request consumed) |
| IdP-initiated, allowed | PASS | also: replay → `saml_replay`; RelayState `/app/from-idp` honoured; absolute RelayState ignored |
| IdP-initiated, not allowed | PASS | `saml_unsolicited_not_allowed` |
| SP-initiated SLO | PASS | 5 hops; the Keycloak session also ends (login form shows again) |
| IdP-initiated SLO | PASS | Keycloak logout → front-channel LogoutRequest → SP → signed LogoutResponse → Keycloak |
| Response signed + assertion signed | PASS | Keycloak default (2 signatures) |
| Assertion signed only | PASS | samael reduces to the signed assertion |
| Response signed only | PASS | |
| Encrypted, AES-128-GCM + RSA-OAEP-MGF1P | PASS | client configured to samael's algorithms |
| Encrypted, Keycloak defaults | **FAIL** | Keycloak sends `xmlenc11#aes256-gcm` + `xmlenc11#rsa-oaep` → `saml_decrypt_failed` |
| Encrypted, inner assertion signed only | **FAIL** | no outer signature → `saml_signature_invalid` |
| NameID emailAddress / persistent / unspecified | PASS ×3 | persistent value `G-<uuid>`; unspecified value = username |
| Attribute mapping (email, first, last, groups) | PASS | Keycloak sends one `Attribute` element per group; the mapper merges them |
| IdP metadata import from URL | PASS | both signing certs, SSO + SLO endpoints read |
| IdP metadata import from XML file | PASS | |
| SP metadata export | PASS | served on both paths; Keycloak's `client-description-converter` reads back clientId, ACS, SLO, signing cert, encryption cert and "client signature required" |
| IdP signing-key rollover | PASS | key B promoted: metadata (A+B) and inline (A+B) providers keep working with no reload; a provider pinned to A alone → `saml_signature_invalid`; after restore, A-only works again |

### 2.2 Validation checks (mock IdP)

The mock IdP builds responses from samael's own schema types and signs them with samael's
signer (SHA-256 template), with a key the SP trusts for tenant 2. Skew is 120 s; maximum
issue delay is 90 s.

| Check | Result |
|---|---|
| Baseline response accepted | PASS |
| `NotBefore` 60 s ahead → accepted; 300 s ahead → `saml_not_yet_valid` | PASS ×2 |
| `NotOnOrAfter` 60 s past → accepted; 300 s past → `saml_expired` | PASS ×2 |
| `IssueInstant` 200 s old → `saml_issue_instant_too_old` | PASS |
| `IssueInstant` 1 h in the future → refused | **FAIL**: accepted; samael checks only "too old" |
| Audience / Recipient / Destination / Issuer for someone else → refused with the matching code | PASS ×4 |
| No signature at all → `saml_signature_invalid` | PASS |

Timing: the 33 checks take 3.5 s in total. The first SP-initiated login takes 877 ms
(Keycloak warm-up); later Keycloak logins take 82–210 ms. The rollover check takes 497 ms.

## 3. How the wrapper uses samael

- **Validation:** `ServiceProvider::parse_xml_response` with an algorithm allow-list
  (RSA-SHA256/384/512). samael verifies every `Signature` element against the IdP certs and
  continues on a copy reduced to signed content only. It then checks Destination, Issuer,
  Status, IssueInstant age, Conditions, Audience, bearer SubjectConfirmation (Recipient,
  NotOnOrAfter, InResponseTo) and decrypts `EncryptedAssertion`.
- **Solicited or not:** samael's `allow_idp_initiated` switches off *every* InResponseTo
  check. The wrapper peeks at the unverified root. With an `InResponseTo`, it must match a
  request this browser started (cookie `kn_saml_req` plus the server store), and the wrapper
  re-checks the verified SubjectConfirmationData value. With none, the provider must allow
  IdP-initiated SSO.
- **Replay:** `(IdP entity id, assertion ID)` is kept until the latest NotOnOrAfter plus skew.
- **Hardening in the wrapper:** messages with a `DOCTYPE` are refused before any parser sees
  them; inflated messages are capped at 512 KiB; providers without a signing cert are
  refused at load (samael would skip verification); request IDs carry 160 random bits.
- **SLO:** the wrapper writes LogoutRequest/LogoutResponse itself and signs the Redirect
  query with samael's `sign_url`. It verifies inbound Redirect messages with samael's
  `UrlVerifier` (after pre-checking parameters) and inbound POST messages with samael's
  reduce-to-signed. Issuer, Destination, IssueInstant window, NotOnOrAfter, InResponseTo
  and Status are checked by the wrapper.

## 4. samael gaps and fixes

### 4.1 Gaps that failed or needed a patch in this run

| # | Gap | Effect | Fix | Effort |
|---|---|---|---|---|
| 1 | `Signature::template` hardcodes a SHA-1 digest | Keycloak (JDK 21) rejects signed POST AuthnRequests; the SP's own allow-list rejects samael-signed responses | patch the digest after `template()` (done, 6 lines); upstream: a digest parameter | hours |
| 2 | Decryption: AES-128-CBC/GCM only; RSA-OAEP-MGF1P (SHA-1) or RSA 1.5 key transport | Keycloak's defaults (AES-256-GCM, xmlenc11 RSA-OAEP) fail | add AES-192/256 (CBC, GCM) and xmlenc11 RSA-OAEP with digest/MGF parameters via the `openssl` crate; drop RSA 1.5 | 1–2 days with tests |
| 3 | Signatures are verified before decryption only | an encrypted assertion signed only inside fails; this is a common IdP configuration | decrypt, then verify the decrypted assertion's signature in context | 2–3 days with tests |
| 4 | `IssueInstant` in the future is not checked | a response dated 1 h ahead is accepted | wrapper check against skew (5 lines); upstream patch | hours |

### 4.2 Gaps the wrapper already covers

| Gap | Wrapper behaviour |
|---|---|
| No replay cache | in-memory `(issuer, assertion id)` cache; spec: NATS KV `create` with TTL |
| One switch disables all InResponseTo checks | decided per message (§3) |
| Unsigned responses accepted when the IdP metadata has no signing cert | provider refused at load |
| AuthnRequest IDs have 32 random bits (`id-{u32}`) | 160-bit IDs |
| No SLO processing | wrapper (`slo.rs`) |
| `LogoutRequest` parses `SessionIndex` as an attribute, has no `NotOnOrAfter`; the writer puts `SessionIndex` before `NameID` and does not escape `NameID` | wrapper writes messages and peeks `SessionIndex` / `NotOnOrAfter` |
| `UrlVerifier` panics on a missing `SigAlg`/`Signature` and on a parsed but unimplemented SigAlg | parameters pre-checked; only RSA-SHA256 accepted |
| `UrlVerifier` re-encodes query values instead of verifying the bytes as received | works with Keycloak; an IdP that percent-encodes differently would fail; spec: verify raw bytes |
| `ServiceProvider::metadata()` hardcodes `AuthnRequestsSigned="false"`, marks the encryption key `use="signing"`, uses one cert for both, offers POST-only SLO, adds a 48 h `validUntil` | wrapper builds its own metadata from samael's types |
| `AuthnRequest::post()` writes unescaped HTML | wrapper renders its own form |
| No clock injection (`Utc::now()` throughout) | time rules are tested through the mock IdP only |
| chrono types in the API (Kelta Next convention is `jiff`) | conversion at the wrapper boundary |
| `openssl` is a hard dependency even without the xmlsec feature | none; OpenSSL ships in every build |

### 4.3 Maintenance signal

samael is pre-1.0 (0.0.x) and has one crates.io owner. Its xmlsec binding uses bindgen at
build time and pins `libxml = "=0.3.3"`. The fixes in §4.1 are small enough to send upstream.
A fork (`kn-samael`) is the fallback if they do not land.

## 5. xmlsec and the image

**Build needs** (Debian 12 builder): `libxmlsec1-dev` 1.2.37, `libxml2-dev` 2.9.14,
`libssl-dev` 3.0.22, `libclang-dev` 14 (bindgen loads libclang at build time), `pkg-config`.
The build script calls `xmlsec1-config --cflags`.

**Runtime needs**: `libxmlsec1`, `libxmlsec1-openssl`, `libxml2`, OpenSSL 3. On Debian,
libxml2 also pulls `libicuuc`/`libicudata` (18 MB), `libxslt`, `liblzma` and `zlib`.

| Image option | Result | Size |
|---|---|---|
| Static musl binary on `distroless/static` (the roadmap Build row) | **not achieved** | — |
| glibc binary on `distroless/cc` plus the xmlsec `.so` set | feasible, not built | binary 5.4 MB stripped + 21 MB of libraries |
| musl binary (dynamic) on Alpine 3.24 | **built and passed 30/33** | binary 5.3 MB stripped; runtime image 12.3 MB |

Why the static musl build failed:
1. Alpine's xmlsec 1.3.11 has no static archive. It is built with
   `XMLSEC_CRYPTO_DYNAMIC_LOADING=1`, so it loads `libxmlsec1-openssl.so` through libltdl at
   run time. `ldd` does not list it, but the runtime image must contain it.
2. bindgen loads libclang dynamically. On a musl host, build scripts are static by default
   and cannot `dlopen`. The workaround (`-C target-feature=-crt-static`) also makes the
   final binary dynamic. Splitting host and target flags needs nightly `-Zhost-config`, or a
   glibc host cross-compiling to musl with musl-built static C libraries.
3. A static build therefore means building xmlsec (`--disable-crypto-dl --enable-static`),
   libxml2 (`--without-icu`) and OpenSSL from source for musl.

Estimate: 1–2 days to get a reproducible static build, then owning three C libraries' CVE
updates. libxml2 has a steady CVE stream.

**Plainly:** xmlsec is a blocker for "static musl on distroless" and not a blocker for
shipping. If Kelta Next keeps that Build row for identity, the SAML crate must be pure Rust.

**Pure-Rust candidates** (seen on crates.io, not tested): `bergshamra` 0.11.1 (XML-DSig +
XML-Enc, RustCrypto or aws-lc backends, BSD-2); `gamlastan` 0.9.1 (SAML on bergshamra, same
author); `saml-rs` 0.6.1 and its fork `risaml` 0.7.0 (SP + IdP on bergshamra); `xml-sec`
0.3.0 (pure Rust, `no-unsafe` feature); `saml` 0.1.0-alpha.1 ("no libxml2/xmlsec C build
chain"). All six were first published in 2026 (February to September). None has the
deployment history of xmlsec.

## 6. Security review status

The brief listed these attack checks. **None was executed in this spike:**

| Attack | Status |
|---|---|
| XML signature wrapping (XSW variants) | NOT RUN |
| Comment injection in NameID | NOT RUN |
| Unsigned assertion inside a signed response | NOT RUN |
| Signature by a different key | partly covered: the rollover check proves a response signed by a key outside the trust list is refused (`saml_signature_invalid`); no forged-signature corpus was run |
| XXE / entity expansion | NOT RUN; the wrapper refuses any message with a `DOCTYPE` before parsing |

From reading samael's code, its design is the right shape: every `Signature` element must
verify, processing continues on a copy that keeps only signed content, duplicate and
non-NCName `ID` values are refused, and reference URIs are bare `#id` fragments. That is a
code reading, not a test result. Run a maintained attack corpus (for example the SAML Raider
XSW set) against the wrapper as part of the `identity/` acceptance suite. Get the reviewer
bot's spec review before the slice ships (security repo, no auto-merge).

## 7. Could samael back a SAML IdP too?

**Today's Kelta has no SAML IdP.** Connected apps are OAuth/OIDC clients
(`ConnectedAppRegisteredClientRepository`). kelta-auth has no endpoint that receives an
AuthnRequest. The `status.md` row for SAML 2.0 SSO describes only per-tenant IdP
configuration, with Kelta as the SP.

If Kelta Next adds one, samael is a toolkit, not an IdP:
- It has: AuthnRequest parsing and verification (`idp::verified_request`, `sp_extractor`),
  a response builder, the schema types and the signer. The spike's mock IdP used the types
  and the signer successfully.
- It lacks: SubjectConfirmationData `NotOnOrAfter` in the builder (samael's own SP rejects
  the builder's output), a SHA-256 digest (gap 1), assertion encryption, SLO, IdP metadata
  export and session tracking.

Expect a wrapper the size of this SP's again. Use the same harness, with roles reversed.

## 8. Decisions for the `kn-identity` SAML spec

**Library and build**
1. **Library.** samael 0.0.22 behind a `kn-saml` wrapper crate, pinned exactly, with §4.1
   fixed by upstream PRs or a fork. Alternative: run this harness against a pure-Rust
   candidate (§5) first, and pick that if it passes and the static image matters.
2. **Image.** Choose `distroless/cc` plus the xmlsec `.so` set, Alpine, or pure Rust.
   Record the choice in the Build row.

**Compatibility surface**
3. **URLs and entity id.** Keep today's shapes (§1). Today the entity id comes from the
   request base URL, so a custom domain changes it. Keep that for compatibility, and
   document it for admins.
4. **Provider settings.** Today's columns plus the new ones in §1. Defaults: migrated
   providers get `allow_idp_initiated = true` (today accepts unsolicited responses);
   new providers default to `false`.
5. **Attribute mapping.** Merge repeated `Attribute` elements. Match `Name`, then
   `FriendlyName`. Map groups to profiles the way OIDC providers do today
   (`groupsClaim`, `groupsProfileMapping`).

**Security rules**
6. **Algorithms.** Signatures: RSA-SHA256/384/512 with SHA-256+ digests; refuse SHA-1.
   Key transport: RSA-OAEP only; refuse RSA 1.5.
7. **Times.** Skew and maximum issue delay are settings with seeded defaults. Confirm the
   values against today's Spring Security behaviour. Refuse a future `IssueInstant` beyond
   skew.
8. **Replay.** `(IdP entity id, assertion ID)` in NATS KV, inserted with `create` and a TTL
   of NotOnOrAfter plus skew, so two pods cannot both accept one assertion. As far as the
   spike could tell from the reference code, nothing in kelta-auth checks replay today.
9. **Request binding.** The pending AuthnRequest lives in the pre-auth session (NATS KV),
   bound to the browser. The cookie must be `SameSite=None; Secure`; today's session cookie
   is `SameSite=None` for the same reason.
10. **Keys.** The SP signing pair and a new decryption pair are vault credentials
    (`Secret<T>`). Each holds a current and a next certificate, so metadata can publish the
    next cert ahead of a rollover. IdP certs are a list per provider.
11. **IdP metadata.** Import by URL with an enforced timeout. Refresh on a schedule and on
    demand through `ConfigChanged`. Decide whether signed metadata must be verified.

**Logout and verification**
12. **SLO.** Send by HTTP-Redirect (today's parity); accept Redirect and POST. End the local
    session when logout starts. The IdP's LogoutRequest ends sessions by (registration,
    NameID, SessionIndex). `post_logout_redirect_uri` must be same-origin.
13. **Error codes.** The `saml_*` codes in `acs.rs` / `web.rs` go into the JSON:API error
    catalogue.
14. **Interop suite.** Start `kn-acceptance/identity/saml` from this harness. Add the attack
    corpus (§6) and more IdPs (Entra ID, Okta, ADFS, Shibboleth, Authentik). Run the
    acceptance tests on today's Kelta first, as the spec workflow requires.

## 9. Limits of this spike

- One IdP (Keycloak). Other IdPs encode, sign and encrypt differently.
- Attack corpus not run (§6).
- Inbound POST-binding SLO (`slo::verify_post`) exists but was not exercised: Keycloak used
  Redirect both ways.
- Stores are in memory on one process. The NATS KV design is a spec decision, not tested.
- No JIT provisioning: the SP maps attributes and stops. Today's `FederatedUserMapper`
  provisioning tail is out of scope.
- The scripted browser does not enforce cookie `Secure`/`SameSite` rules.
- One shared host; the timing numbers are indicative only.
