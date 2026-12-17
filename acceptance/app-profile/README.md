# app-profile acceptance suite (kn-dev spec p10/15 R31, R32)

The reference client of the customer app profile (`kn-protocol/docs/app-profile.md`): Node, no
browser, public API only. `support/reference-client.ts` registers an app as an admin, signs in
through the issuer's pages with PKCE (the org-tree suite's `support/sign-in.ts` driver), reads
`/api/me`, fetches and validates `/api/openapi.json`, generates types with `openapi-typescript`,
exceeds a per-app budget, calls a deprecated fixture operation, opens the realtime socket and runs a
CORS preflight. `tests/profile.spec.ts` is the executable form of the profile: each case is named by
the profile section it proves (`app › <section> › <behaviour>`) and tagged `forSlice('p10/15')`.

Environment: `support/reference-client.ts`'s header. It borrows the org-tree suite's helpers, so
install `acceptance/org-tree` as well as this suite (`npm ci` in both).

Skipped cases (each names its reason in the report):

- `app › push › registration is admitted for a first-party app token`: spec p10/15 R30 (b), a tenant's
  own app ids for push, is not built in kn-notify (the key `native.*.app-ids` is also the platform
  client's redirect-scheme list, so widening it to tenants needs a separate key).
- `app › deprecation › …`: needs `DEPRECATED_FIXTURE`, a deprecated operation the stack serves.
- Every sign-in case: needs `OIDC_ISSUER`.

Not yet run on a stack. The DPoP cases (`app › dpop › …`) and the private-use-scheme case
(`app › native › …`) of the profile need a client that builds DPoP proofs and a native redirect: they
are written in the profile's `Test:` lines and not in this file yet.
