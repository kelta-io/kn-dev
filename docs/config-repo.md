# A tenant's configuration repository

Runbook for running one tenant's configuration from git (spec `specs/p2/37-git-workflow.md`).
Pull requests replace promotions and approvals: a reviewed commit is what applies.
Whole trees are `kn config`; a per-item edit from a terminal is `kelta config <type> apply|delete`
(kn-cli, spec `specs/p5/20-cli-config-commands.md`), one plan and apply of the items form.

## Layout

The repository holds the tree at a `path` of your choice: item files, sidecars, and one overlay
per environment (`environments/e~<env>.json`). `config-tree.json` is never committed: every pull
request would conflict on its hash list. The tree is authored; the server derives what it needs.

Start it from the tenant as it is:

```bash
git init tenant-config && cd tenant-config && git commit --allow-empty -m start
KN_API_TOKEN=… kn config pull --base-url https://<app origin>/<slug> --checkout . --environment production
git add -A && git commit -m "config: first pull"
```

`kn config pull` makes the checkout's item, sidecar and selected-overlay files equal the tenant's
export, keeps every other overlay and every other file, and writes no manifest. It refuses a
directory that is not a git work tree, uncommitted changes under `--path`, and any symlink. It never
commits or pushes; an interrupted pull leaves a dirty tree that `git checkout .` restores.

A value new to one overlay is not copied to the others: the next plan of another environment
refuses with `OVERLAY_MISMATCH`, naming the item. Add the value to each overlay in the same pull
request.

## Saving from the UI

A tenant can also write its tree to the repository itself (spec `specs/p3/15-git-connector.md`):
the setup page **Git** (`/config-git`) runs **Save to git**, which exports the tree, compares it
with the base branch by git blob id and commits only what differs, as one commit on the
environment's save branch (`kelta/save/<env>` by default), with one pull request into the base
branch. It writes the same files `kn config pull` writes (the same managed-path rule, no
`config-tree.json`), so a save and a pull never disagree. The pull request is then reviewed and
merged like any other, and the plan and apply workflows below take it from there.

- **Connection**: six tenant settings, local to the environment and never in the tree:
  `config.git.credential` (a `github-token` credential in the tenant's vault: a fine-grained
  token on this repository with Contents and Pull requests read and write), `config.git.branch`
  (empty: the default branch), `config.git.path` (the `--path` above), `config.git.environment`,
  `config.git.branch-prefix` and `config.git.allow-public-repository` (a public repository would
  publish the whole configuration; refused unless set).
- **The save branch is the connector's.** It moves only by fast-forward, so a ruleset that blocks
  force pushes does not break saves. A commit someone else adds to it fails the next save with
  `GIT_BRANCH_MOVED`: merge or close the pull request, delete the save branch, and save again.
- **Drift**: the seeded scheduled job `config-git-drift` compares the tree with the base branch
  daily and stores only counts; the page shows the latest run.

kn-core's `docs/config-git.md` has the codes, limits and the audit entries.

## Credentials

Two PATs per environment, each in its own GitHub Environment limited to the default branch
(Settings → Environments → Deployment branches → selected branches → the default branch). That
limit is the control: a pull request's own workflow can then never read either token. The
workflow's first steps read each Environment's policy and stop when one is open, which detects a
mistake and prevents nothing.

| Environment | Secret `KN_API_TOKEN` owned by | Holds |
|---|---|---|
| `config-plan-<env>` | a user with `API_ACCESS`, `VIEW_SETUP` and a grant-reading permission (in practice `VIEW_ALL_DATA`) | can plan, cannot apply; it still reads records, so it is sensitive |
| `config-<env>` | a user with what an apply needs: `API_ACCESS`, `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_USERS` or `MODIFY_ALL_DATA`, each written setting's `writePermission` (in practice a System Administrator) | applies; add required reviewers here |

## The workflows

Three small callers of kn-dev's reusable `.github/workflows/config.yml`, pinned to a reviewed
kn-dev commit, with `kn-image` by digest (`distribution.yaml` → `services.kn.image`):

```yaml
# .github/workflows/config-plan.yml: runs from the default branch after a pull request's checks
on:
  workflow_run:
    workflows: [CI]
    types: [completed]
jobs:
  production:
    uses: kelta-io/kn-dev/.github/workflows/config.yml@<commit>
    with:
      operation: plan
      environment: production
      base-url: https://<app origin>/<slug>
      kn-image: ghcr.io/kelta-io/kn@sha256:<digest>
      plan-github-environment: config-plan-production
    permissions: { contents: read, packages: read, pull-requests: write, statuses: write }
    # Each Environment's KN_API_TOKEN reaches only the job running in it.
    secrets: inherit
```

- **Plan** (`workflow_run`): never from the pull request's own workflow file. It stops unless the
  head is this repository's, since `workflow_run` receives secrets even for a fork. It plans the
  head as data (`kn config plan --mode full --detailed-exitcode`), comments counts and keys on the
  pull request (one comment per environment, updated in place) and sets the commit status
  `config plan / <environment>`. Make that status a required check. No value reaches the comment.
- **Apply** (`push` to the default branch; `operation: apply`, `apply-github-environment:
  config-<env>`): job `plan` writes the plan to the run summary, job `apply` waits for the
  Environment's reviewers and sends that exact digest. A target that moved in between is
  `PLAN_STALE` and the run stops. Order environments with `needs:` between calls: a failed apply
  stops the next ones. Fix forward with a commit; `git revert` and a merge is the undo (a dropped
  column stays dropped).
- **Drift** (`schedule`; `operation: drift`): plans the default branch's head; a non-empty plan
  fails the run with the keys in its summary. GitHub's failed-run notice is the alert.

### A destructive plan

Any delete, reset, replace or access change stops at `plan`. A person then:

1. reads the plan in the stopped run's summary;
2. runs `kn config approve --base-url … --issuer … --dir . --environment <env> --mode full
   --digest <digest>` on the same commit, signing in in a browser;
3. starts the apply workflow by `workflow_dispatch` with `plan-digest: <digest>` and
   `allow-destructive: true`, in the same protected Environment.

A digest that differs from a fresh plan refuses the run. An environment without reviewers so
applies only non-destructive plans unattended.

### Adding a range key over existing rows

A `rangeKeys` item added to a collection that already holds overlapping rows fails: in the
console with `400 rangeOverlap`, in a git apply as a failed apply step after the merge (a plan
cannot see the rows). Query first. For a key `plan` with `startsOn` and `endsOn` on table `<t>`
(DATE columns, closed ranges; use `tstzrange(from, to, '[)')` for DATETIME):

```sql
SELECT a.id, b.id FROM "<t>" a JOIN "<t>" b
  ON a.id < b.id AND a.tenant_id = b.tenant_id AND a.plan = b.plan
 AND daterange(a.starts_on, a.ends_on, '[]') && daterange(b.starts_on, b.ends_on, '[]');
```

Fix the pairs it lists (and any row whose end is before its start), then apply.

## Managed by git

Set the tenant's `config.managed-by-git`:

- `off` (default): the UI and the API write config as usual.
- `warn`: setup pages show a banner, and `GET /api/admin/config/state` counts config changes since
  the last apply (the drift, without computing a tree). A UI-created item then shows as a
  destructive delete at the next merge: `kn config pull` and a pull request, or an approval.
- `block`: a user's config write outside an apply is `403 CONFIG_MANAGED_BY_GIT` on every path,
  and bundles are refused. Platform admins and personal items (a saved view) are exempt.

The setting is a guard setting: a PAT writes it only through an approved plan. Under `block` only
an apply or a platform admin changes it. Break-glass is a platform admin on a signed-in session
writing it through `/tenants/{id}/setting-values`, with history and audit.

## Bundles

A bundle (`*.kn-bundle.tgz`, spec p2/36) is a sealed tree plus seed records. Pack one from an
export and its `seed/` folder, deterministically:

```bash
kn config export --base-url … --output crm --root collections:accounts --closure dependants-with-dependencies
kn config bundle pack --dir crm --name crm --version 1.0.0 --out crm-1.0.0.kn-bundle.tgz
kn config plan --base-url … --bundle crm-1.0.0.kn-bundle.tgz --environment default --out plan.json
kn config apply --base-url … --bundle crm-1.0.0.kn-bundle.tgz --plan plan.json
```

`--no-seed` leaves the seed records out. A `block`ed tenant takes a bundle's content through its
repository instead. kn-dev's `samples/` holds the generic samples.
