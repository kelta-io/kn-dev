# Acceptance drafts — P1.07 (moved)

The p1-07 drafts now live in kn-acceptance (kelta-io/kn-acceptance#14, 2026-11-01):

- The `@contract` cases (R14, R16, R17) are in
  [`api/tests/user-collection-storage.spec.ts`](https://github.com/kelta-io/kn-acceptance/tree/main/api/tests).
  They pass on today's Kelta (`make contract-oracle`, twice on fresh stacks).
- The Kelta Next suites are in
  [`kn/api/`](https://github.com/kelta-io/kn-acceptance/tree/main/kn/api): `tests/collections.spec.ts`,
  `tests/fields.spec.ts`, `tests/collection-wizard.spec.ts`, `tests/collection-schema.spec.ts`
  and `support/collections.ts`.
- `user-tables.sh` and `reconcile.sh` are in
  [`kn/platform/`](https://github.com/kelta-io/kn-acceptance/tree/main/kn/platform).

Change them there.

None has run on Kelta Next yet: every HTTP case skips until `KN_SLICES` lists 06, 07, 08, 09a
and 10. Spec: [`../../specs/p1/07-collections-fields.md`](../../specs/p1/07-collections-fields.md)
§6 and §9.
