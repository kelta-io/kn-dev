# Acceptance drafts — P1.06 (moved)

The p1-06 drafts now live in kn-acceptance (kelta-io/kn-acceptance#12, 2026-11-01):

- The `/api/me` `@contract` cases are in
  [`api/tests/endpoints/apps-me.spec.ts`](https://github.com/kelta-io/kn-acceptance/tree/main/api/tests/endpoints)
  (R22, R23, R25, R26, R28, C10). They pass on today's Kelta first.
- The Kelta Next suites are in
  [`kn/api/`](https://github.com/kelta-io/kn-acceptance/tree/main/kn/api): `tests/tenants.spec.ts`,
  `tests/users.spec.ts`, `tests/me.spec.ts`, `tests/system-collections.spec.ts`,
  `tests/caller-identity.spec.ts` and `support/tenancy.ts`.
- `provisioning.sh` is in
  [`kn/platform/`](https://github.com/kelta-io/kn-acceptance/tree/main/kn/platform).

Change them there.

None has run on Kelta Next yet. Slice 06 is building, and its routes answer only through the
edge with a platform admin's token. So every case skips until `KN_SLICES` lists 06, 08, 09a and
10. Spec: [`../../specs/p1/06-tenants-users-me.md`](../../specs/p1/06-tenants-users-me.md) §6
and §9.
