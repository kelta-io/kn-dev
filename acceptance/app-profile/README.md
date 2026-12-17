# app-profile acceptance suite (kn-dev spec p10/15 R31, R32)

The reference client of the customer app profile (`kn-protocol/docs/app-profile.md`): Node, no
browser, public API only. `support/reference-client.ts` registers an app as an admin, signs in
through the issuer's pages with PKCE (the org-tree suite's `support/sign-in.ts` driver), reads
`/api/me`, fetches and validates `/api/openapi.json`, generates types with `openapi-typescript`,
exceeds a per-app budget, calls a deprecated fixture operation, opens the realtime socket and runs a
CORS preflight. `tests/profile.spec.ts` is the executable form of the profile: each case is named by
the profile section it proves (`app › <section> › <behaviour>`) and tagged `forSlice('p10/15')`.

Environment: `support/reference-client.ts`'s header. It keeps copies of the org-tree suite's helpers
(`support/org-tree.ts`, `support/sign-in.ts`; change both together): two installed copies of
`@playwright/test` cannot load in one run.

Skipped cases (each names its reason in the report):

- `app › push › …`: needs `OIDC_ISSUER`, and a stack whose kn-notify reads the tenant setting `notify.push.app-ids` (spec p10/15 R30 b; the case sets and removes it).
- `app › deprecation › …`: needs `DEPRECATED_FIXTURE`, a deprecated operation the stack serves.
- Every sign-in case: needs `OIDC_ISSUER`.

Not yet run on a stack; typechecked (`npm ci` here, then `npm run typecheck`).
