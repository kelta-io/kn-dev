# P3.15 — Git connector: save to git, drift, the `config.git` capability

> **Status:** ⚪ Draft (2026-11-09). Security slice: the reviewer bot reviews this spec before
> Craig. The code PRs touch security paths: the `config.git` read capability and the GitHub
> client (kn-core), the export a system job runs (kn-core), and the stand-in's test-only CA in the
> Phase 3 stacks (kn-dev).
> **Repos:** kn-core (the connector, the `config.git` capability, `config-git-pushes`, the
> `core.config-git.drift` job type, `local` setting definitions, the seeded view), kn-protocol
> (schemas, errors, the setting-definition flag), kn-sdk-web and kn-shell (only for a view block
> p2/41 lacks, as p3/05 C21), kn-dev (`github-stand-in/`, the Phase 3 stack overlays,
> `acceptance/automation/`, `kn config pull`'s shared path rule) · **Extractor session:** the
> Phase 3 planner session, 2026-11-09 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `f0d4278`. Today's Kelta has no git connector: this slice is
> an enhancement (spec p2 → Decisions, Q4), so §2 keeps the jobs of today's export and promotion
> that specs p2/20 and p2/37 already carry, and the rest is new.

"Spec p2/NN" and "spec p3/NN" are earlier slices; their terms (`TenantTx`, `PlatformTx`,
`PlatformWriter`, `ConfigChanged`, config type, tree, item file, sidecar, overlay, managed paths,
export, plan, guard setting, PAT consent, capability, binding properties, `kn-egress`, job type,
scheduled job, job run) are used as defined there. The README's design call 11 and Decisions Q5
apply.

## 1. Scope

Inventory rows: none (an enhancement: spec p2 → Decisions, Q4: "the per-tenant connector ('save to
git', pull-request creation, scheduled drift detection in the UI) lands in Phase 3 with the vault
and job types, GitHub first, plain git over HTTPS later").

Phase 2 made a tenant's configuration a tree of files (spec p2/20), planned and applied from a
directory (p2/31), and kept in a repository by a developer who runs `kn config pull` and opens a
pull request, with CI applying it per environment (p2/37). This slice does the developer's part
from the UI:

- **The connection**: four tenant settings name the vault credential (a `github-token`: its
  binding properties are the API base URL and the repository, spec p3/05 C7), the base branch,
  the tree's path in the repository and the environment label. They are **local**: this
  environment's own values, never in the tree, so a save does not carry them to the next
  environment.
- **Save to git**: `POST /api/config-git-pushes` queues a push. It exports the tree as the caller
  (spec p2/20), compares it with the base branch's head under the managed paths of `kn config
  pull` (spec p2/37 R2), commits the difference in one commit on the environment's save branch,
  and opens a pull request into the base branch, or leaves the open one in place.
- **Drift**: the seeded scheduled job `config-git-drift` (job type `core.config-git.drift`) compares
  the tenant's export with the base branch's head every day and records what a save would change,
  as counts. The git setup page shows its latest run.
- **The `config.git` capability**: the only way the connector opens the token (spec p3/05 C13).
  Its destination is the credential's own `apiBaseUrl` and `repository`: the connector addresses
  nothing else.
- **A GitHub stand-in** for the test stacks (`github-stand-in/` in kn-dev): the subset of GitHub's
  REST API the connector uses, over HTTPS with a test-only CA. No case reaches github.com (README
  → The gate).

It moves no gate suite. Its cases are `acceptance/automation/tests/git-connector.spec.ts`
(`forSlice('p3/15')`), which the Phase 3 gate runs.

### Terms

| Term | Meaning |
|---|---|
| connection | The four local settings `config.git.credential`, `config.git.branch`, `config.git.path`, `config.git.environment` (C1). |
| base branch | `config.git.branch`, or the repository's default branch when it is empty. Pull requests target it; drift compares with its head. |
| save branch | `<config.git.branch-prefix><environment>`, default `kelta/save/<environment>`: the one branch a tenant's saves for that environment use (C7). |
| managed path | A path below `config.git.path` that is an item file, a sidecar, or this environment's overlay `environments/e~<environment>.json`: exactly `kn config pull`'s rule (spec p2/37 R2; C5). |
| push | A `config-git-pushes` row: one save, from `QUEUED` to `SUCCEEDED` or `FAILED` (C3). |
| blob id | Git's object id of a file: SHA-1 over `blob <length>\0<bytes>`. GitHub answers it for every tree entry. |

## 2. Behavior to keep

The jobs come from today's export and promotion, already kept by Phase 2; the rules below are the
ones this slice must not break.

| # | Rule | Reference / Next |
|---|---|---|
| R1 | A tenant's configuration can leave the tenant as portable files, whole, with credentials by name and no secret. | `PackageService.resolveExportOptions` (Kelta 2b75fbd); spec p2/20 R1, R7 |
| R2 | Only a caller who may export may move configuration out: authenticated, active, not a portal user, `VIEW_SETUP` and `CUSTOMIZE_APPLICATION`, and current read authority for every exported item. A tree that would be partial is refused, never sent masked. | `PackageController.requirePermission`; spec p2/20 R8 |
| R3 | A repository holds the tree at a configured path: item files, sidecars and one overlay per environment; `config-tree.json` is not committed; files outside the managed paths and other environments' overlays are kept. | spec p2/37 R1, R2 |
| R4 | A change reaches another environment only through review: a pull request, then CI's plan and apply (p2/37 R6, R7). The connector never applies, never merges and never pushes to the base branch. | spec p2/37 R7, C1; Q1 there |
| R5 | Drift is a difference between a repository head and an environment, for any environment. | spec p2/37 R8, C5 |
| R6 | A secret is opened only through a reviewed capability, sent only to the destination it is bound to, and never served, logged or stored outside the vault. | spec p3/05 R8, C13, C16 |
| R7 | Every call to a destination a tenant chose goes through `kn-egress` (private addresses refused, TLS verified, no redirect followed, timeouts, a response cap). | spec p3/05 R9, C18 |

## 3. Deliberate changes

### The connection

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Four tenant settings** in core's package, each `allowedScopes: ["tenant"]`, `exposure: admin`, `guard: true` (spec p2/31 R49: a PAT cannot write them), `local: true` (C2): `config.git.credential` (string, default `null`; `x-kn-ref` `{type: credentials, by: key, scope: tenant, onDelete: restrict, credentialTypes: ["github-token"]}`, spec p3/05 C12; `writePermission: MANAGE_CREDENTIALS`); `config.git.branch` (string, default `""` = the repository's default branch; `^[A-Za-z0-9_-][A-Za-z0-9._-]{0,99}(/[A-Za-z0-9_-][A-Za-z0-9._-]{0,99}){0,9}$`, at most 200 characters; `writePermission: CUSTOMIZE_APPLICATION`); `config.git.path` (string, default `"."`; `.` or a relative tree path by spec p2/20's path rules, the value `kn config pull --path` takes; `CUSTOMIZE_APPLICATION`); `config.git.environment` (string, default `default`; spec p2/20's overlay label grammar; `CUSTOMIZE_APPLICATION`). A fifth, `config.git.branch-prefix` (string, default `kelta/save/`, the branch pattern's characters with a trailing `/` allowed; `CUSTOMIZE_APPLICATION`, guard, local), names the save branch (C7). A value that breaks its schema is `400` at `/data/attributes/value` (spec p1/04); a credential that does not exist or is not a `github-token` is `400 reference` there; deleting the credential the setting names is `409 IN_USE` (p3/05 C12). | yes | README row 15: branch and path are tenant settings, the repository is the credential's binding. Choosing the credential is a vault decision, so it needs `MANAGE_CREDENTIALS`. Guard: a stolen PAT cannot repoint the connector |
| C2 | **`local: true` is a new setting-definition flag**: the values are this environment's own. They are in no tree, no export and no plan: like `protected` values (spec p2/31 R14, C14), a plan never names them, and a tree item for one is `422 ITEM_NOT_WRITABLE`. Unlike `protected`, a tenant user with the `writePermission` writes them. `config.managed-by-git: block` does not refuse them (spec p2/37 R14 gains the case: apply cannot write them, so `block` would leave only a platform admin able to connect). The flag is data on the definition; the export, the plan and the block hook read it. | yes | A connection names this environment's credential and branch: carried by a save, it would make the next environment's apply refuse `REFERENCE_UNRESOLVED` or connect production to development's repository. An `x-kn-env` overlay entry would need a hand-added value in every other environment (p2/37 R4) |

### Save to git

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C3 | **`config-git-pushes` is a log collection** (`kind: log`, `readOnly`, `fieldGrants: false`, like `credential-tests`), read through the generic routes (`GET /api/config-git-pushes[/{id}]`, filters, sort) with `readPermission: VIEW_SETUP`. Attributes: `title`, `status` (`QUEUED`, `RUNNING`, `SUCCEEDED`, `FAILED`), `outcome` on `SUCCEEDED` (`COMMITTED`, `NO_CHANGES`), `errorCode` on `FAILED` (C11), `environment`, `credential` (the credential's name), `repository` (`owner/name`), `baseBranch`, `baseCommit`, `branch`, `commit`, `pullRequestNumber`, `pullRequestUrl`, `written`, `removed`, `unchanged`, `attempts`, `requestedBy` (the user), `queuedAt`, `startedAt`, `finishedAt`. Every attribute but `title` is read-only and filled by the push as it runs. `PATCH` and `DELETE` answer `405`. Only the newest `config.git.pushes.keep` rows of a tenant are kept. Not config: not in the tree, an export or a bundle. | yes | p2/40: an action is a resource write; one log shows what each save did |
| C4 | **`POST /api/config-git-pushes`** (`x-kn-caller: admin`) takes `data.type: config-git-pushes` and the optional attribute `title` (1–200 characters, no line break; a bad one is `400` at `/data/attributes/title`). Checks, in order: export admission (R2: `403` for a caller who may not export; spec p2/20 R8's admission, on a session or a PAT); the connection (`409 CONFIG_GIT_NOT_CONFIGURED` when `config.git.credential` is unset); one live push per tenant (`409 CONFIG_GIT_PUSH_IN_PROGRESS` with `meta.pushId` while a push is `QUEUED` or `RUNNING`, held by a partial unique index). It answers `201`, `Location`, and the `QUEUED` row, and enqueues the queue job `core.config-git.push` (spec p3/01's queue) in the same transaction. The push runs as `Actor::User` the requester, whose admission is checked again when it starts (`FAILED` `NOT_PERMITTED` if it no longer holds). | yes | The GitHub calls take seconds and may need retries; the request answers at once and the row shows progress, as `job-runs` do (p3/01 C8) |
| C5 | **What a push compares.** It reads the connection, opens the credential through `config.git` (C9), exports the whole tree for `config.git.environment` (spec p2/20, in one snapshot, R2), and drops `config-tree.json` and every other environment's overlay, as `kn config pull` does. It lists the base branch head's tree below `config.git.path` (`GET …/git/ref/heads/{base}`, `…/git/commits/{sha}`, the path's subtree by walking `…/git/trees/{sha}`, then `…/git/trees/{subtree}?recursive=1`) and compares each export file's blob id with the head's entry at the same path. A file is **written** when the head lacks it or its blob id differs, **removed** when the head has a managed path the export lacks, else **unchanged**. No file content is downloaded. The managed-path test is one function, `core_config_tree::path::managed(relative, overlay)`, which `kn config pull` calls too (moved from `kn/src/config_export/pull.rs`), so the two cannot disagree. A head entry under the path that is a symlink (`120000`) or a submodule (`160000`) fails the push `GIT_TREE_UNSUPPORTED`, as `pull` refuses a symlink (p2/37 R3). A listing with `truncated: true`, or more than `config.git.max-tree-entries` entries, fails `GIT_TREE_TOO_LARGE`; more than `config.git.max-changed-files` written and removed files fail `GIT_TOO_MANY_CHANGES`. Nothing to write or remove: `SUCCEEDED` `NO_CHANGES`, with no commit, branch or pull-request call. | yes | One rule for every writer of a checkout; blob ids make the comparison one listing, whatever the tree's size |
| C6 | **The commit.** One commit on the base head: `POST …/git/trees` with `base_tree` = the head's root tree and one entry per written file (`mode: 100644`, `type: blob`, `content`: the exact export text, at `<path>/<relative>`) and per removed file (`sha: null`), then `POST …/git/commits` with `parents: [baseCommit]`. A change set larger than `config.git.max-request-bytes` is sent as several tree calls, each based on the previous tree, before the one commit. The message is the push's `title` (default `Configuration from <environment>`), a blank line, `Saved from Kelta Next: <written> written, <removed> removed.`, a blank line and the trailer `Kelta-Push: <push id>`. The author and committer are the token's GitHub account (GitHub's default); no user's email enters the repository. | yes | One reviewable commit per save; attribution stays in Kelta (the push row, the audit entry), where it can be read under the tenant's rules |
| C7 | **The save branch and the pull request.** The save branch is `<branch-prefix><environment>`. Absent (`GET …/git/ref/heads/{branch}` is `404`): it is created at the commit (`POST …/git/refs`). Present: it is moved to the commit (`PATCH …/git/refs/heads/{branch}`, `force: true`) only when its head is the `commit` of this tenant's last `COMMITTED` push for the same repository, environment and branch, so nobody else's commit is overwritten; any other head fails the push `GIT_BRANCH_MOVED` and changes nothing. Then the open pull request from that branch into the base branch (`GET …/pulls?head=<owner>:<branch>&base=<base>&state=open`) is kept, or one is created (`POST …/pulls`, title as the commit's subject, body: the counts, the push id and the requester's display name, never a value). `pullRequestNumber` and `pullRequestUrl` are recorded either way. | yes | One open pull request per environment, always the latest save on the latest base: reviewers never merge a stale save after a newer one. A human commit on the branch is never lost: the push refuses instead |
| C8 | **Retries resume.** The queue job's policy is `config.git.push.max-attempts` (default 3) with `config.git.push.backoff-seconds` (default 30, doubled), and the run's deadline `config.git.deadline-seconds`. A transient failure (`UNREACHABLE`, `TIMEOUT`, `TLS_FAILED`, a `5xx`, `GIT_RATE_LIMITED`) is retried; every other code is final. Each GitHub result the push depends on (`baseCommit`, `commit`, `branch`, the pull request) is recorded on the row in its own short `TenantTx` as soon as it is known, so an attempt after a crash resumes there. A branch that exists and points at a commit whose message carries this push's `Kelta-Push` trailer is the push's own and is moved without the C7 check; a `422` from `POST …/pulls` because one exists is answered by reading it. An attempt re-exports, so a retried push saves the configuration as it is then. A lost lease after the last attempt is `FAILED` `ABANDONED` (p3/01 C12). | yes | At-least-once with no duplicate branch or pull request |

### Drift

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **`core.config-git.drift`**, a `job-types` entry (core): `runsAs: system`, parameters `{}`, timeout 300 s, retry 2 attempts with 300 s backoff, `outputSchema` `{configured, inSync, environment, repository, baseBranch, commit, written, removed, unchanged}` (counts and names only: no key, path or value, spec p3/01 C13). Seeded in every tenant as the active `scheduled-jobs` row `config-git-drift` (provenance `core`; daily `41 4 * * *` UTC, `overlap: skip`, `missedRuns: once`), so a tenant that connects gets drift with no runAs to choose. Without a connection a run does nothing and answers `configured: false`. With one, it does C5's comparison against the base head and records the counts; `inSync` is `written + removed = 0`. It commits nothing. A failure fails the run `FAILED` `HANDLER_FAILED` with C11's code as its `errorDetail` (p3/01 C10); a transient code (C8's list) is retried by the type's `retry`. | yes | README design call 11; Q4's "scheduled drift detection in the UI". The counts answer "does git hold what this environment holds" without fetching a file |
| C10 | **The drift export runs as the platform**: the run's `PlatformWriter` `jobs.core.config-git.drift` (p3/01 C16) is the one platform actor spec p2/20's export admits, amended here: it sees every in-tree item, and its file texts never leave the run's memory: only C9's counts are stored, and nothing is sent to GitHub but reads. Any other platform actor's export is refused. | no | A system type has no user; a user `runAs` row would be config, carried by a save to environments where that user does not exist (p3/01 C16 names the user by email) |

### The capability and the client

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **Codes.** A push's `errorCode` (and a drift run's) is one of: `CREDENTIAL_UNAVAILABLE` (p3/05 C13: no credential, inactive, another type, no secret, cannot open), `DESTINATION_BLOCKED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED` (p3/05 C16, C18), `REJECTED` (`401`, or a `403` on the repository read that is not a rate limit), `INSUFFICIENT_ACCESS` (the repository's `permissions.push` is `false`, or a write answers `403` or `404`), `GIT_REPOSITORY_NOT_FOUND` (`404` on the repository), `GIT_REPOSITORY_EMPTY` (`409` on the git data API: the repository has no commit), `GIT_BRANCH_NOT_FOUND`, `GIT_BRANCH_MOVED`, `GIT_TREE_UNSUPPORTED`, `GIT_TREE_TOO_LARGE`, `GIT_TOO_MANY_CHANGES`, `GIT_RATE_LIMITED` (a `429`, or a `403` with `x-ratelimit-remaining: 0`, after the last attempt), `UNEXPECTED_ANSWER` (a `3xx`, which is never followed, or an answer outside the shapes of §7), `NOT_PERMITTED` (C4), an export refusal's own code (spec p2/20: `EXPORT_INCOMPLETE_VISIBILITY` and its siblings), `ABANDONED`, `TIMEOUT` (the deadline). No answer body or reply text is stored, logged or answered: it is untrusted and may echo the token (p3/05 C16). | yes | Codes, not message strings; the same vocabulary as the vault's test |
| C12 | **The `config.git` capability** (kn-core, a security path) is p3/05 C13's shape, in process (the consumer is kn-core's connector, so there is no internal route): it chooses the credential from `config.git.credential` (a tenant setting, never a caller-supplied name), accepts `github-token` only, refuses an inactive one, and returns the properties and a `Secret<T>`. **Its destination check is the credential's own binding**: it returns a client bound to the normalized `apiBaseUrl` and `repository`, which builds every URL as `<apiBaseUrl>/repos/<owner>/<name>/<one of §7's paths>` with each path segment percent-encoded; no other URL can be formed through it, and nothing else in kn-core receives the token. A read sets `lastUsedAt` (at most once a minute), counts `kn_vault_reads_total{capability="config.git",outcome}` and is audited `credential.read` through p3/05 C19's window, with the acting principal (the push's requester, or the drift writer). The token lives for one push attempt or one drift run (p3/05 C20). | no | Rule 5; README row 15: "its destination check is the credential's own `apiBaseUrl` and `repository`" |
| C13 | **The GitHub client** calls through `kn-egress` (`net.egress.*`, p3/05 C18) with `Authorization: Bearer <token>`, `Accept: application/vnd.github+json`, `X-GitHub-Api-Version: 2022-11-28` and `User-Agent: kelta-next-config-git`; each call within `config.git.call-timeout-ms` and `config.git.max-response-bytes`, the whole push or drift run within `config.git.deadline-seconds` (rule 8). It reads only the fields §7 lists and ignores the rest. | no | One outbound guard; GitHub requires the user agent and recommends the version header |

### Audit, UI, limits

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **Audit** (spec p2/11): the security event type `config-git.pushed` on every `COMMITTED` push (push id, requester, repository, base branch, branch, commit, pull request number, counts), besides C12's `credential.read`. A connection change is audited as any setting value is. | yes (audit log) | Configuration leaving the tenant is an egress worth a record |
| C15 | **The git page** is a seeded `ui-views` row at the setup route `core.config-git` (`/config-git`, permissions `CUSTOMIZE_APPLICATION`, in the setup category of the packages page, spec p2/36): the connection's five settings (the credential as a picker of `github-token` credentials), a **Save to git** action (an optional title) that posts `config-git-pushes`, the push list (status, outcome or code, pull request link, counts, requester, finished), and the latest run of `config-git-drift` with a link to its scheduled job. A block the view needs and p2/41 lacks is added in kn-sdk-web and kn-shell (p3/05 C21). | yes | README design call 8 |
| C16 | **Limits are settings** (platform scope, `exposure: platform`): `config.git.call-timeout-ms` (1000–60000, default 15000), `config.git.deadline-seconds` (30–900, default 180), `config.git.max-response-bytes` (1048576–268435456, default 33554432), `config.git.max-request-bytes` (1048576–67108864, default 16777216), `config.git.max-tree-entries` (100–100000, default 20000), `config.git.max-changed-files` (1–20000, default 2000), `config.git.push.max-attempts` (1–10, default 3), `config.git.push.backoff-seconds` (1–3600, default 30), `config.git.pushes.keep` (1–1000, default 100). | yes | Rule 1 |

### The stand-in

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **`github-stand-in/`** in kn-dev: a single-file Node 24 server with no runtime dependency, in memory, that serves §7's GitHub paths over HTTPS on port 443 with a test-only certificate for the host `github-stand-in` (CA, certificate and key committed as `*.test-only.pem`), and a test-only admin API over plain HTTP on port 8080 (Annex A). Blob ids are git's (SHA-1 of `blob <len>\0<bytes>`), so C5's comparison is real. Tokens belong to one repository: another repository is `404`; a token whose `push` is `false` reads, its writes are `403`, and `GET /repos/…` answers `permissions.push: false`; an unknown token is `401`. Its own tests compare its blob, tree-with-`base_tree` and deletion behavior with `git` on the same files. The `github-stand-in` workflow builds it on every pull request and pushes `ghcr.io/kelta-io/kn-github-stand-in:<commit>` from `main` (as `clock-provider/`). | no (tests) | README → The gate: "a disposable GitHub-API stand-in in the stack (slice 15 picks it), never github.com" |
| C18 | **Phase 3 stack wiring** (`x-kn-phase: 3`): the stand-in as a service of both topologies, pinned by digest, healthy when its admin API answers; its CA handed to the service that runs kn-core (`kn`, or `kn-core` in the split stack) as a compose config, with `KN_TLS_EXTRA_CA_FILE` pointing at it (p3/05 C14, C18); the admin port published on `127.0.0.1:${KN_DEV_GITHUB_PORT:-8027}` in dev and test stacks only. With `KN_PHASE=3`, `scripts/stack-origin.sh` and the gate fixtures set the platform setting `net.egress.allowed-hosts` to include `github-stand-in:443` (the stand-in's address is private, p3/05 C22) and bootstrap the git tenant (§6 → Environment). A topology-only overlay, if one is needed, joins `distribution.py stack-files`' Phase 3 order; the gate overlay (no published port, the CA by content) and the pin in `candidates/` are slice 16's. | no (stacks) | Each topology's kn-core must trust the stand-in and only it |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Remote promotion with a stored token (`environment.credential_ref`, `RemotePromotionClient`) | promotion is a pull request and CI (spec p2/37 C1); the connector only proposes | `W/service/RemotePromotionClient.java:197-211`; spec p3/05 §4 |
| Applying from git in the UI ("pull from git") | an environment changes only through CI's reviewed apply (R4, p2/37 R7) | spec p2/37 Q1 |
| Plain git over HTTPS, GitLab, Bitbucket | later, as spec p2 Q4 says; each is another client behind the same capability shape, with its own credential type | spec p2 → Decisions, Q4 |
| The GitHub App credential type | later (Decisions Q5): it joins `credential-types` and `config.git` accepts it, with no change to the push | spec p3 → Decisions, Q5 |
| A per-save branch and pull request | C7: one rolling branch per environment; an older save can then never be merged after a newer one | design call D2 |

## 5. Open questions

None for Craig: Q4 and Q5 of the Phase 2 and Phase 3 plans settle the product calls. Design calls
this spec makes, open to review:

- **D1. GitHub's git data API, no git binary and no checkout.** Blob ids let a push and a drift run
  compare the whole tree from one listing and send only the changed files, in one commit, with no
  file downloaded (README design call 11 said "diffs it against the branch head through the
  contents API": the git data API does it in one listing instead of one call per file). The
  comparison trusts SHA-1 object ids, as git and GitHub do; a forged collision in the tenant's own
  repository could hide a change from drift, which needs write access to that repository.
- **D2. One rolling save branch per environment.** Each save rebuilds the branch on the current base
  head and keeps one open pull request, so a reviewer always sees the whole difference against the
  base and a stale save cannot be merged after a newer one. The branch moves only when its head is
  the connector's own last commit (C7), so a reviewer's commit on it is never overwritten; the race
  between that read and the move (GitHub has no compare-and-set on refs) is a window of one call,
  and a commit lost in it stays reachable from the pull request's timeline.
- **D3. The connection is local, not in the tree** (C2). The alternatives were an `x-kn-env`
  overlay value, which every other environment would have to fill by hand before its next apply
  (p2/37 R4), and a separate config type, which would still travel with every save.
- **D4. Drift runs as the system and stores counts only** (C9, C10). A `runsAs: user` type would
  need a `runAs` row in the tree, naming a user by email that later environments lack. The
  platform export is admitted for this one writer, and its texts never leave the run. Drift is a
  file comparison, not a plan: a file someone edited by hand into a non-canonical form shows as
  drift until the next save rewrites it (p2/37 D1); CI's `drift` (p2/37 R8) remains the semantic
  check.
- **D5. Saving needs export authority and nothing more** (R2, C4). A caller who may export can
  already take the whole tree out through the API; what the connector adds is a destination, and
  the destination is fixed by a `MANAGE_CREDENTIALS` holder (C1) and bound to the token (p3/05 C7).
  So no new permission, and a PAT may save (pushing is not destructive to the tenant), while a PAT
  cannot change the connection (guard settings).
- **D6. The stand-in is ours, not Gitea or a recorder.** Gitea's API is not GitHub's git data API,
  and recorded answers cannot follow a stateful push. A one-file server in kn-dev, checked against
  `git` by its own tests, is the smallest faithful stand-in. p3/05 C17's assumption that
  `permissions.push` reflects a fine-grained token's grant is not one the connector relies on: a
  refused write is `INSUFFICIENT_ACCESS` either way (C11). Confirming it needs a real fine-grained
  token; until someone runs that check, the stand-in models the documented behavior.

## 6. Test map

### Black-box (`acceptance/automation/tests/git-connector.spec.ts`, `forSlice('p3/15')`)

Environment: `GIT_TENANT_BASE_URL` and `GIT_TENANT_TOKEN` (a System Administrator's session in a
tenant no other case writes, so its export holds still between a save and its check; the Phase 3
fixtures bootstrap it), `GITHUB_STAND_IN_URL` (the admin API: `http://localhost:8027` on a test
stack, `http://github-stand-in:8080` in the gate) and `GITHUB_STAND_IN_API` (the API base as
kn-core reaches it, default `https://github-stand-in`). The cases run in order (`serial`): they
share the git tenant's connection.

| Rule | Test |
|---|---|
| C1 | `git-connector.spec.ts › the connection must name a github-token credential` |
| C1 | `git-connector.spec.ts › the credential the connection names cannot be deleted` |
| C2 | `git-connector.spec.ts › the connection is not in the export` |
| C4 | `git-connector.spec.ts › saving without a connection is 409 CONFIG_GIT_NOT_CONFIGURED` |
| R2, C4 | `git-connector.spec.ts › a member cannot save to git` |
| R1, R3, C5, C6, C7 | `git-connector.spec.ts › a save commits the export on the save branch and opens a pull request` |
| R3, C5 | `git-connector.spec.ts › a save keeps other overlays and files outside the managed paths` |
| C5 | `git-connector.spec.ts › a save removes item files the export lacks` |
| C5 | `git-connector.spec.ts › a save with nothing to change is NO_CHANGES and calls no write` |
| C7 | `git-connector.spec.ts › a second save moves the save branch and keeps the open pull request` |
| C7 | `git-connector.spec.ts › a save branch someone else moved is refused GIT_BRANCH_MOVED` |
| R4, C7 | `git-connector.spec.ts › a save never writes the base branch` |
| C11 | `git-connector.spec.ts › a token without push access fails INSUFFICIENT_ACCESS` |
| R6, C11 | `git-connector.spec.ts › a rejected token fails REJECTED and appears in no answer` |
| R7, C11, C13 | `git-connector.spec.ts › a redirect is not followed` |
| C5, C11 | `git-connector.spec.ts › a truncated tree fails GIT_TREE_TOO_LARGE` |
| C4 | `git-connector.spec.ts › one save at a time` |
| R1, C5 | `git-connector.spec.ts › the saved credential file has its name and no secret` |
| C3 | `git-connector.spec.ts › pushes refuse edits and deletes` |
| C3 | `git-connector.spec.ts › another tenant cannot read a push` |
| C9 | `git-connector.spec.ts › the drift job type runs as the system and is seeded in every tenant` |
| C9 | `git-connector.spec.ts › drift without a connection does nothing` |
| R5, C9 | `git-connector.spec.ts › drift is in sync after a merged save and counts a later change` |
| C15 | `git-connector.spec.ts › the git setup page is a seeded view` |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1 | `core_settings::it::config_git_settings_are_tenant_local_guards`, `::config_git_credential_needs_manage_credentials`; `core_metadata::guards::a_connected_credential_is_in_use` | kn-core |
| C2 | `core_config::export::local_setting_values_are_not_exported`, `core_config::plan::a_local_setting_in_a_tree_is_item_not_writable`, `::a_local_value_never_plans_a_delete`; `core_authz::hooks::managed_by_git_block_admits_local_settings` | kn-core |
| C3, C4 | `core_config_git::it::post_answers_queued_and_enqueues_in_one_transaction`, `::the_admission_is_checked_again_at_start`, `::a_second_live_push_is_409_with_its_id`, `::pushes_keep_only_the_newest`, `::push_rows_are_not_config` | kn-core integration |
| C5 | `core_config_tree::path::managed_matches_pull` (the vectors of `kn config pull`'s test); `kn config_export::pull::tests::pull_owns_items_sidecars_and_one_overlay` (calling the moved function) | kn-core, kn-dev |
| C5 | `core_config_git::compare::blob_ids_are_gits` (vectors from `git hash-object`), `::written_removed_unchanged_follow_managed_paths`, `::symlinks_and_submodules_are_unsupported`, `::truncated_or_too_many_entries_fail` | kn-core |
| C6 | `core_config_git::it::one_commit_on_the_base_head`, `::large_change_sets_chain_tree_calls`, `::the_message_carries_the_trailer_and_no_email` | kn-core integration (a local stand-in) |
| C7 | `core_config_git::it::absent_branch_is_created`, `::own_head_is_moved`, `::a_foreign_head_is_refused_and_untouched`, `::an_open_pull_request_is_kept` | kn-core integration |
| C8 | `core_config_git::it::a_crash_after_each_step_resumes_without_duplicates` (a fault after the commit, the ref and the pull request), `::transient_codes_retry_and_others_do_not`, `::rate_limits_are_transient` | kn-core integration |
| C9, C10 | `core_config_git::drift::unconfigured_runs_call_nothing`, `::counts_match_a_push_on_the_same_head`, `::stores_counts_only`; `core_config::export::only_the_drift_writer_exports_as_the_platform` | kn-core |
| C11, C13 | `core_config_git::client::codes_for_each_answer` (`401`, `403`, rate-limit `403`, `404`, `409`, `429`, `3xx`, `5xx`, a malformed body), `::bodies_are_never_kept` | kn-core |
| C12 | `core_vault::capability::config_git_reads_only_the_connected_credential`, `::refuses_another_type_and_inactive`, `::the_client_cannot_address_another_repository` (segments with `/`, `..`, `%2F`), `::reads_are_audited_and_counted` | kn-core |
| C12 | `core_config_git::it::the_token_reaches_no_row_log_event_or_audit` (a canary token through a push and a drift run) | kn-core integration |
| C14 | `core_config_git::it::a_committed_push_is_audited` | kn-core integration |
| C15 | `core_metadata::seed::the_config_git_view_validates` | kn-core |
| C16 | `core_settings::it::config_git_limits_have_bounds` | kn-core |
| C17 | `github-stand-in` `node --test` (blob ids, `base_tree`, `sha: null`, ref force, pull request lookup, token scope, knobs) | kn-dev CI |
| C18 | `kn/tests/compose.rs` (the Phase 3 overlays: the stand-in, the CA config, `KN_TLS_EXTRA_CA_FILE` on core's service in each topology) | kn-dev |

## 7. Contracts touched

kn-protocol (spec text here until Craig approves; then one kn-protocol PR):

- The setting-definition schema gains `local` (boolean, default `false`; only with
  `allowedScopes: ["tenant"]`); C1's and C16's definitions in core's package.
- `schemas/resources/config-git-pushes.v1.schema.json` and the `config-git-pushes` collection (C3).
- `openapi`: `GET|POST /api/config-git-pushes`, `GET /api/config-git-pushes/{id}` (`x-kn-caller:
  admin`).
- `errors.yaml`: `CONFIG_GIT_NOT_CONFIGURED` (409), `CONFIG_GIT_PUSH_IN_PROGRESS` (409); the push
  codes of C11 as a closed enum of the resource's `errorCode`.
- `job-types` entry `core.config-git.drift` (C9) and its seeded `scheduled-jobs` row; queue kind
  `core.config-git.push`; `event-types` row `config-git.pushed` (C14); the `ui-routes` and
  `ui-views` rows (C15).
- **The GitHub subset** the client calls and the stand-in serves, relative to
  `<apiBaseUrl>/repos/<owner>/<name>`, with the fields read:
  - `GET ` (the repository): `default_branch`, `permissions.push`;
  - `GET /git/ref/heads/<branch>`: `object.sha`;
  - `GET /git/commits/<sha>`: `tree.sha`, `message`;
  - `GET /git/trees/<sha>` and `?recursive=1`: `tree[].path`, `.mode`, `.type`, `.sha`, `truncated`;
  - `POST /git/trees` (`base_tree`, `tree[]` with `content` or `sha: null`): `sha`;
  - `POST /git/commits` (`message`, `tree`, `parents`): `sha`;
  - `POST /git/refs` (`ref`, `sha`) and `PATCH /git/refs/heads/<branch>` (`sha`, `force`);
  - `GET /pulls?head=&base=&state=open`, `POST /pulls` (`title`, `head`, `base`, `body`): `number`,
    `html_url`.
  - The fine-grained token needs Contents read and write, Pull requests read and write, and
    Metadata read, on that one repository (`credential-types`' `github-token` description says so).

kn-dev: `github-stand-in/` (Annex A), its workflow, the Phase 3 overlays (C18), `kn config pull`
calling `core_config_tree::path::managed`.

## 8. Docs to update

kn-core `CLAUDE.md` (crate map: `core-config-git`; security paths: the `config.git` capability and
the client), `docs/vault.md` (the second capability), `docs/config-git.md` (connection, save,
drift, codes); kn-dev `CLAUDE.md` (the stand-in, `KN_DEV_GITHUB_PORT`, the Phase 3 overlays;
rule 10's security path list gains the capability and the client), `docs/config-repo.md` (saving
from the UI beside `kn config pull`), `acceptance/automation/README.md` (environment, file table);
spec p2/08 Tree membership, p2/20 R1 and R8, p2/31 R14 and C14, p2/37 R14 (each a pointer here for
C2 and C10); spec p3/05 C17 (D6's note); README design call 11 and row 15; this status line.

## Annex A. The stand-in's admin API

Plain HTTP on port 8080, for tests only; never routed by the edge. JSON in and out.

| Call | Does |
|---|---|
| `POST /_admin/repos` `{owner, name, defaultBranch?, files: {path: text}, tokens: [{token, push}]}` | Creates a repository whose default branch (default `main`) holds one commit with `files`. Answers `{headCommit}`. An empty `files` makes an empty repository (no commit). |
| `GET /_admin/repos/<owner>/<name>/branches/<branch>` | `{commit, files: {path: text}}` for the branch's head, or `404`. |
| `POST /_admin/repos/<owner>/<name>/commits` `{branch, files: {path: text \| null}, message}` | A commit by "someone else" on `branch` (`null` removes a file); creates the branch from the default branch if absent. Answers `{commit}`. |
| `GET /_admin/repos/<owner>/<name>/pulls` | Every pull request: `{number, title, body, head, headCommit, base, state}`. |
| `POST /_admin/repos/<owner>/<name>/pulls/<number>/merge` `{deleteBranch?}` | Merges the pull request's tree onto its base (a merge commit) and closes it. |
| `PATCH /_admin/repos/<owner>/<name>` `{latencyMs?, truncateTrees?, redirect?, rateLimited?, addTokens?}` | Knobs: delay every API answer; answer tree listings with `truncated: true`; answer the repository with `301` to `/_moved/<name>`; answer `403` with `x-ratelimit-remaining: 0`; add tokens (`[{token, push}]`). Answers `200`. |
| `GET /_admin/requests?repo=<owner>/<name>` | Every API call to that repository: `{method, path, authorized}`, never a token. |
| `POST /_admin/reset` | Forgets everything. |
