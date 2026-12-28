# The customer app profile (kn-dev spec p10/15)

The normative profile of an app a tenant builds and runs outside the platform shell: a web app on
its own origin, or a native app (iOS, Android), using the public API alone. It is short and
checkable: each section names the test of the reference client (`acceptance/app-profile/`) that
proves it, and a profile change without a suite change fails review. "Spec pN/NN" names another
slice; `Rn` is a rule of spec p10/15.

## 1. Register the app

One `connected-apps` item per app (an admin signed in with `amr` `oidc`; a change that widens an app
needs that session, `403 CONNECTED_APP_NEEDS_SESSION` otherwise):

| Member | Value for a customer app |
|---|---|
| `clientType` | `public` (a native or browser app keeps no secret; a same-site backend-for-frontend is a `confidential` app) |
| `grantTypes` | `["authorization_code", "refresh_token"]` |
| `redirectUris` | web: `https` (or a literal-loopback `http` URI, any port); native: the private-use scheme of your reverse domain (RFC 8252 §7.1). Exact match. |
| `scopes` | `openid profile email api` |
| `firstParty` | `true` when you build and operate the app: no consent screen, and its sessions list in `GET I/device-sessions` (R1). Its tokens stay `amr` `app`. |
| `requireDpop` | `true` for a native app: the code and every refresh are proved by a key held in the device's secure hardware (R2) |
| `browserSessionBound` | `false` only with `requireDpop`: signing out of a browser does not end the app (R3) |
| `refreshIdleTimeoutSeconds`, `refreshMaxAgeSeconds` | shorten the tenant's refresh limits for this app, never lengthen them (R5) |
| `signsDocuments` | `true` (needs `firstParty`) to let the app's sessions review and sign form documents (section 10) |
| `realtime` | `true` (needs `firstParty`) to open the realtime socket (R11) |
| `rateLimitPerMinute` | a per-app budget; null defers to the setting `edge.rate-limit.app-per-minute` (R16) |

Test: `app › profile › the whole profile runs end to end`; `app › connected apps › firstParty asks no consent and lists in device sessions`.

## 2. Sign in

The authorization code flow with PKCE `S256` (required of every client). Send `dpop_jkt` where
`requireDpop` is true. Check `state` and the `iss` parameter (RFC 9207) on the redirect. Redeem the
code at `POST I/oauth2/token` with the `code_verifier` and, under DPoP, a proof by the bound key.
A web app calls the token endpoint from the browser: the origins of its `https` (or loopback)
redirect URIs are allowed, without credentials, for every active public code-flow app (R8). A
refresh token is in the response body, never a cookie your script cannot read.

Test: `app › native › a private-use scheme redirect signs in with no platform setting`; `app › dpop › a bound app's code needs a proof, its refresh is bound, another key revokes the family, a lost rotation is retried`; `app › cors › a public app's origin gets CORS on token, revoke and userinfo without credentials`.

## 3. Boot reads and the context switch

After sign-in read `GET /api/me`, `GET /api/me/org-assignments?include=orgNode,profile` and
`GET /api/openapi.json`. To work at another org assignment, `POST I/oauth2/token` with
`grant_type=refresh_token` and `org_assignment`; `400 insufficient_user_authentication` means
re-authorize with `prompt=select_account`; any other value is `400 invalid_target` (spec p9/02).

Test: `app › profile › the whole profile runs end to end`.

## 4. Headers

Send `Authorization: Bearer`, `Accept: application/vnd.api+json`, `If-Match` on an update or delete,
and `X-Request-Id`. Read `Retry-After` and `X-RateLimit-*` on a `429`, and `Deprecation`, `Sunset`
and `Link: <…>; rel="successor-version"` on a deprecated operation.

A per-app budget (R16-R18): the setting `edge.rate-limit.app-per-minute` is the switch and the
default, in calls a minute for every app of the tenant; `null` (the default) means no per-app budget
and an app's own `rateLimitPerMinute` does nothing. An app's own number replaces the default for
that app. The budget is one more key of the same admission call as the tenant's and the member's:
all must admit, and a denial of the app's names itself in `meta.budget` (`app`) with `Retry-After`.
A tenant that limits one app only sets the default to the largest allowed value (1000000) and the
app's own number lower.

Test: `app › limits › a per-app budget answers 429 with Retry-After and meta.budget app`.

## 5. Refresh handling

Refresh once at a time (single flight). A lost answer is retried only with DPoP, which makes the
retry safe. `invalid_grant` ends the session: sign in again. A refresh token is single use; reuse
revokes its family.

Test: `app › dpop › a bound app's code needs a proof, its refresh is bound, another key revokes the family, a lost rotation is retried`; `app › refresh › an app's limits only shorten the tenant's`.

## 6. Files, realtime and push

Files: create an attachment, `PUT` the bytes to the presigned link, confirm, download by presigned
`GET`. Realtime: `wss://<api origin>/{slug}/ws/realtime`, the token in the `kn.bearer.<token>`
subprotocol with `kn.realtime.v1`, re-authenticate on close `4001`; an `app` token is admitted only
for an active `realtime` app (R13). Push: register the device at `POST /api/notify/push-devices`
(spec p10/13 owns delivery; R30 lists what this profile needs of it).

Test: `app › realtime › an app token opens the socket only when the app is active and realtime`; `app › push › registration is admitted for a first-party app token` (skipped until p10/13 builds it).

## 7. Errors

Every error is a JSON:API error object with a catalog `code` (`errors.yaml`; the `Error` schema of
your tenant's `GET /api/openapi.json` lists them) and `meta.requestId`. A validation rule's refusal
is `422 VALIDATION_RULE_FAILED` with `meta.rule` the rule's stable name: map it to your own text with
`x-kn-validation-rules` of the document. Tolerate codes, enum values and attributes you do not know.

Test: `app › openapi › the Error schema's code enum is the catalog's`; `app › openapi › validation rule names are listed, formulas never`.

## 8. CORS

Two places, both yours. The identity endpoints allow your registered web redirect origins by
themselves (R8). The tenant API allows the origins listed in the setting
`edge.cors.allowed-origin-patterns`; a connected-apps item you read carries `meta.warnings`
`API_ORIGIN_NOT_ALLOWED` for each of its web origins that setting does not match (R9). A custom host
is an identity origin but is not an API origin unless the setting lists it (R10).

Test: `app › cors › a web redirect origin the tenant patterns do not match shows API_ORIGIN_NOT_ALLOWED`; `app › cors › listing the origin clears it`.

## 9. Deprecation

Policy (R26): within one contract major a change to what an app sees is additive: a new optional
attribute, a new operation, a new error code, a new enum value, a new field type. An app tolerates
unknown attributes, enum values and codes. A removal or a meaning change ships as a new major beside
the old one (kn-protocol README), and the old one is deprecated for at least 180 days before it is
removed.

Mechanism (R27): an OpenAPI operation carries `deprecated: true`, `x-kn-sunset` (an RFC 3339 date)
and `x-kn-replaced-by` (an `operationId`). Its responses carry `Deprecation: true` (RFC 9745),
`Sunset: <HTTP-date>` (RFC 8594) and `Link: <…>; rel="successor-version"`, from the generated
`generated/deprecations.json`. A lint refuses a sunset fewer than 180 days after the commit that
introduced it and the removal of an operation whose sunset has not passed. A tenant's collections and
fields carry the optional boolean `deprecated` (display only), served by `collection-definitions` and
marked in the tenant document.

Observability (R28): the metric `kn_api_deprecated_calls_total{operation}` counts calls of
deprecated operations. The platform asks for no app version: a tenant that wants a minimum version
defines a client-exposed setting (`exposure: client`) and the app reads it at `/api/me/settings`.

Contract major (R29): the major of `openapi/core` `info.version`; the tenant document's
`info.version` is `<major>+<definition version>`. A change of major is announced here, in the PR that
makes it.

Changelog: none yet (contract major 2).

Test: `app › deprecation › a deprecated fixture operation answers Deprecation, Sunset and Link`; kn-protocol `scripts/deprecations.test.mjs`.

## 10. Fill and sign a form

The contract is `openapi/core/form-documents.yaml` (spec p6/17). The app draws the form itself; core checks it, draws the PDF and keeps
the evidence. Show the screens in this order:

1. **Find the form.** `GET /api/form-documents?filter[signer]=me`, then `GET /api/form-documents/{id}?include=form` for its fields, rules and
   values. A protected value arrives only as `{present, hint}`.
2. **Offer the whole blank form**, instructions included: `GET /api/form-documents/{id}/blank`.
3. **Fill.** `PATCH` the changed `answers` with `If-Match` from the last `ETag`. `null` brings the prefilled value back; an empty string
   leaves the box blank. An answer never changes the record: offer that correction yourself.
4. **Review.** `POST /api/form-reviews`. `422 FORM_INCOMPLETE` lists every problem by `meta.field`. On `201` keep the `challenge` in memory
   only, and show the PDF of `GET /api/form-reviews/{id}/file`.
5. **Sign.** Show the review's `statement` word for word **directly before** the signature, with nothing between them, then ask for the
   name and the typed or drawn signature as the last entry. `POST /api/form-reviews/{id}/signature` with the `challenge`, the
   `contentDigest` and `statementAccepted: true`. A lost answer is safe: send the same request again and get `200` with
   `meta.replayed: true`.
6. **Give the copy.** Fetch the signed PDF at `GET /api/documents/{id}/file` with the token and save it.

`409 FORM_REVIEW_ENDED` means review again. `403 SIGNATURE_NOT_ALLOWED` means the app is not a `signsDocuments` app, or the session is not the
person's own. Do not cache or log a review's PDF, its challenge or an answer.

Test: `acceptance/automation/tests/form-documents.spec.ts` (the routes); the app allow-list is kn-core's
`authz_it::form_documents::who_may_sign`.

## What an app must not do

Keep a refresh token in a cookie it can read, or put any token in a URL. Treat the tenant OpenAPI
document as data about shapes only: it carries no record, setting value or secret (R25).

Test: `app › openapi › the document holds no record, setting value, node id or other tenant's name`.

## Generators (R24)

`GET /{slug}/api/openapi.json` is an OpenAPI 3.1 document of the tenant's API as the caller may use
it (`Content-Type: application/vnd.oai.openapi+json;version=3.1.0`, `ETag` the definition version,
`If-None-Match` answers `304`, `?collection=<name>` narrows it). TypeScript: `kn-sdk-types
--from-openapi <url>` (the same `CollectionTypes` as `--base-url`) or `openapi-typescript`. Swift:
[swift-openapi-generator](https://github.com/apple/swift-openapi-generator). Kotlin:
[openapi-generator](https://openapi-generator.tech) `kotlin`.
Swift and Kotlin generation are documented here, not a CI gate (spec p10/15 §5 Q6).

Test: `app › openapi › the document validates as OpenAPI 3.1 and openapi-typescript compiles it`.
