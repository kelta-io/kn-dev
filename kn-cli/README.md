# kelta — the Kelta command line

`kelta` signs in to one Kelta platform's tenants and sends their API requests. Each platform
serves its own build of the CLI, matched to its API, under `/cli/` (kn-dev spec p5/19).

## Install

```bash
curl -fsSL https://<host>/cli/install.sh | sh -s -- --origin https://<host>
```

The installer reads the platform's manifest, downloads the binary for this machine
(`linux-x64`, `linux-arm64` or `darwin-arm64`), checks its SHA-256 against `/cli/SHA256SUMS` and
installs it as `$KN_INSTALL_DIR/kelta` (default `~/.local/bin`). It refuses an `http` origin
unless the host is loopback (`localhost`, `*.localhost`, `127.0.0.1`, `[::1]`).

Without a platform to install from, the newest main build for macOS and Linux is kn-dev's GitHub
prerelease `kn-cli/main` (`kelta-darwin-arm64`, `kelta-linux-arm64` or `kelta-linux-x64`):

```bash
curl -fsSL https://github.com/kelta-io/kn-dev/releases/download/kn-cli/main/kelta-darwin-arm64.tar.gz | tar -xz
```

`kelta update` installs the build the platform of the active profile serves: newer or older, it
is the version that matches that platform's API. `kelta update --check` only reports. When a
command runs on a terminal, the CLI checks once a day whether the platform serves another build
and says so on stderr (`KN_UPDATE_CHECK=0` turns that off).

## Sign in

```bash
kelta auth login --base-url https://<host>/<tenant>
```

The CLI opens the browser at the tenant's sign-in page and waits for the answer on a loopback
port (`--no-browser` prints the URL instead; `--timeout` sets the wait, default 300 s). It keeps
the access and refresh tokens and refreshes them before they expire. It mints no personal access
token.

**The CLI's session is bound to the browser session it signed in through.** Signing out of that
browser session, a password change or a deactivation ends the CLI's session too; so does 30 days
without use, or 90 days in all. A refresh token used twice ends both sessions (theft detection).
After a session ends, the next command fails with `SESSION_ENDED`: sign in again.

For scripts, sign in with a personal access token instead (it does not refresh):

```bash
kelta auth login --base-url https://<host>/<tenant> --with-token < token.txt
```

`kelta auth status` shows the active profile, its user and when its access token expires
(`--offline` skips the request). `kelta auth logout` signs out: it revokes the OAuth tokens and
deletes them; for a token profile `--revoke` also revokes the token on the platform.

### Where you work

A sign-in is bound to one of your assignments (a place in the tenant's organization and a
profile there). `kelta auth switch` lists your live assignments as the server orders them: id,
node, its type, profile, and `*` on the active one. `kelta auth switch <assignment-id>` moves the
session to that assignment in place (the refresh grant with `org_assignment`); the server checks
the id. One that is not yours, or not live, exits 2 with `ASSIGNMENT_NOT_LIVE`; one that needs a
stronger sign-in than this session has exits 2 with `STEP_UP_REQUIRED`: run
`kelta auth login --select-account`, which signs in again and lets you choose. A personal access
token keeps the assignment it was created at and cannot switch.

## Profiles

A profile is one tenant on one platform. The first sign-in creates `default`;
`kelta --profile <name> auth login …` names another.

```bash
kelta profile list
kelta profile use staging
kelta profile rename staging stage
kelta profile remove stage
kelta --profile prod api GET /api/me
```

The active profile is `--profile`, else `KN_PROFILE`, else the default one.

## Requests

```bash
kelta api GET /api/me
kelta api GET '/api/collections?page[size]=5'
kelta api POST /api/records/tasks --data @task.json
```

`api` sends one request under `/api/` to the active profile's tenant and prints the answer as
it is. A method other than `GET` or `HEAD` asks first (`--yes` skips the question; with no
terminal it is required). The CLI sets `Authorization` itself and refuses to set it, `Cookie` or
`Host` from `--header`. Redirects are not followed.

## Configuration

```bash
kelta config                                          # the tenant's config types
kelta config collections list
kelta config fields list --prefix accounts.
kelta config global-picklists get priority > priority.json
kelta config global-picklists apply -f priority.json  # plan, show, consent, apply
kelta config global-picklists apply priority --restricted true
kelta config global-picklists schema
kelta config global-picklists delete priority
```

`config` reads and changes the tenant's configuration one config type at a time. The types and
their verbs come from the tenant on every run: a type a package installs is a command on the
next run. Every type has `list`, `get` and `schema`; a type that is not read-only also has
`apply` and `delete`.

- `list` prints every item: key, provenance, `modified` and the display field. `--provenance`,
  `--in-tree true|false` and `--prefix <text>` narrow it.
- `get <key>` prints the item form alone, keys sorted, two-space indent, in text and json alike,
  so `get > f.json` then `apply -f f.json` round-trips. `schema` prints the type's JSON Schema.
- `apply [key] [-f <file>…]` writes item forms. `-f` repeats and takes a file holding one item
  form or an array of them (32 MiB at most), or `-` for standard input once. Each top-level
  scalar property of the schema that is not read-only is a flag (`displayName` is
  `--display-name`); `--unset <property>` removes one. Flags edit the `-f` item, else the live
  item of `key`, else a new item. A flag edit of the live item changes only what it names: if
  the plan changes anything else of that item, someone changed it since, and nothing is applied
  (`ITEM_CHANGED`). A flag that changes the natural key is `KEY_MISMATCH`: rename with an `apply`
  of the new item, then a `delete` of the old.
- `delete <key>…` deletes items and shows what each delete cascades to.

`apply` and `delete` send one plan, print it (`--show-values` adds each change's values), then
ask before applying it: `--yes` skips the question, and without a terminal it is required.
`--dry-run` stops after the plan. An empty plan prints `unchanged` and applies nothing; a
blocked plan is refused. `apply` refuses a plan with destructive steps unless
`--allow-destructive` is given. `--environment <name>` names the environment whose values the
items hold. A plan that moved before the apply is refused (`PLAN_STALE`) and never retried. A
personal access token's destructive apply needs a signed-in person's approval: the error names
the `kelta approve --digest <digest> -f <file>` that records one. With `--output json` a write prints
`{"outcome": "applied"|"unchanged"|"planned", "plan": …, "apply": …}`; a change's `before` and
`after` are in it only with `--show-values`.

### Approve a plan

```bash
kelta approve --digest <digest> -f plan.json   # the plan request an agent or a PAT planned
```

A personal access token (an agent through kn-mcp, or a PAT profile) applies a destructive plan
only after a signed-in person approves its digest. The file holds one plan request: the JSON
attributes of `POST /api/admin/config/plans` (a files form, an items form or a bundle); `-f -`
reads standard input, once. A file holds at most 32 MiB. `approve` plans the request, prints the
plan, asks (`--yes` skips the question; without a terminal it is required, and nothing is sent),
then records the approval and prints when it expires. A plan whose digest is not `--digest` is
refused (`PLAN_CHANGED`, exit 5): the tenant moved since, so plan again. It needs a signed-in
session: a personal access token is refused by the server (exit 1).

### Carry out an agent's operation plan

```bash
kelta approve --list                # your pending operation plans
kelta approve <plan-id>             # show one, then carry it out as you
kelta approve <plan-id> --reject    # withdraw it
```

An agent never performs a plan-tier operation (an invitation, a password reset, a sandbox
refresh, a config or module apply, …): it drafts an operation plan, and its answer names the
`kelta approve <plan-id>` to run. `approve <plan-id>` runs only on a signed-in session profile (a
personal access token profile exits 1 with `PLAN_NEEDS_SESSION`) and only at a terminal (else
`CONFIRMATION_REQUIRED`, exit 2; there is no `--yes`). It reads the plan and builds the request
from its own copy of the platform's operation contract, never from a URL, path or method in the
plan; an operation it does not know is `PLAN_UNKNOWN_OPERATION` (exit 5: update kelta). The
request's digest must equal the plan's (`PLAN_CHANGED`, exit 5). It prints the operation, the
tenant, the method and path, the body, the records the body names (read as you), and the agent's
note, marked as the agent's text. A config or module apply is planned again as you and refused
when its digest moved (`PLAN_CHANGED`); a sandbox refresh is planned as you and printed. You type
the plan id's first 8 characters (anything else exits 1, `NOT_CONFIRMED`, with nothing sent); the
request then goes out on your session with `Kn-Operation-Plan: <plan-id>`, and the status or the
server's error is printed. The platform decides it as any request of yours: your own permissions
apply.

A whole configuration tree (export, plan, apply, bundles) is `kn config` (docs/config-repo.md).

## Records

```bash
kelta records list accounts --filter amount.gte=40 --sort -amount --size 50
kelta records list accounts --all --max 500 --output json
kelta records get accounts <id> --include owner
kelta records create accounts --set name=Acme --set amount=42 --set owner=<user id>
kelta records update accounts <id> --set done=true --if-match '"3"'
kelta records delete accounts <id> --yes
kelta records search acme
kelta records create accounts --help        # adds the collection's writable fields
```

`records` works on every collection you can read. Each command first reads the collection's
definition, so the fields you can name are the ones the server shows you: an unknown name is
`UNKNOWN_FIELD` (exit 2, with the nearest names), and nothing is sent. `--set <field>=<value>`
repeats and is typed by the field:

| Field type | `--set` value |
|---|---|
| `INTEGER`, `LONG` | an integer |
| `DOUBLE`, `PERCENT` | a JSON number |
| `MONEY` | `<amount> <CODE>`, like `12.50 USD` (a fixed-currency field also takes the bare `12.50`); sent as `{"amount": "12.50", "currency": "USD"}` |
| `BOOLEAN` | `true` or `false` |
| `JSON`, `ARRAY` | JSON text |
| a reference (`LOOKUP`, `MASTER_DETAIL`, …) | the related record's id; it is sent as a relationship |
| any other | the text as given |

`null` clears a field of any type. A value that does not parse is `INVALID_VALUE`; a field the
platform maintains is `FIELD_NOT_WRITABLE`. `--data` takes a JSON object of field names to values
(`@file`, or `-` for standard input), and `--set` wins over it. A secret field never takes a
`--set` value (`SECRET_ON_COMMAND_LINE`): pass it with `--set-stdin <field>` (one line, not
echoed) or in a `--data @file`. `update` sends only the fields you give. Every rule about values
(required fields, patterns, picklists) is the server's, and its error is shown as it is.

`--filter <field>[.<op>]=<value>` repeats and is ANDed (`amount.gte=40`, `name=Acme`);
`--sort`, `--fields` and `--include` are sent as given. Users are records too: `kelta records list
users`, `kelta records update users <id> --set status=INACTIVE`.

## Lists

Every command that lists (`records list`, `records search`, `flow-runs list`, `reports list`,
`tokens list`, `quotas list`, `tenants list`, `audit …`, `users sign-ins`) reads one page; text ends with `more
rows: use --all` when there are more. `--all` follows the server's next links until the end, up to
`--max` rows (default 10000, at most 100000): it stops there with a warning and exits 0.
`--size <n>` asks for a page size; the server caps it. With `--output json`, one page is printed as
the server sent it; `--all` prints `{"data": [...], "included": [...], "meta": {"pages": n,
"truncated": bool}}`. A next link outside your tenant's API is refused (`NEXT_LINK_REFUSED`).

## Flow runs

```bash
kelta flow-runs start onboard --set count=3 --wait --timeout 120
kelta flow-runs start sync-account --record accounts:<id> --test
kelta flow-runs list --flow onboard --status FAILED
kelta flow-runs get <run id> --steps
kelta flow-runs cancel <run id> --yes
kelta flow-runs retry <run id> --mode from-failure --wait
```

`start` takes a flow's name or id. `--input` gives the whole input (JSON, `@file` or `-`);
`--set <key>=<value>` sets one property, typed by the flow's `inputSchema`. `--wait` polls (1 s,
doubling to 5 s) until the run is final or `--timeout` seconds pass (default 300): a failed run
exits 1 with `FLOW_RUN_FAILED`, a cancelled one with `FLOW_RUN_CANCELLED`, a timeout with
`WAIT_TIMEOUT`, and Ctrl-C with `WAIT_INTERRUPTED`; each names the run, which goes on. A flow's
definition is `kelta config flows …`.

## Reports

```bash
kelta reports list --folder sales --mine
kelta reports run pipeline
kelta reports run pipeline --param period=last-month --param region=north --dataset won --output json
kelta reports export pipeline --format pdf --out pipeline.pdf
kelta reports check pipeline.json
```

A report is an id or a name: your own report of that name, else the workspace's, else one shared
with you. When two people share one of that name with you, the command exits 2 and lists their ids.
Each command acts as you: a figure counts only the records you can open.

- `list` shows title, name, whose it is, folder and when you last ran it. `--folder` takes a
  folder's name or id.
- `run` prints a table per data set, or with `--output json` the result (kn-protocol
  `report-result.v1`). `--param <key>=<value>` is typed by the report: a date range is a preset
  (`last-month`) or `<from>..<to>`, whose end is not in it; `null` is no value; a parameter that
  takes several values repeats. Days are those of this machine's time zone. A data set that did not
  run is said on stderr; the exit code is 1 when none ran.
- `export` needs the permission to download reports as files. It asks for the file, polls (1 s,
  doubling to 5 s) until it is made or `--timeout` seconds pass (default 300; `WAIT_TIMEOUT`), and
  writes it as it arrives to a new `0600` file; an existing path is `FILE_EXISTS`, and a download
  that fails leaves no file. `csv` holds one data set: name it with `--dataset` when there are
  several.
- `check` takes a file with a report definition, or an item with a `definition`, and prints a line
  per problem: severity, JSON pointer (`-` is the whole definition), code and message. It exits 1
  when one is an error, 0 when there are only warnings. It needs the permission to create reports.

## Users, tokens, quotas, tenants and audit

```bash
kelta users invite ada@example.com
kelta users reset-password ada@example.com --yes
kelta users claim-link <user id> --out ./ada-link --yes
kelta users sign-ins ada@example.com
kelta tokens create --name ci --expires-in 7 > ci-token     # shown once
kelta tokens list
kelta tokens revoke <token id> --yes
kelta quotas list
kelta audit events --category sign-in --since 2026-11-01T00:00:00Z
kelta audit config --type collections
```

- `users invite`, `reset-password` and `claim-link` are sent to your tenant's issuer, and need a
  signed-in session: with a personal access token they are refused (`SESSION_REQUIRED`, exit 3),
  as are `tokens create` and `tenants create --claim-link-out`. An invitation and a reset are
  queued mail, not a delivery. A claim link is printed once, or with `--out` written to a new
  `0600` file (an existing path is `FILE_EXISTS`). A user is an id or an email.
- `tokens` acts on your own tokens; `--user <user>` on a user's (an admin's job). `create` takes
  `--name` and `--expires-in <days>` (default 30) or `--expires-at <RFC 3339>`; the server decides
  the longest lifetime. The token is printed once, on standard output, and never stored.
- `quotas list` shows each quota's limit, where it comes from and its usage. A platform admin sets
  them per tenant: `kelta quotas set <key> <limit|none> --tenant <slug>`, `kelta quotas clear <key>
  --tenant <slug>`. A key that is not a quota is `NOT_A_QUOTA`.
- `tenants list|get|create|update` and `audit platform` are platform-admin commands; anyone else
  gets the server's `403`. `tenants create --claim-link-out <path>` writes the first admin's claim
  link. `--tier` sets a tenant's tier. `--tenant <slug or id>` on `users …` acts on another tenant's
  user (by id).
- `--since` and `--until` take RFC 3339 instants.

## Sandboxes

```bash
kelta sandbox list --status ACTIVE
kelta sandbox show qa
kelta sandbox create qa --description "release checks" --wait
kelta sandbox refresh qa --plan-only
kelta sandbox refresh qa --allow-destructive --yes
kelta sandbox archive qa --yes
```

A sandbox is a child tenant, `<tenant>--<name>`, holding a copy of the tenant's configuration
(kn-dev spec p6/03). Every command needs `MANAGE_SANDBOXES`; every write needs a signed-in session,
and a personal access token is refused by the server (`SANDBOX_NEEDS_SESSION`, exit 1). A sandbox
is named by its name; `show`, `refresh` and `archive` read the list to find it (`SANDBOX_NOT_FOUND`,
exit 4).

- `create` copies the configuration unless `--empty`. `--wait` polls (1 s, doubling to 5 s) until
  the sandbox is `ACTIVE` (exit 0), or `FAILED` (`SANDBOX_FAILED`, exit 1, with `failure.code`), or
  `--timeout` seconds pass (default 900; `WAIT_TIMEOUT`, exit 1). The creator is invited to the
  sandbox as its first admin.
- `refresh` (the owner only) plans the copy, prints the plan as `kelta config` does, then the
  principals rebound to your sandbox user and the excluded types and settings. `--plan-only` stops
  there. Otherwise it applies the plan you saw only with `--yes` or after you confirm on a
  terminal; a plan that deletes or replaces the sandbox's own changes needs `--allow-destructive`.
  When the sandbox or the tenant changed since the plan, the new plan is printed and it exits 1
  (`REFRESH_PLAN_STALE`): run it again to apply that one.
- `archive` decommissions the sandbox's tenant; its slug stays taken. It asks first.
- There is no `promote`: a change made in a sandbox reaches the tenant by git: export it from the
  sandbox, open a pull request, and let CI apply it.

## Agents, MCP clients and types

```bash
kelta manifest                       # every command as one JSON document, before signing in
kelta manifest --group mcp
kelta docs                           # the topics: agent, commands, mcp
kelta docs agent                     # the CLI for an agent: sign-in, output, exit codes, consent
kelta mcp install claude-code        # register kn-mcp with an MCP client (claude-code, claude-desktop, cursor, vscode, generic)
kelta mcp install claude-code --admin # the same for kn-mcp's admin address, as a second entry
kelta mcp install cursor --print     # print the entry instead of writing it
kelta mcp serve                      # what the client runs: a stdio proxy to the tenant's kn-mcp
kelta sdk types --out src/kn-types.ts
kelta sdk types --out src/kn-types.ts --check
```

- `manifest` and `docs` need no session and send no request. Every command has examples; the
  full reference is [`docs/commands.md`](docs/commands.md) (generated: `pnpm run gen:docs`).
- `mcp install <client>` checks that kn-mcp answers (`--no-check` skips it), then writes an entry
  that runs `kelta mcp serve --profile <profile>`: no token is ever written. A file client's JSON
  file keeps its other keys; a different entry of the same name is replaced only after consent
  (`--yes`). `claude-code` runs `claude mcp add-json` (with `--yes`, `remove` first). It needs a
  profile: `KN_BASE_URL`+`KN_API_TOKEN` is refused (`PROFILE_REQUIRED`). The clients and their
  files are platform data: kn-protocol `cli/mcp-clients.json`.
- `--admin` on `mcp install` and `mcp serve` uses kn-mcp's admin address, whose tools change the
  workspace's setup; it needs the permission `KN_MCP__ADMIN`, the user address `KN_MCP__USE`. The
  entry is named `kn-<profile>-admin`, so both can be installed.
- `mcp serve` forwards each JSON-RPC line on standard input to `<origin>/<slug>/modules/kn-mcp`
  (with `--admin`, `…/kn-mcp/admin`) with the profile's session and writes each answer as one line; up to `--max-in-flight` (8)
  requests at once, each within `--timeout` (130 s). A session that ends answers `SESSION_ENDED`,
  then `AUTH_REQUIRED` until `kelta auth login` signs in again; the proxy keeps running.
- `sdk types` writes the TypeScript types of the collections you can read (`@kn/sdk` codegen);
  `--check` writes nothing and fails `TYPES_STALE` when the file differs; `--schemas <dir>`
  reads `*.schema.json` files instead, with no session.
- An API token made in the web app's API tokens page can also be used by a client that speaks
  MCP over HTTP: with one of kn-mcp's permissions, the created-token dialog shows that
  client's configuration with the token; with both, it asks which address.

## Output and exit codes

`--output text|json` (default `text`). With `--output json`, or when stderr is not a
terminal, a failure prints a JSON:API error document on stderr with its code in `meta.exitCode`.

| Exit | Means |
|---|---|
| 0 | Done |
| 1 | The request or the machine failed (network, store, server, digest) |
| 2 | Invalid arguments, or a confirmation was needed; an environment connection where a profile is needed (`PROFILE_REQUIRED`), a client with no file on this system (`CLIENT_NOT_ON_THIS_OS`); an unknown or read-only config type (`UNKNOWN_CONFIG_TYPE`, `CONFIG_TYPE_READ_ONLY`); a flag that changes the key (`KEY_MISMATCH`); an unknown or platform-maintained field (`UNKNOWN_FIELD`, `FIELD_NOT_WRITABLE`), a value that does not fit its type (`INVALID_VALUE`), a secret given as an argument (`SECRET_ON_COMMAND_LINE`), a setting that is not a quota (`NOT_A_QUOTA`); an assignment that is not one of your live ones (`ASSIGNMENT_NOT_LIVE`) or that needs `kelta auth login --select-account` (`STEP_UP_REQUIRED`) |
| 3 | Not signed in, or the session ended; a personal access token on a command that issues a credential (`SESSION_REQUIRED`) |
| 4 | No such profile, config item, record, flow, user or tenant, or kn-mcp (or its admin address) is not on the tenant (`MCP_NOT_INSTALLED`; `CONFIG_ITEM_NOT_FOUND`, `FLOW_NOT_FOUND`, `USER_NOT_FOUND`, `TENANT_NOT_FOUND`, `SANDBOX_NOT_FOUND`) |
| 5 | The profile already exists; the item changed since it was read (`ITEM_CHANGED`), a destructive plan without `--allow-destructive` (`DESTRUCTIVE_NOT_ALLOWED`), a blocked plan (`PLAN_BLOCKED`), a plan that moved (`PLAN_STALE`), a plan whose digest is not the one approved (`PLAN_CHANGED`), an operation plan this kelta does not know (`PLAN_UNKNOWN_OPERATION`) or that is not pending (`PLAN_NOT_PENDING`); a stale write (`STALE_WRITE`), a final run (`FLOW_RUN_FINAL`), an existing file (`FILE_EXISTS`), a rate limit |

Exit 1 also covers a run that failed or was cancelled (`FLOW_RUN_FAILED`, `FLOW_RUN_CANCELLED`), a
sandbox that did not become active (`SANDBOX_FAILED`), a refresh plan that changed after it was
shown (`REFRESH_PLAN_STALE`), an operation plan on a profile that is not a signed-in session
(`PLAN_NEEDS_SESSION`) or whose typed confirmation did not match (`NOT_CONFIRMED`), a
wait that timed out or was interrupted (`WAIT_TIMEOUT`, `WAIT_INTERRUPTED`), a next link off the
tenant's API (`NEXT_LINK_REFUSED`), the server's `403`, an MCP client's file that is not a JSON
object or is a symlink (`CLIENT_CONFIG_INVALID`), a client command that is not installed or failed
(`CLIENT_NOT_FOUND`, `CLIENT_COMMAND_FAILED`), a kn-mcp request past its deadline (`MCP_TIMEOUT`)
and stale or failed types (`TYPES_STALE`, `TYPES_GENERATION_FAILED`).

## Where it keeps things

| Path | Holds |
|---|---|
| `~/.config/kelta/config.json` (`$XDG_CONFIG_HOME/kelta`, or `KN_CONFIG_DIR`) | Profiles: base URL, issuer, client, sign-in method, store. No secret |
| The system keychain (service `kelta-cli`) | The tokens, when a keychain is available |
| `~/.config/kelta/credentials/<profile id>.json` | The tokens otherwise: mode `0600` in a `0700` directory; the CLI refuses a file another user can read or a symlink |

`KN_CREDENTIAL_STORE=auto|keychain|file` picks the store (default `auto`: the keychain when
it answers, else the file, with a notice).

## Environment

| Variable | Effect |
|---|---|
| `KN_PROFILE` | The active profile |
| `KN_BASE_URL` + `KN_API_TOKEN` | A connection with a personal access token and nothing stored; one alone is refused |
| `KN_CONFIG_DIR` | The config directory |
| `KN_CREDENTIAL_STORE` | `auto`, `keychain` or `file` |
| `KN_CLI_REFRESH_SKEW_SECONDS` | Refresh this many seconds before the access token expires (default 60, 0–3600) |
| `KN_UPDATE_CHECK` | `0` turns the daily update notice off |
| `KN_INSTALL_DIR` | Where `install.sh` installs `kelta` |
