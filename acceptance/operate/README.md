# Operate: what an operator does to a running platform

Spec [p8/44](../../specs/p8/44-data-safety.md), slices 44a and 44b. The suite upgrades a platform and
rolls it back, restores a database from a backup, and keeps several copies in NATS, then looks at it
as a signed-in user.

It starts real stacks, so it is no gate suite, needs no fixtures, and every case skips unless
`KN_OPERATE=1`. Each file makes its own compose project with free ports and deletes it, data
included, at the end. It touches no other stack. Each release runs with its own commit's compose files
and its published image, `ghcr.io/kelta-io/kn:<commit>`.

```bash
npm ci
KN_OPERATE=1 KN_OPERATE_FROM=<commit> KN_OPERATE_TO=<commit> npm test
```

| Variable | |
|---|---|
| `KN_OPERATE` | `1` runs `upgrade.spec.ts` |
| `KN_OPERATE_FROM` | the release that runs first (a full commit id with a published image) |
| `KN_OPERATE_TO` | the release it is upgraded to; the one release of the other files |
| `KN_OPERATE_RESTORE` | `1` also runs `restore.spec.ts`. Goes when slice 44a is built |
| `KN_OPERATE_REPLICAS` | `1` also runs `replicas.spec.ts`. Goes when slice 44b is built |

It needs Docker with Compose v2 on the machine that runs it, and a checkout that holds both commits.
Nothing runs it in CI yet: slice 44b adds the nightly job.

**Status:** written with the spec. Run on 2027-01-01 with published images: with one commit as both releases, all
four cases of `upgrade.spec.ts` pass; with two commits between which a system collection was added, the
first case fails, as the spec's finding E4 says. The other two files are type-checked only.

## Inventory rows

| Test | Inventory rows |
|---|---|
| `tests/upgrade.spec.ts` | `platform-ops.upgrade-check` |
| `tests/restore.spec.ts` | `platform-ops.scheduled-backups`, `core.erasure.anonymize` |
| `tests/replicas.spec.ts` | — (an operator's setting of Kelta Next's own) |
