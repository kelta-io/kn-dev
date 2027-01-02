# config/ — plan and apply, bundles, the git workflow, managed by git

Playwright `request` specs for kn-dev slices p2/31, p2/36, p2/37 and p6/03:
[`specs/p2/31-plan-apply.md`](../../specs/p2/31-plan-apply.md),
[`specs/p2/36-bundles.md`](../../specs/p2/36-bundles.md),
[`specs/p2/37-git-workflow.md`](../../specs/p2/37-git-workflow.md) and
[`specs/p6/03-sandboxes.md`](../../specs/p6/03-sandboxes.md). Kelta Next only.

p6/03's 28 cases (`tests/sandboxes.spec.ts`, `forSlice('p6/03')`) are drafts from its spec, which
awaits Craig's review: they typecheck and list, and have never run against a stack. They create
sandboxes of `API_BASE_URL`'s tenant and archive each one; an archived sandbox's name stays taken,
so every name is unique per run. The invitation and the sandbox admin's sign-in are
`acceptance/auth/tests/sandbox-admin.spec.ts`.

p2/31's cases are built: they run with `KN_PHASE=2` and `KN_SLICES` unset or naming `p2/31`. p2/36's and
p2/37's are drafts: their specs await Craig's review, and they have never run against a stack. Each
describe takes `forSlice('p2/<n>')` (`support/slices.ts`, a re-export of `../support/slices.ts`:
`../gate/test/slices.test.mjs` checks it), so a case skips until the stack has its slice. No
case is in a gate list yet. For the drafts, attribute names, routes and errors are the specs' §7
proposals, and the implementer may correct a case in the slice's PR with its spec.

The internal rules (locks, races, crash points, digest vectors) are unit tests in kn-core; the
specs' §6 name them.

## Environment

| Variable | Needed by | Value |
|---|---|---|
| `API_BASE_URL` | every case | base URL up to, not including, `/api`: `<edge>/<tenant slug>` |
| `API_TOKEN` | every case | a signed-in access token of a System Administrator of that tenant, not a PAT |
| `PAT_TOKEN` | the PAT case | a PAT of that administrator; the case skips without it |
| `SECOND_ADMIN_TOKEN` | the sandbox owner case | a signed-in access token of a second System Administrator of that tenant; the case skips without it |
| `MEMBER_TOKEN` | the permission cases | a Standard User of that tenant; they skip without it |
| `EMPTY_BASE_URL`, `EMPTY_TOKEN` | the round trip, the sample | a second tenant holding only what provisioning gave it, and its System Administrator |
| `PLATFORM_TOKEN` | the break-glass cases | a platform admin; without it a `block` case leaves the tenant at `block` |
| `PLATFORM_BASE_URL` | the break-glass cases | the base URL the platform admin signs in through, when its tenant is not `API_BASE_URL`'s (default `API_BASE_URL`) |
| `KN_CONFIG_BIN` | the CLI and packages-page cases | the candidate `kn` binary, never a command string |
| `UI_USERNAME`, `UI_PASSWORD` | the packages-page cases | the System Administrator behind `API_TOKEN`, signed in through the shell and the issuer's form |
| `KN_SAMPLE_BUNDLE` | the sample | a packed `*.kn-bundle.tgz` from `samples/` |
| `KN_PHASE`, `KN_SLICES` | every case | what the stack has built |

Use a stack nothing else depends on: cases make and delete `acc_cfg_…` collections, apply whole
trees, and move the tenant through `config.managed-by-git`. One worker: a whole-tenant plan
compares every config item, so no other case may write config while one runs.

## Files

| File | Checks | Spec |
|---|---|---|
| `tests/plan.spec.ts` | a plan's input, steps, destructive flags, access section, digest and admission | p2/31 |
| `tests/range-keys.spec.ts` | a collection's `rangeKeys` in the tree and its DDL line in a plan | p2/48 |
| `tests/apply.spec.ts` | the digest binding, destructive consent, atomicity, the pipeline, the apply log and history | p2/31 |
| `tests/round-trip.spec.ts` | export, apply to an empty tenant, export again is byte-identical | p2/31, README → Definition of done |
| `tests/cli.spec.ts` | `kn config plan` and `apply`: exit codes, the private plan file, symlinks, the token | p2/31 |
| `tests/bundles.spec.ts` | provenance, upgrades, requirements, seeds, pack, the sample | p2/36 |
| `tests/packages-page.spec.ts` | `/setup/packages` in a browser: the plan apart, the destructive tick, stale and blocked applies, the seed checkbox, a seed failure in history, export | p2/36 |
| `tests/git-workflow.spec.ts` | `kn config pull`, an applied head, drift | p2/37 |
| `tests/managed-by-git.spec.ts` | the setting's modes, its exemptions, break-glass, the state singleton | p2/37 |
| `tests/sandboxes.spec.ts` | sandboxes: create, refresh plans and refreshes, the owner rule, archive, admission, the session rule, the quota | p6/03 |
| `support/api.ts` | environment, the HTTP call and error helpers | — |
| `support/platform.ts` | the platform admin of the break-glass cases, on its own base URL | — |
| `support/tree.ts` | export, plan, apply, and edits of a file set | — |
| `support/fixtures.ts` | collections, fields and records through the tenant API | — |
| `support/bundle.ts` | a bundle as a client sends it; sealed scratch trees, installs and seed records | — |
| `support/browser.ts` | the packages page's sign-in through the shell | — |
| `support/cli.ts` | the `kn` binary, run without a shell | — |
| `support/sandboxes.ts` | create, wait, refresh plans and refreshes, archive | — |
| `support/slices.ts` | `forSlice`, `sliceBuilt`: re-exported from `../support/slices.ts` | — |

## Inventory rows

Row ids from [`inventory/features.yaml`](../../inventory/features.yaml). Test paths are relative
to `config/`; `extract_acceptance.py` reads this table as `kn-dev:acceptance/config/<test>`.

| Test | Inventory rows |
|---|---|
| `tests/plan.spec.ts` | `core.storage.schema-migrations`, `core.tenancy.packages` |
| `tests/range-keys.spec.ts` | `core.metadata.range-keys` |
| `tests/apply.spec.ts` | `core.storage.schema-migrations`, `core.tenancy.packages` |
| `tests/round-trip.spec.ts` | `core.tenancy.packages` |
| `tests/cli.spec.ts` | `core.tenancy.packages`, `cli.metadata-commands` |
| `tests/bundles.spec.ts` | `core.tenancy.packages`, `core.tenancy.tenant-templates` |
| `tests/packages-page.spec.ts` | `core.tenancy.packages` |
| `tests/sandboxes.spec.ts` | `environments.sandboxes` |
| `tests/ui-hierarchies.spec.ts` | `shell.tree` |
| `tests/plan-warnings.spec.ts` | `core.storage.schema-migrations`, `cli.metadata-commands` |

Slice p2/37 has no inventory row of its own (its spec, §1), so `tests/git-workflow.spec.ts` and
`tests/managed-by-git.spec.ts` are not in this table.
