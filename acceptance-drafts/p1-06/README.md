# Acceptance drafts — P1.06 tenants, users, `/api/me`

Spec: [`../../specs/p1/06-tenants-users-me.md`](../../specs/p1/06-tenants-users-me.md) (reviewed
2026-11-01). Only `/api/me` is external contract here: `api/me.spec.ts` is `@contract` and must
pass on today's Kelta first. Every other draft is a Kelta Next suite and runs on Kelta Next only
(spec §6; spec 03 Q22).

The review of 2026-11-01 added the caller identity cases (`kn/api/caller-identity.spec.ts`), the
read-only collection cases (`kn/api/system-collections.spec.ts`), the `@contract` `403` case of
R26, and the negative cases of review finding 13 in `tenants.spec.ts` and `users.spec.ts`.

**None of these has run yet.**

## Where each file goes

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | none: each suite's own support (Landing) | shared environment and helpers | — |
| `api/me.spec.ts` | `api/`, merged into `tests/endpoints/apps-me.spec.ts` | `@contract`: today's Kelta first, then Kelta Next | R22, R23, R25, R26, R28, C10 |
| `kn/api/me.spec.ts` | `kn/api/` | Kelta Next suite | R27, C17 |
| `kn/api/tenants.spec.ts` | `kn/api/` | Kelta Next suite | R1–R6, R9, R10, C2–C6, C9–C11 |
| `kn/api/users.spec.ts` | `kn/api/` | Kelta Next suite | R12–R18, R21, C12–C16, C19, C23 |
| `kn/api/system-collections.spec.ts` | `kn/api/`, merged into spec 03's `system-collections.spec.ts` | Kelta Next suite | X1, C10, C17, C25 |
| `kn/api/caller-identity.spec.ts` | `kn/api/` | Kelta Next suite | C22, internal API |
| `kn/platform/provisioning.sh` | `kn/platform/` | Kelta Next suite; bash + curl + jq + psql, sources P1.02's [`lib.sh`](../p1-02/lib.sh) | R3, R4, C1, C7, C8, C17, C26 |

Rules covered elsewhere are not repeated here:

- R7 (own tenant only) and R8 (anonymous view): spec 03's `kn/api/system-collections.spec.ts`
  and spec 04's `tenant-settings.spec.ts`.
- R6's unknown-slug `@contract` case: slice 10's (`edge.tenant-resolution`).
- R11, R19, R20, R24, C18, C20, C21 and C24: kn-core tests (spec §6).
- The assertion's own checks (C22: audience, expiry, skew, key rotation, `tid` against the URL
  tenant): kn-sdk-rust and kn-core tests. A black-box client cannot sign an assertion; the
  drafts check only that forged headers are ignored.
- The edge's principal cache (spec Q4: `reloaded`, tenant-wide drops, TTL): slice 10's tests.

The events of this slice are internal subjects, and no draft reads NATS:

- `kn.config.tenants.changed.<tenantId>`;
- `kn.config.platform-admins.changed`;
- `kn.inval.principal.<userId>`.

The drafts check their effects black-box instead: a new tenant becomes reachable through the
edge, and a deactivated user's token is refused.

## When each one runs

- **`@contract` (`api/me.spec.ts`)**:
  - On today's Kelta now, through kn-acceptance's `make contract-oracle`. It must pass twice in
    a row, each time on a fresh stack.
  - On Kelta Next at the Phase 1 gate, once slices 06, 08, 09a and 10 have landed.
  - Every case needs `API_TOKEN`. The member cases need `MEMBER_TOKEN`; the platform case needs
    `PLATFORM_TOKEN`; the R26 `403` case needs `NO_API_ACCESS_TOKEN`.
- **`kn/api/*.spec.ts`**: when slice 06 lands on a stack with slices 08 and 10. Cases that wait
  on a later slice stay in and skip with that reason, read from `KN_SLICES` (see `support.ts`):

  | Case | Waits for |
  |---|---|
  | `tenants.spec.ts › the first admin can claim the tenant` | slice 09a's claim link (spec P2) |
  | `users.spec.ts › a deactivated user's token stops working` | slices 09a and 10 |
  | `me.spec.ts › what /api/me says matches what the API enforces`, its settings part | slice 04 |
  | `caller-identity.spec.ts`, both cases | slice 10 |

  Each case that creates a tenant or a grant needs `ALLOW_MUTATION=1` and `PLATFORM_TOKEN`,
  `users.spec.ts › a tenant admin cannot change a platform admin's email or status` included.
  Two cases run only on a stack shaped for them:

  - `tenants.spec.ts › the last platform admin cannot be removed`: exactly one grant.
  - `tenants.spec.ts › suspending the tenant of the last platform admin is refused`: every grant
    in the platform admin's own tenant. A wrong stack locks its platform admins out (recover with
    09a's bootstrap grant command), so run it on a throwaway stack.
- **`kn/platform/provisioning.sh`**: once the platform tenant API answers. Its
  `tenancy.admin-profile` case needs `ALLOW_MUTATION=1` and slice 04's platform setting writes.
  Its failed-create case sends an `adminEmail` outside the pattern and needs no mutation flag.

Output:

- The shell script prints one `PASS`, `FAIL` or `SKIP` line per case, then the detail. It exits
  non-zero only when a case failed (P1.02's convention).
- The Playwright specs report through Playwright.

## Fixtures

- **Tenant A.** `API_TOKEN` is a System Administrator of tenant A, `MEMBER_TOKEN` a Standard
  User of tenant A, and `NO_API_ACCESS_TOKEN` a Minimum Access user of tenant A (no
  `API_ACCESS`). Today's Kelta has no other way to make them than kn-acceptance's
  `provisionTenant` and `claimMember` (invite mail). On Kelta Next:
  - The tenant comes from `POST /api/admin/tenants`, which answers `ACTIVE` at once (spec C1).
  - Its admin and the member claim their accounts through slice 09a's claim link (spec P2).

  These are fixtures, not contract, so they may differ per stack (spec §8).
- **The platform admin.** `PLATFORM_TOKEN` on today's Kelta is the default tenant's admin, whose
  profile grants `MANAGE_TENANTS`. On Kelta Next it is a user with a `platform_admin` row: the
  bootstrap admin of slice 09a, or a user a platform admin granted (spec C10). Never use a
  tenant A admin there: `api/me.spec.ts › a tenant admin holds its admin permissions` checks
  that `API_TOKEN` is not a platform admin.
- **Users.** The users drafts make their own users with unique `example.com` emails (RFC 2606)
  and deactivate them at the end. Kelta Next has no user delete (spec C12).
- **Tenants.** The tenant drafts make tenants with slugs `acc-p106-…` and set each one
  `DECOMMISSIONED` at the end. Kelta Next has no tenant delete (spec 02 Q11), so their rows stay:
  run them on a throwaway stack.
- **Shared users.** `tenants.spec.ts › platform admins are granted and revoked` grants tenant A's
  admin the platform-admin grant and removes it in a `finally`. Other suites running at the same
  time can see the admin as a platform admin meanwhile. `users.spec.ts › a tenant admin cannot
  change a platform admin's email or status` grants a fresh tenant A user and revokes it in a
  `finally`. A revoked grant keeps its row (spec C26), so these runs leave revoked rows.

## Landing in kn-acceptance

- `api/me.spec.ts` merges into `api/tests/endpoints/apps-me.spec.ts`. That file's
  `GET /api/me/identity` and `GET /api/me/permissions` tests become the `@contract` cases, and
  the draft's other cases join them.
  - It switches to that suite's support: `fixtures.ts` (`otherApi` is the tenant A admin, `anon`
    the anonymous client, `api` the platform admin), `errors-support.ts` (`ownTenant`,
    `createUser`, `claimMember`, `profileId` for the member) and `shape.ts`.
  - The shape files `me-identity.json` and `me-permissions.json` stay as they are. The draft's
    exact-keys checks say the same thing.
  - Update `api/README.md`'s `@contract` table.
- `kn/api/*.spec.ts` and `kn/platform/provisioning.sh` go under `kn/api/` and `kn/platform/`.
  `provisioning.sh` sources `lib.sh` from its own folder there: set `KN_PLATFORM_LIB`, or change
  the default when landing.
- `api/support/tenants.ts` gets the Kelta Next branch of `provisionTenant` (spec §8). Without it
  no `@contract` suite that provisions a tenant can run on Kelta Next.

## Running

### `@contract` on today's Kelta

From a container on kn-acceptance's compose network (`make up seed` first):

```bash
export API_BASE_URL=http://kelta-gateway:8080/<tenant A slug>
export API_TOKEN=<tenant A admin token>            # a provisioned tenant, not the default one
export MEMBER_TOKEN=<tenant A Standard User token>
export NO_API_ACCESS_TOKEN=<tenant A Minimum Access user token>
export PLATFORM_TOKEN=<default tenant admin token>
export PLATFORM_BASE_URL=http://kelta-gateway:8080/<default tenant slug>
npx playwright test api/me.spec.ts
```

### Kelta Next

```bash
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
export MEMBER_TOKEN=<tenant A Standard User token>
export NO_API_ACCESS_TOKEN=<tenant A Minimum Access user token>
export PLATFORM_BASE_URL=http://<kn edge>/<platform admin's tenant slug> PLATFORM_TOKEN=<platform admin token>
export KN_SLICES=01,02,03,04,05,06,07,08,10          # what the stack has built; unset at the gate
export ALLOW_MUTATION=1                              # throwaway stack only
npx playwright test api/me.spec.ts kn/api/

export PGHOST=postgres PGDATABASE=<db> ADMIN_USER=<superuser> ADMIN_PASSWORD=<pw>
kn/platform/provisioning.sh
```

Run each once per topology: split and all-in-one (`kn`). `SETTLE_MS` (default 2000) bounds how
long a new or suspended tenant may take to reach the edge (spec C11).

## First-run notes

- If today's Kelta answers `/api/me/identity` with a `profileId` that is not the tenant's System
  Administrator profile id for a provisioned tenant's admin, the fixture's admin is not on that
  profile. Fix the fixture, not the expectation.
- `kn/api/tenants.spec.ts › create refuses a slug outside the pattern` expects an error at the
  slug pointer, not a fixed code. Kelta Next's generic validator answers `pattern`, or
  `maxLength` for the 64-character case. Pin the code once slice 08's error catalog is settled.
- The users drafts assume `profileId` is accepted as an attribute on `POST /api/users`, as
  kn-acceptance's `createUser` sends it today. If slice 08 serves references only as
  relationships, only `support.ts` changes.
- `provisioning.sh` reads the admin profile's name from `GET /api/admin/settings/tenancy.admin-profile`
  (spec 04's read document), and falls back to the seeded `System Administrator`.
- `api/me.spec.ts` asserts each refused system permission is `false`. If today's Kelta omits a
  row for a profile (a tenant provisioned before a permission was added), the fixture tenant is
  too old: provision a fresh one.
- `system-collections.spec.ts` sends `profileId`, `permissionName` and `granted` as the
  attributes of `profile-system-permissions`. The read-only stage answers before the body is
  read, so only the list filter `filter[profileId][eq]` depends on those names.
- `caller-identity.spec.ts` forges `Kn-Assertion` with `alg: none`. The edge must strip it before
  any check; a `401` from the edge's own JWT check of the bearer is also a pass for the
  anonymous case.
