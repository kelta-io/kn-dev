# Samples

Sample bundles (spec [p2/36](../specs/p2/36-bundles.md) R26): each `samples/<name>/` is a
sealed config tree, as `kn config export` writes it, with its seed records in `seed/`
(`seed/<collection>/k~<key>.json`, R13). [`bundles.json`](bundles.json) gives each sample's
version, title and description. Generic only: no tenant, customer or brand (rule 0).

```bash
kn config bundle pack --dir samples/tasks --name tasks --version 1.0.0 --title Tasks \
  --description "Projects and their tasks: a small generic sample." --out tasks.kn-bundle.tgz
```

The gate packs `tasks` with the candidate `kn` for the config suite's sample case
(`acceptance/gate/env.sh`, `KN_SAMPLE_BUNDLE`).

| Sample | Holds |
|---|---|
| `tasks` | collections `projects` (`name`, `description`) and `tasks` (`title`, `done`, `due_date`, `project` → `projects`); 2 projects and 3 tasks |

## Staging tree

`staging-tree/` is not a bundle. It is the tree a configuration repository holds (spec
[p2/37](../specs/p2/37-git-workflow.md) R21, runbook [`docs/config-repo.md`](../docs/config-repo.md)):
item files only, with no `config-tree.json` (a repository never commits one) and no `seed/`.
`config-staging.yml` plans and applies it to staging's sample tenant with `--mode full`, then
checks drift. It holds the `tasks` sample's collections and fields; change those with `tasks`.
Collection `idPrefix` values are immutable. Preserve the existing staging sample prefixes when
refreshing either tree, and use the same prefixes on the isolated tenant that produces the export.
Seeded rows of the `readOnly` types (activity sources, components, event types, permissions) are
never in a tree (spec p2/08 Tree membership), so a full plan neither names nor deletes them. If a
pin seeds a writable item into the tenant, refresh with `kn config pull --path samples/staging-tree
--environment staging`, then copy `tasks`' items back.
The tenant's `config.managed-by-git` is a guard setting, which a PAT writes only through an
approved plan, so it is not in the tree: a platform admin sets it to `block` on the tenant.

To change a sample, apply it to an empty tenant, change it there, and export it again with the
same roots (`projects`, `tasks`, closure `dependants-with-dependencies`): the tree's
`config-tree.json` seals every file, so a hand edit is refused.

The seal also names each type's schema hash, so a slice that changes the `collections` or `fields`
schema re-seals the samples in the same PR (otherwise `kn config plan --bundle` answers `422`: "the
schema of collections differs from the target's"). On an empty tenant of the new core: `kn config
plan --dir` and `apply` the tree without `seed/` (rows a bundle installs are not exportable), with
`types.<type>.schemaHash` in a scratch copy of `config-tree.json` set to the server's (an export
of any one collection shows it), then `kn config export` with the same roots, and copy its files
over the sample's, keeping `seed/`. Check it as the gate does: `bundle pack`, `plan --bundle`,
`apply`, and a second `plan --detailed-exitcode` exits `0`.
