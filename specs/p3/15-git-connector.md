# P3.15 — Git connector: save to git, drift, the `config.git` capability

> **Status:** ✅ Built 2026-11-09: kelta-io/kn-protocol#161 and #162; kelta-io/kn-sdk-rust#69 and
> #70 (v0.26.0); kelta-io/kn-edge#58 (v0.6.8); kelta-io/kn-core#176, first released in v0.44.0
> (`kn` is pinned with it by kelta-io/kn-dev#462); kelta-io/kn-shell#87 and #88 (v0.7.0);
> kelta-io/kn-dev#439, #454 and #463. `acceptance/automation/tests/git-connector.spec.ts` passed
> 32/32 twice on a local all-in-one test stack with the Phase 3 test overlay (`KN_PHASE=3`),
> built from kn-dev#462's pin. Open: the conformance run against github.com
> (`github-conformance.yml`, C17), which waits for the repository secret
> `KN_GITHUB_CONFORMANCE_TOKEN`. Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted 2026-11-09, revised after the reviewer bot (§9); build notes §10. Security slice: the code
> PRs touch security paths: the `config.git` read capability and the GitHub client (kn-core), the
> export a system job runs (kn-core), and the stand-in's test-only CA in the Phase 3 test stacks
> (kn-dev).
> **Repos:** kn-core (the connector, the `config.git` capability, `config-git-pushes`, the
> `core.config-git.drift` job type, `local` setting definitions, the seeded view), kn-protocol
> (schemas, errors, the setting-definition flag), kn-sdk-web and kn-shell (only for a view block
> p2/41 lacks, as p3/05 C21), kn-dev (`github-stand-in/`, its conformance workflow, the Phase 3
> test overlays, `acceptance/automation/`, `kn config pull`'s shared path rule) · **Extractor
> session:** the Phase 3 planner session, 2026-11-09 · **Implementer session:** the p3/15 implementer session, 2026-11-09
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

- **The connection**: six tenant settings name the vault credential (a `github-token`: its
  binding properties are the API base URL and the repository, spec p3/05 C7), the base branch,
  the tree's path in the repository, the environment label, the save branch's prefix and whether
  a public repository is allowed. They are **local**: this environment's own values, never in the
  tree, so a save does not carry them to the next environment.
- **Save to git**: `POST /api/config-git-pushes` copies the connection onto a push and queues it.
  The push exports the tree as the requester (spec p2/20), compares it with the base branch's head
  under the managed paths of `kn config pull` (spec p2/37 R2), commits the difference in one
  commit on the environment's save branch as a fast-forward, and opens a pull request into the
  base branch, or keeps the open one.
- **Drift**: the seeded scheduled job `config-git-drift` (job type `core.config-git.drift`) compares
  the tenant's export with the base branch's head every day and records what a save would change,
  as counts. The git setup page shows its latest run.
- **The `config.git` capability**: the only way the connector opens the token (spec p3/05 C13).
  Its destination is the credential's own `apiBaseUrl` and `repository`: the connector addresses
  nothing else.
- **A GitHub stand-in** for the test stacks (`github-stand-in/` in kn-dev): the subset of GitHub's
  REST API the connector uses, over HTTPS with a name-constrained test-only CA, checked against
  github.com by a manual conformance workflow. No case reaches github.com (README → The gate).

It moves no gate suite. Its cases are `acceptance/automation/tests/git-connector.spec.ts`
(`forSlice('p3/15')`), which the Phase 3 gate runs.

### Terms

| Term | Meaning |
|---|---|
| connection | The six local settings `config.git.credential`, `.branch`, `.path`, `.environment`, `.branch-prefix`, `.allow-public-repository` (C1), and the credential's binding properties. |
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
| C1 | **Six tenant settings** in core's package, each `allowedScopes: ["tenant"]`, `exposure: admin`, `guard: true` (spec p2/31 R49: a PAT cannot write them, `403 DESTRUCTIVE_NEEDS_SESSION`), `local: true` (C2). A branch **part** below is `[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)*` (no `..`, no leading or trailing `.`), and no value may end a part in `.lock` (schema `not: {pattern: "\\.lock(/.*)?$"}`): together, names git accepts. `config.git.credential` (string, default `null`; `x-kn-ref` `{type: credentials, by: key, scope: tenant, onDelete: restrict, credentialTypes: ["github-token"]}`; `writePermission: MANAGE_CREDENTIALS`); `config.git.branch` (string, default `""` = the repository's default branch; else 1 to 10 parts joined by `/`, at most 200 characters; `CUSTOMIZE_APPLICATION`); `config.git.path` (string, default `"."`; `.` or a relative tree path by spec p2/20's path rules, the value `kn config pull --path` takes; `CUSTOMIZE_APPLICATION`); `config.git.environment` (string, default `default`; spec p2/20's overlay label grammar; `CUSTOMIZE_APPLICATION`); `config.git.branch-prefix` (string, default `kelta/save/`; 1 to 5 parts, each followed by `/`, at most 100 characters; `CUSTOMIZE_APPLICATION`); `config.git.allow-public-repository` (boolean, default `false`; `MANAGE_CREDENTIALS`; C5). A value that breaks its schema is `400` at `/data/attributes/value` (spec p1/04); a credential that does not exist or is not a `github-token` is `400 reference` there; deleting the credential the setting names is `409 IN_USE`. kn-core checks `x-kn-ref` against platform credentials only today (`core-settings` `service.rs`): this slice adds the tenant check (the credential row read `FOR SHARE` in the write's `TenantTx`, as `check_platform_credential` does) and the vault delete's `IN_USE` check over tenant setting values. | yes | README row 15: branch and path are tenant settings, the repository is the credential's binding. Choosing the credential, and allowing a public destination, are vault decisions, so they need `MANAGE_CREDENTIALS`. Guard: a stolen PAT cannot repoint the connector |
| C2 | **`local: true` is a new setting-definition flag**: the values are this environment's own. They are in no tree, no export and no plan: like `protected` values (spec p2/31 R14, C14), a plan never names them, and a tree item for one is `422 ITEM_NOT_WRITABLE`. Unlike `protected`, a tenant user with the `writePermission` writes them. `config.managed-by-git: block` does not refuse them (spec p2/37 R14 gains the case: apply cannot write them, so `block` would leave only a platform admin able to connect). The flag is data on the definition; the export, the plan and the block hook read it. | yes | A connection names this environment's credential and branch: carried by a save, it would make the next environment's apply refuse `REFERENCE_UNRESOLVED` or connect production to development's repository. An `x-kn-env` overlay entry would need a hand-added value in every other environment (p2/37 R4) |

### Save to git

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C3 | **`config-git-pushes` is a log collection** (`kind: log`, `readOnly`, `fieldGrants: false`, like `credential-tests`), read through the generic routes (`GET /api/config-git-pushes[/{id}]`, filters, sort) with `readPermission: VIEW_SETUP`. Attributes: `title`, `status` (`QUEUED`, `RUNNING`, `SUCCEEDED`, `FAILED`), `outcome` on `SUCCEEDED` (`COMMITTED`, `NO_CHANGES`), `errorCode` on `FAILED` (C11), `environment`, `credential` (the credential's name), `repository` (`owner/name`), `baseBranch`, `baseCommit`, `branch`, `commit`, `pullRequestNumber`, `pullRequestUrl` (C13), `written`, `removed`, `unchanged`, `attempts`, `queuedAt`, `startedAt`, `contentSentAt`, `finishedAt`; the relationship `requestedBy` (`users`). Every attribute but `title` is read-only and filled by the push. The row also keeps, unexposed, the copied connection (C4). A write to a row answers `403 READ_ONLY_COLLECTION`, kn-core's answer for every `readOnly` collection. Only the newest `config.git.pushes.keep` rows of a tenant are kept; C7's branch rows are not pruned with them. Not config: not in the tree, an export or a bundle. | yes | p2/40: an action is a resource write; one log shows what each save did |
| C4 | **`POST /api/config-git-pushes`** (`x-kn-caller: admin`) is the collection's one action route, as `POST /api/credential-tests` is (p3/05 C15). It takes `data.type: config-git-pushes` and the optional attribute `title` (1–200 characters, no line break; a bad one is `400` at `/data/attributes/title`). Checks, in order: export admission (R2: `403` for a caller who may not export; spec p2/20 R8, on a session or a PAT); the connection (`409 CONFIG_GIT_NOT_CONFIGURED` when `config.git.credential` is unset); one live push per tenant (`409 CONFIG_GIT_PUSH_IN_PROGRESS` with `meta.pushId` while a push is `QUEUED` or `RUNNING`, held by a partial unique index). In one transaction it inserts the `QUEUED` row with a **copy of the connection** (the credential's id and name, its normalized `apiBaseUrl` and `repository`, and the six settings), read from the database, not a cached view, and how the request came, `via` `session` or `pat` (B2); enqueues the queue job `core.config-git.push` (spec p3/01's queue); and writes the audit event `config-git.push-requested` (C14). It answers `201`, `Location` and the row. The push runs as `Actor::User` the requester and uses only the copy. When each attempt starts, and again right before its first write, it reads in its `TenantTx` the requester's admission (spec p2/20 R8; a revoked or expired PAT no longer admits: B2) and the current connection: `FAILED` `NOT_PERMITTED` when the admission no longer holds, `FAILED` `CONFIG_GIT_CONNECTION_CHANGED` when any copied value differs. | yes | The GitHub calls take seconds and may need retries, so the request answers at once and the row shows progress, as `job-runs` do (p3/01 C8). The copy keeps the requester's consent: the destination cannot be changed under a queued save by someone else, and no replica's settings view decides it |
| C5 | **What a push compares.** After C4's checks, the push exports the whole tree for its environment (spec p2/20, in one snapshot, R2) and drops `config-tree.json` and every other environment's overlay, as `kn config pull` does; only then does it open the credential through `config.git` (C12), so a refused export opens and audits nothing. It reads the repository (`GET …`): `visibility: public` fails `GIT_REPOSITORY_PUBLIC` unless `config.git.allow-public-repository` is `true`, and `permissions.push: false` fails `INSUFFICIENT_ACCESS` before any write. It resolves the base branch (`GET …/git/ref/heads/{base}`; `404` is `GIT_BRANCH_NOT_FOUND`, `409` is `GIT_REPOSITORY_EMPTY`) and its commit (`GET …/git/commits/{sha}`), then lists the path: from the root tree (`GET …/git/trees/{sha}`) one path part at a time, then the subtree with `?recursive=1`. A path part the head lacks means an empty listing: every export file is written. A path part that is a file, and any entry under the path that is a symlink (`120000`) or a submodule (`160000`), fails `GIT_TREE_UNSUPPORTED`, as `pull` refuses a symlink (p2/37 R3). `truncated: true` on any listing, a listing over `config.git.max-response-bytes`, or more than `config.git.max-tree-entries` entries fails `GIT_TREE_TOO_LARGE`. Entry paths are relative to the path (with path `.`, as listed, without `./`). Each export file's blob id is compared with the head's entry at the same path: a file is **written** when the head lacks it or its blob id differs, **removed** when the head has a managed path the export lacks, else **unchanged**. No file content is downloaded. The managed-path test is one function, `core_config_tree::path::managed(relative, overlay)`, which `kn config pull` calls too (moved from `kn/src/config_export/pull.rs`), so the two cannot disagree. Nothing to write or remove: `SUCCEEDED` `NO_CHANGES`, with no commit or branch call (C7 says what happens to an open pull request). | yes | One rule for every writer of a checkout; blob ids make the comparison one listing, whatever the tree's size. A public repository would publish the tenant's whole configuration: allowing one is a deliberate vault decision |
| C6 | **The commit.** `POST …/git/trees` with `base_tree` = the head's root tree and one entry per written file (`mode: 100644`, `type: blob`, `content`: the exact export text, at `<path>/<relative>`) and per removed file (`sha: null`); a change set larger than `config.git.max-request-bytes` is sent as several tree calls, each based on the previous tree. Then `POST …/git/commits` with that tree and C7's parents. The tree is the base head's plus the export's changes, so the pull request's diff against the base is exactly the save. The message is the push's `title` (default: the `ui-messages` entry `core.configGit.commitTitle`, `Configuration from {environment}`; a push's own title is used as written), a blank line, `core.configGit.commitSummary` (`Saved from Kelta Next: {written} written, {removed} removed.`), both in the tenant's default locale, a blank line and the trailer `Kelta-Push: <push id>`. Before the first tree call, the push records `contentSentAt` and writes the audit event `config-git.content-sent` in one `TenantTx`; the call follows its commit. The author and committer are the token's GitHub account (GitHub's default); no user's name or email enters the repository. | yes | One reviewable commit per save; attribution stays in Kelta (the push row, the audit), where it is read under the tenant's rules. No content leaves without an audit entry |
| C7 | **The save branch and the pull request.** The save branch is `<branch-prefix><environment>`; equal to the base branch it fails `GIT_BRANCH_CONFLICT` as soon as the base branch's name is known (at once when `config.git.branch` is set, else after the repository read), before any other call. kn-core keeps one internal row per tenant, repository and save branch (`config_git_save_branch`, unique per tenant, API base, repository and branch: `commit_sha`, the head the connector last set; `pending_sha`, a commit it made and is about to set; B3), never pruned and not config. The branch is **ours** when it is absent or its head is `commit` or `pending` (a head equal to `pending` is first recorded as `commit`); any other head fails `GIT_BRANCH_MOVED` and changes nothing, and the page says to merge or close the pull request and delete the branch. The commit's parents are `[baseCommit]` for an absent branch, else `[head, baseCommit]`, so every move is a fast-forward. The push records the commit as `pending` in its own `TenantTx`, then creates the branch (`POST …/git/refs`) or moves it (`PATCH …/git/refs/heads/{branch}`, `force: false`), then records it as `commit`. GitHub refuses a create of an existing ref and a move that is not a fast-forward (`422`): someone changed the branch after the read, and the push fails `GIT_BRANCH_MOVED`. Then the open pull request from the branch into the base (`GET …/pulls?head=<owner>:<branch>&base=<base>&state=open`) is kept, or one is created (`POST …/pulls`; on a `422` because one exists, it is read again): title, the commit's subject; body, the summary line and `Kelta push <push id>`, no name or value. On `NO_CHANGES`, when the branch is ours and has an open pull request, the push closes it (`PATCH …/pulls/{number}` `{state: closed}`) and records its number, so no stale save stays open for review. | yes | One open pull request per environment, always the latest save on the latest base: reviewers never merge a stale save after a newer one. Ownership lives in a row a failed push or pruning cannot lose; a human commit on the branch is never overwritten, and no force push is needed, so rulesets that block force pushes do not break saves |
| C8 | **Retries start over.** The queue job's policy is `config.git.push.max-attempts` (default 3) with `config.git.push.backoff-seconds` (default 30, doubled). `config.git.deadline-seconds` bounds each attempt (`DEADLINE_EXCEEDED`). `UNREACHABLE`, `TIMEOUT` and `GIT_SERVER_ERROR` are retried; every other code is final. Each attempt starts over from C4's checks and a fresh export, so a retried push saves the configuration as it is then. Nothing is duplicated: trees are content-addressed, C7's `pending` makes the attempt's own branch move ours, and a pull request is looked up before it is created. A lost lease after the last attempt is `FAILED` `ABANDONED` (p3/01 C12). | yes | At-least-once with no duplicate branch or pull request |

### Drift

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C9 | **`core.config-git.drift`**, a `job-types` entry (core): `runsAs: system`, parameters `{}`, timeout 300 s, retry 2 attempts with 300 s backoff, `outputSchema` `{configured, inSync, environment, repository, baseBranch, commit, written, removed, unchanged}` (counts and names only: no key, path or value, spec p3/01 C13). Seeded in every tenant as the active `scheduled-jobs` row `config-git-drift` (provenance `core`; daily `41 4 * * *` UTC, `overlap: skip`, `missedRuns: once`), so a tenant that connects gets drift with no runAs to choose. Without a connection a run does nothing and answers `configured: false`. With one, it reads the connection in its `TenantTx`, opens the credential through `config.git`, and does C5's reads and comparison against the base head (a public repository is not refused: drift sends nothing); `inSync` is `written + removed = 0`. It writes nothing to GitHub. Its deadline is the smaller of `config.git.deadline-seconds` and the run's timeout. A failure fails the run `FAILED` `HANDLER_FAILED` with C11's code as its `errorDetail` (p3/01 C10); C8's retried codes are retried by the type's `retry`. | yes | README design call 11; Q4's "scheduled drift detection in the UI". The counts answer "does git hold what this environment holds" without fetching a file |
| C10 | **The drift export runs as the platform**: the run's `PlatformWriter` `jobs.core.config-git.drift` (p3/01 C16) is the one platform actor spec p2/20's export admits, amended here. The export's platform entry point takes a `DriftExport`, a type only the drift handler's module can construct, so no other code reaches it. It sees every in-tree item, and its file texts never leave the run's memory: only C9's counts are stored, and nothing is sent to GitHub but reads. | no | A system type has no user; a user `runAs` row would be config, carried by a save to environments where that user does not exist (p3/01 C16 names the user by email) |

### The capability and the client

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **Codes.** A push's `errorCode` (and a drift run's `errorDetail`) is one of: `CREDENTIAL_UNAVAILABLE` (p3/05 C13: no credential, inactive, another type, no secret, cannot open), `DESTINATION_BLOCKED`, `UNREACHABLE`, `TIMEOUT` (one call, `config.git.call-timeout-ms`), `TLS_FAILED` (p3/05 C16, C18; a configuration fault, final), `GIT_RATE_LIMITED` (C13), `REJECTED` (`401`, or a `403` on the repository read), `INSUFFICIENT_ACCESS` (`permissions.push: false`, or a write answering `403` or `404`), `GIT_REPOSITORY_NOT_FOUND` (`404` on the repository), `GIT_REPOSITORY_EMPTY` (`409` on the git data API: no commit), `GIT_REPOSITORY_PUBLIC`, `GIT_BRANCH_NOT_FOUND`, `GIT_BRANCH_CONFLICT`, `GIT_BRANCH_MOVED`, `GIT_TREE_UNSUPPORTED`, `GIT_TREE_TOO_LARGE`, `GIT_SERVER_ERROR` (a `5xx` after the last attempt), `UNEXPECTED_ANSWER` (a `3xx`, which is never followed, an answer over the response cap outside C5's listings, or one outside §7's shapes and C13's checks), `NOT_PERMITTED`, `CONFIG_GIT_CONNECTION_CHANGED` (C4), an export refusal's own code (spec p2/20: `EXPORT_INCOMPLETE_VISIBILITY` and its siblings), `DEADLINE_EXCEEDED` (C8), `ABANDONED`, `INTERNAL_ERROR` (a fault inside core that another attempt would not fix, final: B4). No answer body or reply text is stored, logged or answered: it is untrusted and may echo the token (p3/05 C16). | yes | Codes, not message strings; the same vocabulary as the vault's test |
| C12 | **The `config.git` capability** (kn-core, a security path) is p3/05 C13's shape, in process (the consumer is kn-core's connector, so there is no internal route): it opens the credential a push copied (C4) or, for drift, the one `config.git.credential` names (a tenant setting, never a caller-supplied name); accepts `github-token` only; refuses an inactive one; and returns the properties and a `Secret<T>`. **Its destination check is the credential's own binding**: it returns a client bound to the normalized `apiBaseUrl` and `repository`, which builds every URL as `<apiBaseUrl>/repos/<owner>/<name>/<one of §7's paths>` with each path segment percent-encoded. A branch is one segment, its `/` sent as `%2F` (GitHub accepts both forms, and the stand-in too). No other URL can be formed through it, and nothing else in kn-core receives the token. A read sets `lastUsedAt` (at most once a minute), counts `kn_vault_reads_total{capability="config.git",outcome}` and is audited `vault-credential.read` through p3/05 C19's window, with the acting principal (the push's requester, or the drift writer). The token lives for one push attempt or one drift run (p3/05 C20). | no | Rule 5; README row 15: "its destination check is the credential's own `apiBaseUrl` and `repository`" |
| C13 | **The GitHub client** calls through `kn-egress` (`net.egress.*`, p3/05 C18) with `Authorization: Bearer <token>`, `Accept: application/vnd.github+json`, `X-GitHub-Api-Version: 2022-11-28` and `User-Agent: kelta-next-config-git`; each call within `config.git.call-timeout-ms` and `config.git.max-response-bytes` (rule 8). **Rate limits come first**: a `429`, or a `403` with `retry-after` or with `x-ratelimit-remaining: 0`, is a rate limit whatever the call. The client waits the longer of `retry-after` and the time until `x-ratelimit-reset`, or 60 s with neither header, and repeats the call when the wait ends before the attempt's deadline; otherwise the push fails `GIT_RATE_LIMITED` at once. **Answers are checked**: it reads only §7's fields; each `sha` matches `^[0-9a-f]{40}$`, `number` is a positive integer, `default_branch` meets C1's branch grammar, `visibility` is `public`, `private` or `internal`; anything else is `UNEXPECTED_ANSWER`. `html_url` is not read: `pullRequestUrl` is `<web origin>/<owner>/<name>/pull/<number>`, the web origin being `https://github.com` for `https://api.github.com` and otherwise `apiBaseUrl` without a trailing `/api/v3`. | no | One outbound guard; GitHub requires the user agent and recommends the version header. GitHub's secondary limits answer `403` with `retry-after` (docs "Rate limits for the REST API"). A destination's own values never become a link a reader follows |

### Audit, UI, limits

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **Audit** (spec p2/11), three security event types: `config-git.push-requested` at the `POST` (push id, requester, PAT or session, credential name, repository, environment); `config-git.content-sent` before the first call that carries file content (C6: push id, repository, branch, counts); `config-git.pushed` on every `COMMITTED` push (push id, repository, base branch, branch, commit, pull request number, counts). Besides them, C12's `vault-credential.read`. A connection change is audited as any setting value is. | yes (audit log) | Configuration leaving the tenant is an egress worth a record, whatever the push's final status |
| C15 | **The git page** is a seeded `ui-views` row at the setup route `core.config-git` (`/config-git`, permissions `CUSTOMIZE_APPLICATION`, in the setup category of the packages page, spec p2/36): the connection's six settings (the credential as a picker of `github-token` credentials); a **Save to git** action (an optional title) that shows the repository, the base branch and the save branch before it posts `config-git-pushes`; the push list (status, outcome or code, pull request link, counts, requester, finished); and, for readers with `MANAGE_WORKFLOWS` (who may read `job-runs`, p3/01), the latest run of `config-git-drift` with a link to its scheduled job. A block the view needs and p2/41 lacks is added in kn-sdk-web and kn-shell (p3/05 C21). | yes | README design call 8 |
| C16 | **Limits are settings** (platform scope, `exposure: platform`): `config.git.call-timeout-ms` (1000–60000, default 15000), `config.git.deadline-seconds` (30–900, default 180), `config.git.max-response-bytes` (1048576–268435456, default 33554432), `config.git.max-request-bytes` (1048576–67108864, default 16777216), `config.git.max-tree-entries` (100–100000, default 20000), `config.git.push.max-attempts` (1–10, default 3), `config.git.push.backoff-seconds` (1–3600, default 30), `config.git.pushes.keep` (1–1000, default 100). | yes | Rule 1 |

### The stand-in

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **`github-stand-in/`** in kn-dev: a single-file Node 24 server with no runtime dependency, in memory, that serves §7's GitHub paths over HTTPS on port 443 for the host `github-stand-in`, and a test-only admin API over plain HTTP on port 8080 (Annex A). Its CA is generated once with a `nameConstraints` extension that permits only `DNS:github-stand-in`, and its private key is never committed; the CA certificate and the leaf's certificate and key (for `github-stand-in` only) are committed as `*.test-only.pem`. Blob ids are git's, so C5's comparison is real. It models: tokens per repository (another repository is `404`; a token whose `push` is `false` reads, its writes are `403`, and `GET /repos/…` answers `permissions.push: false`; an unknown token is `401`); `visibility`; `409` on an empty repository's git data API; `422` for an existing ref, a move that is not a fast-forward, and an existing open pull request; refs with `/` literal or as `%2F`; and Annex A's knobs. Its own `node --test` compares its blob, tree-with-`base_tree` and deletion behavior with `git` on the same files, and meets `github-stand-in/conformance/expected.json` (below). The `github-stand-in` workflow builds it on every pull request and pushes `ghcr.io/kelta-io/kn-github-stand-in:<commit>` from `main` (as `clock-provider/`). **Conformance**: `github-conformance.yml`, a manual (`workflow_dispatch`) kn-dev workflow outside the gate, runs `github-stand-in/conformance.mjs` against two scratch repositories on github.com (one with a commit, one empty) with a fine-grained token on one of them (repository secret `KN_GITHUB_CONFORMANCE_TOKEN`), and fails unless the transcript equals `expected.json`. The transcript records, per call, the status, which rate-limit headers are present and which §7 fields are present, never a body text or a header value. It covers every §7 call, `409` on the empty repository, `422` for an existing ref, a refused fast-forward and an existing pull request, a delete of an absent path, `%2F` in ref paths, `404` for the repository the token lacks, and `permissions.push` for the fine-grained token. It runs once before the slice is marked built (the scratch repositories and the token are an access decision for Craig); its result is recorded in this status line and in p3/05 C17. | no (tests) | README → The gate: "a disposable GitHub-API stand-in in the stack (slice 15 picks it), never github.com". The constrained CA cannot vouch for any other host, and no one can mint another certificate under it. The conformance run catches a stand-in written from the docs that disagrees with GitHub |
| C18 | **Phase 3 test-stack wiring** (`x-kn-phase: 3`), in test overlays only: `compose/overlays/p3.test.yaml` (all-in-one, after `compose/overlays/test.yaml`: the stand-in, and the CA as a compose config on `kn` with `KN_TLS_EXTRA_CA_FILE` pointing at it) and `compose/overlays/split.p3.test.yaml` (split, after `compose/overlays/split.p3.yaml`: the same for `kn-core`), sharing one stand-in definition (`compose/github-stand-in.yaml`). The stand-in is pinned by digest, healthy when its admin API answers, and its admin port is published on `127.0.0.1:${KN_DEV_GITHUB_PORT:-8027}`. The dev stacks have no stand-in and trust no extra CA. `kn/tests/compose.rs` fails when `compose.yaml`, `compose.split.yaml` or any overlay that is not a test overlay sets `KN_TLS_EXTRA_CA_FILE` or mounts the stand-in's CA. With `KN_PHASE=3`, the gate fixtures and `scripts/stack-origin.sh` on a test stack add `github-stand-in:443` to the platform setting `net.egress.allowed-hosts` (the stand-in's address is private, p3/05 C22) and bootstrap the git tenant (§6 → Environment). Slice 16 adds the two overlays to `distribution.py stack-files`' Phase 3 order with the gate overlay (no published port, the CA by content) and the pin in `candidates/`. | no (stacks) | Each topology's kn-core must trust the stand-in and only it, and only where tests run: a dev stack used with a real token never trusts a test CA |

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
- **D2. One rolling save branch per environment, moved by fast-forward.** Each save commits on the
  current base head, with the branch's previous head as a second parent, and keeps one open pull
  request, so a reviewer always sees the whole difference against the base and a stale save cannot
  be merged after a newer one. GitHub's own fast-forward check on a non-forced ref update is the
  compare-and-set: a commit pushed to the branch after the connector read it makes the move fail
  `GIT_BRANCH_MOVED`, and nothing is lost. A save whose environment now matches the base closes the
  pull request instead of leaving a stale one.
- **D3. The connection is local, not in the tree** (C2). The alternatives were an `x-kn-env`
  overlay value, which every other environment would have to fill by hand before its next apply
  (p2/37 R4), and a separate config type, which would still travel with every save.
- **D4. Drift runs as the system and stores counts only** (C9, C10). A `runsAs: user` type would
  need a `runAs` row in the tree, naming a user by email that later environments lack. The
  platform export is admitted for this one writer, and its texts never leave the run. Drift is a
  file comparison, not a plan: a file someone edited by hand into a non-canonical form shows as
  drift until the next save rewrites it (p2/37 D1); CI's `drift` (p2/37 R8) remains the semantic
  check. The counts tell a `MANAGE_WORKFLOWS` reader whether a file they commit to the base branch
  equals the environment's; committing to that branch already changes every environment through
  CI's apply (p2/37), a trust above export, so this is accepted. A tenant may schedule drift more
  often than daily; a `MANAGE_WORKFLOWS` holder can already schedule heavier flows every minute
  (p3/01), so drift has no floor of its own.
- **D5. Saving needs export authority and nothing more** (R2, C4). A caller who may export can
  already take the whole tree out through the API; what the connector adds is a destination, and
  the destination is fixed by a `MANAGE_CREDENTIALS` holder (C1), bound to the token (p3/05 C7) and
  copied onto the push when it is requested (C4). So no new permission, and a PAT may save
  (pushing is not destructive to the tenant), while a PAT cannot change the connection (guard
  settings) and a revoked PAT's queued save fails.
- **D6. The stand-in is ours, not Gitea or a recorder.** Gitea's API is not GitHub's git data API,
  and recorded answers cannot follow a stateful push. A one-file server in kn-dev, checked against
  `git` by its own tests and against github.com by the conformance workflow (C17), is the smallest
  faithful stand-in. p3/05 C17's assumption that `permissions.push` reflects a fine-grained token's
  grant is one the connector uses only to fail early: a refused write is `INSUFFICIENT_ACCESS`
  either way (C11). The conformance run settles it.

## 6. Test map

### Black-box (`acceptance/automation/tests/git-connector.spec.ts`, `forSlice('p3/15')`)

Environment: `GIT_TENANT_BASE_URL` and `GIT_TENANT_TOKEN` (a System Administrator's session in a
tenant no other case writes, so its export holds still between a save and its check; the Phase 3
fixtures bootstrap it), the optional `GIT_TENANT_PAT` (a PAT of that administrator; its case skips
without it), `GITHUB_STAND_IN_URL` (the admin API: `http://localhost:8027` on a test stack,
`http://github-stand-in:8080` in the gate) and `GITHUB_STAND_IN_API` (the API base as kn-core
reaches it, default `https://github-stand-in`). The cases run in order (`serial`): they share the
git tenant's connection.

| Rule | Test |
|---|---|
| C1 | `git-connector.spec.ts › the connection must name a github-token credential` |
| C1 | `git-connector.spec.ts › branch names git refuses are refused` |
| C1 | `git-connector.spec.ts › the credential the connection names cannot be deleted` |
| C2 | `git-connector.spec.ts › the connection is not in the export` |
| C1, C4, D5 | `git-connector.spec.ts › a PAT can save but cannot change the connection` |
| C4 | `git-connector.spec.ts › saving without a connection is 409 CONFIG_GIT_NOT_CONFIGURED` |
| R2, C4 | `git-connector.spec.ts › a member cannot save to git` |
| R1, R3, C5, C6, C7, C13 | `git-connector.spec.ts › a save commits the export on the save branch and opens a pull request` |
| R3, C5 | `git-connector.spec.ts › a save keeps other overlays and files outside the managed paths` |
| C5 | `git-connector.spec.ts › a save removes item files the export lacks` |
| C5 | `git-connector.spec.ts › a save with nothing to change is NO_CHANGES and calls no write` |
| C7 | `git-connector.spec.ts › a save with nothing to change closes the open pull request` |
| C7 | `git-connector.spec.ts › a second save fast-forwards the save branch and keeps the open pull request` |
| C7 | `git-connector.spec.ts › a save branch someone else moved is refused GIT_BRANCH_MOVED` |
| C7 | `git-connector.spec.ts › a base branch equal to the save branch is refused GIT_BRANCH_CONFLICT` |
| R4, C7 | `git-connector.spec.ts › a save never writes the base branch` |
| C4 | `git-connector.spec.ts › a connection changed under a queued save fails CONFIG_GIT_CONNECTION_CHANGED` |
| C5 | `git-connector.spec.ts › a public repository needs allow-public-repository` |
| C5, C11 | `git-connector.spec.ts › an empty repository fails GIT_REPOSITORY_EMPTY` |
| C11 | `git-connector.spec.ts › a token without push access fails INSUFFICIENT_ACCESS` |
| R6, C11 | `git-connector.spec.ts › a rejected token fails REJECTED and appears in no answer` |
| C13 | `git-connector.spec.ts › a rate limit fails GIT_RATE_LIMITED without waiting past the deadline` |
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

C2's `block` case is internal only: a tenant admin cannot leave `block` (p2/37 R16), so a failed
black-box case would leave the shared git tenant blocked.

### Internal (unit and integration tests)

`core_config_git::*` are the pure crate's tests (against `core_config_git::testing::FakeGitHub`
and `MemoryHost`); `authz_it::config_git::*` are kn-core's integration tests, which run the real
router, queue and vault against `FakeGitHub` behind a local HTTPS server (B13).

| Rule | Test | Where |
|---|---|---|
| C1 | `core_settings::seed::tests::config_git_settings_are_tenant_local_guards`, `::config_git_credential_needs_manage_credentials`, `::branch_grammar_vectors` (`a..b`, `a.`, `.a`, `x.lock`, `x.lock/y`, prefix without `/`); `core_config_git::names::tests::branch_grammar_vectors`; `authz_it::config_git::a_tenant_credential_reference_is_checked`, `::a_connected_credential_is_in_use` | kn-core |
| C2 | `authz_it::config_git::local_setting_values_are_not_exported`, `::a_local_setting_in_a_tree_is_item_not_writable`, `::a_local_value_never_plans_a_delete`, `::managed_by_git_block_admits_local_settings` | kn-core integration |
| C3, C4 | `authz_it::config_git::post_copies_the_connection_and_enqueues_in_one_transaction`, `::a_second_live_push_is_409_with_its_id`, `::pushes_keep_only_the_newest_and_ownership_survives_pruning`, `::push_rows_are_not_config`, `::rows_are_read_only_and_tenant_bound`, `::a_member_cannot_save` | kn-core integration |
| C4 | `authz_it::config_git::the_admission_is_checked_again`, `::a_revoked_pat_fails_its_queued_push`, `::a_change_before_the_first_write_fails_connection_changed` (the copy, not a settings view, is what runs); `core_config_git::push::tests::a_refused_recheck_writes_nothing` | kn-core |
| C5 | `core_config_tree::path::tests::managed_matches_pull` (the vectors of `kn config pull`'s test); `kn config_export::pull::tests::pull_owns_items_sidecars_and_one_overlay` (calling the moved function) | kn-core, kn-dev |
| C5 | `core_config_git::compare::tests::blob_ids_are_gits` (vectors from `git hash-object`), `::files_for_drops_the_manifest_and_other_overlays`, `::written_removed_unchanged_follow_managed_paths`, `::a_missing_path_is_empty`, `::a_path_part_that_is_a_file_is_unsupported`, `::symlinks_and_submodules_are_unsupported`, `::any_truncated_or_oversized_listing_fails`, `::dot_path_entries_are_relative`, `::listings_with_unsafe_paths_are_unexpected`; `core_config_git::push::tests::public_repositories_need_the_setting`, `::the_repository_decides_before_any_write`, `::a_tree_path_keeps_everything_outside_it`; `authz_it::config_git::a_refused_export_opens_no_credential`, `::public_repositories_need_the_setting` | kn-core |
| C6 | `core_config_git::push::tests::one_commit_on_the_base_head`, `::batches_stay_under_the_request_limit`, `::large_change_sets_chain_tree_calls`, `::the_message_carries_the_trailer_and_no_name`, `::the_push_is_send_and_unchanged_files_are_not_sent`; `authz_it::config_git::requests_content_and_commits_are_audited` (content audited before it leaves) | kn-core |
| C7 | `core_config_git::push::tests::absent_branch_is_created_and_own_head_is_fast_forwarded`, `::a_foreign_head_is_refused_and_untouched`, `::a_refused_fast_forward_is_branch_moved`, `::the_branch_stays_ours_after_a_failed_pull_request`, `::an_existing_pull_request_answer_is_read_again`, `::no_changes_closes_our_open_pull_request`, `::no_changes_calls_no_write`, `::save_and_base_branch_conflict`; `authz_it::config_git::pushes_keep_only_the_newest_and_ownership_survives_pruning` (`pushes.keep` 1), `::no_changes_closes_our_open_pull_request` | kn-core |
| C8 | `core_config_git::push::tests::a_crash_after_each_step_resumes_without_duplicates` (a fault after the trees, the commit, the `pending` record, the ref and the pull request), `::retried_codes_and_final_codes`; `core_config_git::code::tests::only_transient_codes_are_retried`; `authz_it::config_git::retried_codes_and_final_codes` | kn-core |
| C9, C10 | `core_config_git::drift::tests::unconfigured_runs_call_nothing`, `::counts_match_a_push_on_the_same_head`, `::stores_counts_only`, `::drift_needs_no_push_access_and_reports_its_codes`; `authz_it::config_git::drift_counts_match_a_push_on_the_same_head`; the `compile_fail` doc tests on `core_config_git::drift` and `core_authz::config_export::export_for_drift` (a `DriftExport` cannot be made outside the drift module) | kn-core |
| C11, C13 | `core_config_git::client::tests::codes_for_each_answer` (`401`, `403`, `404`, `409`, `422`, `3xx`, `5xx`, a malformed body), `::the_fake_answers_map_the_same_way`, `::rate_limits_come_first` (`403` with `retry-after`, `403` with `x-ratelimit-remaining: 0`, `429` with and without headers), `::waits_fit_the_deadline_or_fail`, `::answers_are_validated` (`sha`, `number`, `default_branch`, `visibility`), `::the_pull_request_link_is_derived`, `::the_headers_are_githubs`, `::bodies_are_never_kept`; `core_config_git::code::tests::codes_are_the_schemas`; `core_config_git::transport::tests::transport_errors_map_as_egress_errors` | kn-core |
| C12 | `core_config_git::client::tests::the_client_cannot_address_another_repository` (segments with `/`, `..`, `%2F`); `kn_core::vault::config_git::tests::the_binding_is_normalized`, `::the_principal_names_the_audit_actor`; `authz_it::config_git::the_capability_refuses_an_inactive_credential`, `::requests_content_and_commits_are_audited` (the read is audited `vault-credential.read`) | kn-core |
| C12 | `authz_it::config_git::the_token_reaches_no_row_log_event_or_audit` (a canary token through a push and a drift run) | kn-core integration |
| C14 | `authz_it::config_git::requests_content_and_commits_are_audited` (a push failing at the pull request call is audited requested and content-sent) | kn-core integration |
| C15 | `authz_it::views::the_config_git_view_validates` | kn-core integration |
| C16 | `core_settings::seed::tests::config_git_limits_have_bounds` | kn-core |
| C17 | `github-stand-in` `node --test` (blob ids, `base_tree`, `sha: null`, fast-forward and `422`s, `%2F` refs, pull request lookup and close, token scope, visibility, empty repository, knobs, the CA's name constraint, `expected.json`) | kn-dev CI |
| C18 | `kn/tests/compose.rs` (the Phase 3 test overlays: the stand-in, the CA config, `KN_TLS_EXTRA_CA_FILE` on core's service in each topology; no other compose file sets it or mounts the CA) | kn-dev |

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
  `core.config-git.push`; `event-types` rows `config-git.push-requested`, `config-git.content-sent`,
  `config-git.pushed` (C14); `ui-messages` entries `core.configGit.commitTitle` and
  `core.configGit.commitSummary` (C6); the `ui-routes` and `ui-views` rows (C15).
- **The GitHub subset** the client calls and the stand-in serves, relative to
  `<apiBaseUrl>/repos/<owner>/<name>`, with the fields read:
  - `GET ` (the repository): `default_branch`, `visibility`, `permissions.push`;
  - `GET /git/ref/heads/<branch>`: `object.sha`;
  - `GET /git/commits/<sha>`: `tree.sha`;
  - `GET /git/trees/<sha>` and `?recursive=1`: `tree[].path`, `.mode`, `.type`, `.sha`, `truncated`;
  - `POST /git/trees` (`base_tree`, `tree[]` with `content` or `sha: null`): `sha`;
  - `POST /git/commits` (`message`, `tree`, `parents`): `sha`;
  - `POST /git/refs` (`ref`, `sha`) and `PATCH /git/refs/heads/<branch>` (`sha`, `force: false`);
  - `GET /pulls?head=&base=&state=open`, `POST /pulls` (`title`, `head`, `base`, `body`),
    `PATCH /pulls/<number>` (`state: closed`): `number`.
  - The fine-grained token needs Contents read and write, Pull requests read and write, and
    Metadata read, on that one repository (`credential-types`' `github-token` description says so).

kn-dev: `github-stand-in/` (Annex A), its two workflows, the Phase 3 test overlays (C18), `kn
config pull` calling `core_config_tree::path::managed`.

## 8. Docs to update

kn-core `CLAUDE.md` (crate map: `core-config-git`; security paths: the `config.git` capability and
the client), `docs/vault.md` (the second capability), `docs/config-git.md` (connection, save,
drift, codes, recovering from `GIT_BRANCH_MOVED`); kn-dev `CLAUDE.md` (the stand-in, its
conformance workflow, `KN_DEV_GITHUB_PORT`, the Phase 3 test overlays; rule 10's security path list
gains the capability and the client), `docs/config-repo.md` (saving from the UI beside `kn config
pull`), `acceptance/automation/README.md` (environment, file table); spec p2/08 Tree membership,
p2/20 R1 and R8 (C2, C10, and C4's re-admission of a queued push), p2/31 R14 and C14, p2/37 R14
(each a pointer here); spec p3/05 C17 (D6's note, then the conformance result); README design call
11 and row 15; this status line.

## 9. Review

The reviewer bot reviewed the first draft on 2026-11-08 (2 blockers, 9 major, 12 minor). Every
finding is accepted except m3 (b), declined in D4:

| Finding | Answer |
|---|---|
| B1 branch ownership keyed to a pruned log row; a failed push or `keep` locks saves | C7: the internal `config_git_save_branches` row (`commit`, `pending`), never pruned; C8's trailer exception dropped; tests `::the_branch_stays_ours_after_a_failed_pull_request`, `::ownership_survives_pruning` |
| B2 the push uses whatever connection is current at run time (confused deputy; stale replica view) | C4: the connection copied at `POST` from the database, used alone, compared at each attempt's start and before the first write (`CONFIG_GIT_CONNECTION_CHANGED`); C15 shows the destination before posting; case `a connection changed under a queued save …` |
| M1 the test CA reaches the dev stack and kn-notify | C17: CA key never committed, `nameConstraints` to `github-stand-in`; C18: test overlays only, `compose.rs` refuses it elsewhere |
| M2 `html_url`, `default_branch`, `sha`, `number` stored and rendered unchecked | C13: answers validated; `html_url` not read, the link derived; case 8 asserts the derived link |
| M3 content can leave with no audit entry | C14: `config-git.push-requested` at `POST`, `config-git.content-sent` before the first content call (C6), `config-git.pushed` on commit |
| M4 secondary rate limits misread as access errors; retries ignore `retry-after` | C13: rate limits first, waits within the deadline, else `GIT_RATE_LIMITED`; case for the primary and the `403` secondary shapes |
| M5 a missing path, a file part, and where `truncated` is checked | C5: missing part = empty, file part = `GIT_TREE_UNSUPPORTED`, any truncated or oversized listing = `GIT_TREE_TOO_LARGE`, `.` entries relative; the truncated case seeds `config/` |
| M6 `405` contradicts kn-core's `403 READ_ONLY_COLLECTION`; `POST` must be an action route | C3, C4; the case asserts `403 READ_ONLY_COLLECTION` |
| M7 a forced move races and fails under force-push rulesets | C7, D2: parents `[head, baseCommit]`, `force: false`, GitHub's fast-forward check is the compare-and-set |
| M8 nothing checks the stand-in against GitHub | C17: `github-conformance.yml` and `expected.json`, run once before built; D6 |
| M9 nothing stops a save to a public repository | C1 `config.git.allow-public-repository`, C5 `GIT_REPOSITORY_PUBLIC`; case `a public repository needs allow-public-repository` |
| m1 save branch can equal the base; invalid branch names pass | C1 grammar (parts, `.lock`, prefix ends in `/`), C7 `GIT_BRANCH_CONFLICT`; two cases |
| m2 branch URL form | C12: one segment, `/` as `%2F`; C17 and Annex A accept both forms |
| m3 (a) drift export admitted by name | C10: the `DriftExport` type; `compile_fail` test |
| m3 (b) drift can be scheduled every minute | declined: D4 (`MANAGE_WORKFLOWS` already schedules heavier flows) |
| m3 (c) counts are an equality oracle | accepted in D4: base-branch write is above export |
| m4 drift hidden from page readers without `MANAGE_WORKFLOWS` | C15: the drift block shows to `MANAGE_WORKFLOWS` |
| m5 re-admitting a queued push; a revoked PAT | C4 (a revoked or expired PAT no longer admits); p2/20 R8 pointer; test `::a_revoked_pat_fails_its_queued_push` |
| m6 the requester's name in the pull request; hardcoded English | C6, C7: no name; texts from `ui-messages` |
| m7 `TIMEOUT` twice, unnamed `5xx`, `TLS_FAILED` transient, deadline scope, resume wording, credential before export | C11 `DEADLINE_EXCEEDED`, `GIT_SERVER_ERROR`, `TLS_FAILED` final; C8 per attempt and starts over; C9 drift deadline; C5 export first |
| m8 text errors | C5 cites C12; six settings; `vault-credential.read`; `requestedBy` a relationship; README row 15; Annex A statuses and logging |
| m9 the p3/05 pointer conflicts with `main` | merged `main` (6090f29); only D6's sentence re-applied to its C17 |
| m10 tenant credential references are not built | C1 says this slice builds the tenant check and the delete's `IN_USE` |
| m11 test gaps and weak assertions | redirect under the repository's prefix; ref writes logged with their ref and `force`; cases for an empty repository, a rate limit, a PAT, the git tenant's seeded drift; the secret check searches the token; `connect` records the credential before the settings; `block` stays internal (§6) |
| m12 chained trees and `max-changed-files` both | `config.git.max-changed-files` and `GIT_TOO_MANY_CHANGES` dropped; chaining kept, bounded by `max-tree-entries` |

## 10. Build notes

Design calls the build made where the spec left a question open; each is reflected in the text
above where a row states it.

- **B1.** The commit texts are the `ui-messages` entries `core.configGit.commitTitle` and
  `core.configGit.commitSummary` (the key grammar of spec p2/41, beside the page's 119 other
  `core.configGit.*` keys), read in the tenant's `users.locale.default` chain with an English
  fallback. Placeholders are filled only in the message; a push's own title is used as written.
- **B2.** A push row keeps `via` (`session` or `pat`), not a PAT id: the request does not say which
  PAT it came by. A `pat` push is re-admitted (C4) only when none of the requester's PATs was
  revoked or expired at or after the push was queued and one created before it is still unrevoked
  and unexpired; otherwise it fails `NOT_PERMITTED` (`::an_expired_pat_fails_its_queued_push`).
- **B3.** `config_git_save_branch` follows kn-core's schema conventions: a uuid `id` primary key,
  `UNIQUE (tenant_id, id)`, `UNIQUE (tenant_id, api_base_url, repository, branch)` and
  `created_at`. The push counts and the pull request number are `integer` (the field type
  `INTEGER`).
- **B4.** `INTERNAL_ERROR` joins C11: a fault inside core that another attempt would not fix (a
  `4xx` the whole-tree export should never answer, a branch or sha a call refuses to build); it
  is final. An export answer `5xx` is retried as one more attempt.
- **B5.** `x-ratelimit-reset` counts only when `x-ratelimit-remaining` is `0`, as GitHub documents:
  GitHub sends a reset on every answer, so a secondary limit with `retry-after: 10` would otherwise
  wait to the hourly reset. A wait is at least 1 s.
- **B6.** A `403` or `404` on a read other than the repository read (ref, commit, tree, pulls) is
  `INSUFFICIENT_ACCESS`; a `404` on the base ref read stays `GIT_BRANCH_NOT_FOUND` and on the save
  branch's read means the branch is absent.
- **B7.** A `default_branch` outside the branch grammar is `UNEXPECTED_ANSWER` only when it is used
  (`config.git.branch` empty), so a repository with an odd default branch still works with a set
  base branch.
- **B8.** One file larger than `config.git.max-request-bytes` goes alone in its own tree call: the
  export bounds the total, not one file, and no code fits a refusal.
- **B9.** Ownership is checked before the nothing-to-change path: a foreign head on the save branch
  fails `GIT_BRANCH_MOVED` even when the export matches the base.
- **B10.** The client refuses `.`, `..` and empty path segments itself (the `url` crate drops dot
  segments silently). A destination that is not `https`, holds userinfo, a query or a fragment, or
  an owner or name outside the `github-token` pattern, and a token that is not a header value, are
  `CREDENTIAL_UNAVAILABLE`; a branch or sha a call cannot build is `INTERNAL_ERROR`, sent nowhere.
- **B11.** A call whose timeout the attempt's deadline cut short is `DEADLINE_EXCEEDED` (final),
  not `TIMEOUT`. Success statuses are strict (`200` for `GET` and `PATCH`, `201` for `POST`; any
  other `2xx` is `UNEXPECTED_ANSWER`). Of several open pull requests from the branch into the base,
  the first is kept; a `422` on create followed by none on the re-read is `UNEXPECTED_ANSWER`
  (GitHub's "no commits between").
- **B12.** A crash after the ref move can leave one more commit with the same tree on the save
  branch; it never makes a second branch or pull request (C8). Drift exports first, then reads
  GitHub.
- **B13.** Test placement: `core-config-git` is pure, so the rows the draft named
  `core_config_git::it` run in kn-core's `authz_it::config_git`, against `FakeGitHub` behind a
  local HTTPS server (`kn_core::testing::https_github`) and core's real egress; the settings rows
  are `core_settings::seed::tests`; the capability's address check is the client's
  (`core_config_git::client::tests`); the seeded view is `authz_it::views`. Only `github-token` is
  a tenant credential type, so "another type" is checked by the capability's code path and the
  setting's reference, not by a second tenant type. `kn_vault_reads_total{capability="config.git"}`
  is counted but no test reads the metric.
- **B14.** The host registers the queue kind `core.config-git.push` and the job type
  `core.config-git.drift` through core-jobs' `engine::workers_with`.
- **B15.** C16's values are clamped to their definition's bounds when read, so a value written
  before a bound changed cannot take a limit outside it.
- **B16.** The tenant read windows are `credential_read_window` (p3/05 C19's shape per tenant), one
  per credential, capability, consumer and principal, closed by the background task `vault tenant
  read windows`, one `TenantTx` per tenant.
- **B17.** The page (kn-shell v0.7.0, `kn.config-git`): kn-shell's bundle rule R18 gets one narrow
  exception, `href={pullRequestHref(…)}` in the block, so the pull request link is a value; it
  links only an `https` URL with no userinfo, query or fragment whose path ends in
  `/<repository>/pull/<pullRequestNumber>` of the same row, else shows text. The drift block links
  its scheduled job through the prop `scheduledJobRoute`, seeded `core.resources.record` (kn-core
  seeds no scheduled-job route). The credential picker offers the types of the setting's
  `x-kn-ref.credentialTypes`; the list re-reads every 3 s while a push is live.
- **B18.** The stand-in's health route is `GET /_admin/health` (Annex A).
- **B19.** C1's credential reference is checked by core-settings' value validator, so every path
  that writes a tenant value runs it: the settings route and generic `setting-values` CRUD alike
  (`::a_tenant_credential_reference_is_checked`). Drift sends the token only to the binding it was
  opened with: a credential rebound between the connection read and the open is
  `CREDENTIAL_UNAVAILABLE` for that run. A `retry-after` too long to add to a clock is past every
  deadline (`GIT_RATE_LIMITED`).

## Annex A. The stand-in's admin API

Plain HTTP on port 8080, for tests only; never routed by the edge. JSON in and out. Admin calls are
not in `/_admin/requests`.

| Call | Does |
|---|---|
| `POST /_admin/repos` `{owner, name, defaultBranch?, visibility?, files: {path: text}, tokens: [{token, push}]}` | Creates a repository (`visibility` default `private`) whose default branch (default `main`) holds one commit with `files`; an empty `files` makes an empty repository (no commit). `201` `{headCommit}` (`null` when empty). |
| `GET /_admin/repos/<owner>/<name>/branches/<branch>` | `200` `{commit, parents, files: {path: text}}` for the branch's head, or `404`. The rest of the path is the branch, `/` included. |
| `POST /_admin/repos/<owner>/<name>/commits` `{branch, files: {path: text \| null}, message}` | A commit by "someone else" on `branch` (`null` removes a file); creates the branch from the default branch if absent. `201` `{commit}`. |
| `GET /_admin/repos/<owner>/<name>/pulls` | `200`, every pull request: `[{number, title, body, head, headCommit, base, state}]`. |
| `POST /_admin/repos/<owner>/<name>/pulls/<number>/merge` `{deleteBranch?}` | Merges the pull request's tree onto its base (a merge commit) and closes it. `200`. |
| `PATCH /_admin/repos/<owner>/<name>` `{latencyMs?, truncateTrees?, redirect?, rateLimited?, addTokens?}` | Knobs: delay every API answer; answer tree listings with `truncated: true`; answer the repository with `301` to `/repos/<owner>/<name>/_moved`; `rateLimited` `primary` (every answer `403` with `x-ratelimit-remaining: 0` and `x-ratelimit-reset` an hour ahead) or `secondary` (`403` with `retry-after: 3600`) or `null`; add tokens (`[{token, push}]`). `200`. |
| `GET /_admin/requests?repo=<owner>/<name>` | `200`, every API call to that repository: `[{method, path, authorized, ref?, force?}]`, `ref` being the ref a ref write targets (`refs/heads/…`) and `force` its flag; never a token. |
| `POST /_admin/reset` | Forgets everything. `204`. |
| `GET /_admin/health` | `200` once the API listener is up (B18). |
