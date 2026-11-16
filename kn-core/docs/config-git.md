# Git connector (spec p3/15)

**Save to git** writes a tenant's configuration tree (spec p2/20) to a GitHub repository as one
commit on a save branch, with a pull request into the base branch. **Drift** compares the tree
with the base branch's head every day and stores only counts. Both use GitHub's REST API through
`kn-egress`; no `git` binary runs. Contract: kn-protocol `schemas/config-git/*`. The pure core is
the crate `core-config-git`; kn-core's host is `kn_core::config_git`.

## The connection (C1, C2)

Six tenant settings, each `allowedScopes: ["tenant"]`, `exposure: admin`, `guard: true` (a PAT
cannot write them, `403 DESTRUCTIVE_NEEDS_SESSION`) and `local: true`:

| Key | Default | Write permission | What |
|---|---|---|---|
| `config.git.credential` | `null` | `MANAGE_CREDENTIALS` | a `github-token` credential of the tenant (`x-kn-ref` `credentials`); its binding is the destination |
| `config.git.branch` | `""` | `CUSTOMIZE_APPLICATION` | the base branch; empty: the repository's default branch |
| `config.git.path` | `"."` | `CUSTOMIZE_APPLICATION` | the tree's folder in the repository, as `kn config pull --path` takes it |
| `config.git.environment` | `default` | `CUSTOMIZE_APPLICATION` | the overlay the export selects (spec p2/20) |
| `config.git.branch-prefix` | `kelta/save/` | `CUSTOMIZE_APPLICATION` | the save branch is `<prefix><environment>` |
| `config.git.allow-public-repository` | `false` | `MANAGE_CREDENTIALS` | a public repository would publish the whole configuration |

A branch value is 1 to 10 parts joined by `/` (a part is `[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)*`), and
no part ends in `.lock` (the `x-kn-check` `git-ref-name`). Naming a credential that does not exist
or is not a `github-token` is `400 reference`; deleting the credential the setting names is
`409 IN_USE`.

`local` is a setting-definition flag: the values are this environment's own. They are in no tree,
export or plan, a tree item for one is `422 ITEM_NOT_WRITABLE`, and `config.managed-by-git: block`
does not refuse them (no apply can write them). A local definition allows the scope tenant alone.

## Saving (C3–C8)

`POST /{slug}/api/config-git-pushes` with an optional `title` checks, in order: the caller's export
admission (`403`), the connection (`409 CONFIG_GIT_NOT_CONFIGURED`) and one live push per tenant
(`409 CONFIG_GIT_PUSH_IN_PROGRESS`, `meta.pushId`). One `TenantTx` then inserts the `QUEUED` row
with a copy of the connection (the credential's id and name, its normalized binding, the six
values, and `via`: `session` or `pat`), enqueues the queue job `core.config-git.push`, audits
`config-git.push-requested` and prunes the log to `config.git.pushes.keep`. It answers `201`.

`config-git-pushes` is a read-only log collection (`VIEW_SETUP`), read through the generic record
routes. Its rows show the status (`QUEUED`, `RUNNING`, `SUCCEEDED` with `outcome` `COMMITTED` or
`NO_CHANGES`, `FAILED` with `errorCode`), the branch, commit, pull request and counts.

Each attempt of the push handler (`kn_core::config_git::push`):

1. Re-checks the requester's admission and the connection, in a `TenantTx`. A PAT push is refused
   `NOT_PERMITTED` when any of the requester's PATs was revoked at or after the push was queued,
   or none created before it is still valid. A copied value that differs from the settings now is
   `CONFIG_GIT_CONNECTION_CHANGED`.
2. Exports the tree for the environment as the requester, and keeps the files under
   `core_config_tree::path::managed` (the rule `kn config pull` uses). A refused export opens no
   credential.
3. Opens the copied credential through the vault's `config.git` capability
   ([`vault.md`](vault.md) → `config.git`).
4. Runs `core_config_git::push::run`: the repository read (public and push access), the base
   head, the listing, the comparison by git blob id, then (re-checking 1 before the first write)
   the tree calls, the commit, the save branch and the pull request.

The commit's subject is the push's title, else the `ui-messages` entry `core.configGit.commitTitle`
in the tenant's default locale; its body is `core.configGit.commitSummary` and the trailer
`Kelta-Push: <push id>`. No user's name or email enters the repository. Before the first tree call
the push records `contentSentAt` and audits `config-git.content-sent`; a `COMMITTED` push audits
`config-git.pushed`.

The job's policy is `config.git.push.max-attempts` and `config.git.push.backoff-seconds` (doubled);
`config.git.deadline-seconds` bounds each attempt. `UNREACHABLE`, `TIMEOUT` and `GIT_SERVER_ERROR`
are retried, and every attempt starts over from step 1; every other code is final.

## The save branch (C7)

`config_git_save_branch` keeps, per tenant, repository and save branch, the head the connector last
set (`commit_sha`) and a commit it is about to set (`pending_sha`). It is never pruned and is not
config. The branch is ours when it is absent or its head is one of the two. A move is always a
fast-forward (parents `[head, baseCommit]`, `force: false`), so branch rulesets that block force
pushes do not break saves. One pull request per environment stays open and always holds the latest
save; a save with no changes closes it.

### Recovering from `GIT_BRANCH_MOVED`

Someone committed to the save branch, or it was moved by hand: the connector never overwrites it.
Merge or close the pull request, delete the save branch on GitHub, and save again: the next save
creates the branch from the base head.

## Drift (C9, C10)

The job type `core.config-git.drift` runs as the system, from the seeded scheduled job
`config-git-drift` (daily `41 4 * * *` UTC). Without `config.git.credential` it answers
`configured: false`. Otherwise it opens the credential the setting names, exports as the platform
(`core_authz::config_export::export_for_drift`, reached only with a `DriftExport` the drift module
makes), lists the base head and compares. Its output is counts and names only
(`configured`, `inSync`, `environment`, `repository`, `baseBranch`, `commit`, `written`, `removed`,
`unchanged`); it writes nothing to GitHub. Its deadline is the smaller of
`config.git.deadline-seconds` and 300 s.

## Codes (C11)

`CREDENTIAL_UNAVAILABLE`, `DESTINATION_BLOCKED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED`,
`GIT_RATE_LIMITED`, `REJECTED`, `INSUFFICIENT_ACCESS`, `GIT_REPOSITORY_NOT_FOUND`,
`GIT_REPOSITORY_EMPTY`, `GIT_REPOSITORY_PUBLIC`, `GIT_BRANCH_NOT_FOUND`, `GIT_BRANCH_CONFLICT`,
`GIT_BRANCH_MOVED`, `GIT_TREE_UNSUPPORTED`, `GIT_TREE_TOO_LARGE`, `GIT_SERVER_ERROR`,
`UNEXPECTED_ANSWER`, `NOT_PERMITTED`, `CONFIG_GIT_CONNECTION_CHANGED`, an export refusal's own code
(`EXPORT_*`), `DEADLINE_EXCEEDED`, `ABANDONED`, and `INTERNAL_ERROR` (a fault inside core that is
not worth a retry). No answer body from GitHub is stored, logged or answered.

## The client (C13)

`core_config_git::client::Client` is bound to one repository and one token. It is the only URL
builder: `<apiBaseUrl>/repos/<owner>/<name>/<path>`, each segment percent-encoded. Every call goes
through kn-core's `config_git::transport::EgressTransport` (`kn-egress`, `net.egress.*`,
`KN_TLS_EXTRA_CA_FILE`), within `config.git.call-timeout-ms` and `config.git.max-response-bytes`.
Rate limits are read first (`429`, or `403` with `retry-after` or `x-ratelimit-remaining: 0`): the
client waits when the wait ends before the attempt's deadline, else fails `GIT_RATE_LIMITED`.
Answers are checked field by field. The pull request link is derived from the binding, never read
from GitHub.

## Limits (C16)

Platform settings: `config.git.call-timeout-ms` (15000), `config.git.deadline-seconds` (180),
`config.git.max-response-bytes` (32 MiB), `config.git.max-request-bytes` (16 MiB),
`config.git.max-tree-entries` (20000), `config.git.push.max-attempts` (3),
`config.git.push.backoff-seconds` (30), `config.git.pushes.keep` (100). A value outside a
definition's bounds is clamped when read.

## The page (C15)

The seeded view `core.config-git` (`/config-git`, `CUSTOMIZE_APPLICATION`, in the data model setup
category beside the packages page) is kn-shell's `kn.config-git`: the six settings, Save to git
with a confirm that names the destination, the pushes with their pull request links and, for
`MANAGE_WORKFLOWS` readers, the latest drift run.

## Tests

The pure core's tests run against `core_config_git::testing::FakeGitHub` and `MemoryHost`.
kn-core's `authz_it::config_git` runs the real router, queue and vault against `FakeGitHub` behind
a local HTTPS server (`testing::https_github`). The black-box cases are kn-dev
`acceptance/automation/tests/git-connector.spec.ts`, against kn-dev's GitHub stand-in.
