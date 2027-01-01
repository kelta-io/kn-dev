# Command reference

Generated from the command definitions by `pnpm run gen:docs` (`scripts/gen-docs.ts`): do not
edit it by hand. `kelta manifest` prints the same as JSON; `kelta docs agent` is the guide.

## kelta auth

Sign in and out, and show the session.

### kelta auth login

Sign in to a tenant in the browser (or store a token from stdin with --with-token).

```text
kelta auth login [options]
```

It needs no session.

| Option | Description |
|---|---|
| `--base-url <url>` | the tenant, <origin>/<slug> (default: the profile’s) |
| `--no-browser` | print the sign-in URL instead of opening a browser |
| `--with-token` | read a personal access token from standard input |
| `--select-account` | choose where to work (which of your assignments) at sign-in |
| `--issuer <url>` | the issuer (default: from <origin>/cli/config.json) |
| `--client-id <id>` | the OAuth client (default: from <origin>/cli/config.json) |
| `--timeout <seconds>` | how long to wait for the sign-in, 10-1800 (default 300) |
| `--port <port>` | the loopback port, 1024-65535 (default: one the OS picks) |

- sign in through the browser; the profile is named after the slug:

  ```bash
  kelta auth login --base-url https://<host>/<slug>
  ```

- store a personal access token read from standard input:

  ```bash
  kelta auth login --base-url https://<host>/<slug> --with-token
  ```

- sign the active profile in again, choosing which assignment to work in:

  ```bash
  kelta auth login --select-account
  ```

### kelta auth logout

Sign out: revoke the session on the server, then delete it here.

```text
kelta auth logout [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--revoke` | for a token profile: also revoke the personal access token |

- sign the active profile out and end its session:

  ```bash
  kelta auth logout
  ```

- also revoke the stored personal access token:

  ```bash
  kelta auth logout --revoke
  ```

### kelta auth status

Show the profile, its tenant, issuer, method and store, and whether it is signed in.

```text
kelta auth status [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--offline` | do not ask the server who you are |

- who the active profile is signed in as:

  ```bash
  kelta auth status
  ```

- what is stored, without a request:

  ```bash
  kelta auth status --offline --output json
  ```

### kelta auth switch

List your live assignments, or switch the session to one of them (where you work).

```text
kelta auth switch [assignment-id]
```

It needs a session.

- list your live assignments; * marks the active one:

  ```bash
  kelta auth switch
  ```

- switch the session to that assignment:

  ```bash
  kelta auth switch <assignment-id>
  ```

## kelta profile

Manage profiles (one tenant each).

### kelta profile list

List the profiles; the active one is marked.

```text
kelta profile list
```

It needs no session.

- every profile, the default marked:

  ```bash
  kelta profile list
  ```

### kelta profile show

Show one profile (default: the active one).

```text
kelta profile show [name]
```

It needs no session.

- one profile's base URL, issuer and store:

  ```bash
  kelta profile show <profile>
  ```

### kelta profile use

Make a profile the default.

```text
kelta profile use <name>
```

It needs no session.

- make a profile the default:

  ```bash
  kelta profile use <profile>
  ```

### kelta profile rename

Rename a profile; its session stays.

```text
kelta profile rename <from> <to>
```

It needs no session.

- rename a profile:

  ```bash
  kelta profile rename <profile> <new-name>
  ```

### kelta profile remove

Sign a profile out (revoking its session) and delete it.

```text
kelta profile remove <name>
```

It needs no session.

- remove a profile and its stored session:

  ```bash
  kelta profile remove <profile>
  ```

## Top-level commands

### kelta api

Send one request to the tenant's API and print the answer verbatim.

```text
kelta api <method> <path> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--data <json>` | the body: JSON, @file, or - for standard input |
| `--header <name:value>` | a request header (repeats) (repeats) |
| `--yes` | do not ask before a method other than GET or HEAD |

- the signed-in user:

  ```bash
  kelta api GET /api/me
  ```

- the five newest records of a collection:

  ```bash
  kelta api GET '/api/<collection>?page[size]=5&sort=-createdAt'
  ```

- create a record from a JSON:API document in a file:

  ```bash
  kelta api POST /api/<collection> --data @<file> --yes
  ```

### kelta config

Read and change the tenant's configuration, one config type at a time (kelta config --help).

```text
kelta config [args]
```

It needs a session; may ask for consent (`--yes`).

- the tenant's config types:

  ```bash
  kelta config
  ```

- the items of a config type:

  ```bash
  kelta config <type> list
  ```

#### kelta config <type> list

List the items (--provenance, --in-tree, --prefix).

```text
kelta config <type> list [options]
```

| Option | Description |
|---|---|
| `--provenance <value>` | only items of this provenance |
| `--in-tree <bool>` | only items in (true) or out of (false) the tree |
| `--prefix <text>` | only keys that start with it |

- the items whose key starts with a prefix:

  ```bash
  kelta config <type> list --prefix <prefix>
  ```

#### kelta config <type> get

Print one item form.

```text
kelta config <type> get <key>
```

- one item form, ready to edit and apply:

  ```bash
  kelta config <type> get <key>
  ```

#### kelta config <type> schema

Print the type's schema.

```text
kelta config <type> schema
```

- the type's schema: the flags apply takes:

  ```bash
  kelta config <type> schema
  ```

#### kelta config <type> apply

Plan and apply items from -f files or flags.

```text
kelta config <type> apply [key] [options]
```

The tenant's own flags: `kelta config <type> schema`.

| Option | Description |
|---|---|
| `-f, --file <path>` | a JSON item form or array of them; - for standard input (repeats) (repeats) |
| `--unset <property>` | remove a top-level property (repeats) (repeats) |
| `--allow-destructive` | apply a plan with destructive steps |
| `--yes` | do not ask before applying |
| `--dry-run` | plan and print, apply nothing |
| `--show-values` | print each change's values |
| `--environment <name>` | the environment whose overlay holds this tenant's values |

- plan and apply the item forms of a file:

  ```bash
  kelta config <type> apply -f <file> --yes
  ```

- print the plan only:

  ```bash
  kelta config <type> apply -f <file> --dry-run
  ```

#### kelta config <type> delete

Plan and apply the deletion of items.

```text
kelta config <type> delete <keys> [options]
```

| Option | Description |
|---|---|
| `--yes` | do not ask before applying |
| `--dry-run` | plan and print, apply nothing |
| `--show-values` | print each change's values |
| `--environment <name>` | the environment whose overlay holds this tenant's values |

- plan and apply the deletion of an item:

  ```bash
  kelta config <type> delete <key> --yes
  ```

#### kelta config seed

Write the published rows of a collection as seed files (bundle seed/).

```text
kelta config seed <verb> <collection> [options]
```

| Option | Description |
|---|---|
| `--filter <name=value>` | only rows whose attribute has the value (repeats) (repeats) |
| `--out <dir>` | the directory that gets seed/<collection>/k~<key>.json (default .) |

- the published definition sets as seed files:

  ```bash
  kelta config seed pull field-definition-sets --out <dir>
  ```

### kelta approve

Carry out an agent's operation plan as you, or approve a config plan's digest for a personal access token.

```text
kelta approve [plan-id] [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--reject` | withdraw the operation plan <plan-id> instead |
| `--list` | list your pending operation plans |
| `--digest <digest>` | the plan digest to approve (the hint of DESTRUCTIVE_NEEDS_SESSION) |
| `-f, --file <file>` | the plan request (JSON attributes of a config plan); - is stdin |
| `--yes` | do not ask first (the --digest form only: a plan id is confirmed at a terminal) |

- show an agent's operation plan, and carry it out as you after you type its id's first 8 characters:

  ```bash
  kelta approve <plan-id>
  ```

- withdraw the operation plan:

  ```bash
  kelta approve <plan-id> --reject
  ```

- your pending operation plans:

  ```bash
  kelta approve --list
  ```

- print the plan and approve its digest for a personal access token:

  ```bash
  kelta approve --digest <digest> -f <file> --yes
  ```

- the plan request from standard input:

  ```bash
  kelta approve --digest <digest> -f - --yes
  ```

### kelta records

Read and change any collection's records, typed by its definition (kelta records --help).

```text
kelta records [args]
```

It needs a session; may ask for consent (`--yes`).

- records of a collection:

  ```bash
  kelta records list <collection> --filter <field>=<value> --sort -createdAt --max 20
  ```

- search every collection you can read:

  ```bash
  kelta records search <text>
  ```

#### kelta records list

List records of a collection (--filter, --sort, --fields, --include, --all).

```text
kelta records list <collection> [options]
```

| Option | Description |
|---|---|
| `--filter <field[.op]=value>` | a filter (repeats, ANDed) (repeats) |
| `--sort <fields>` | sort fields, - for descending (a,-b) |
| `--fields <fields>` | the fields to read and show (a,b) |
| `--include <relationships>` | related records to include |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- every matching record:

  ```bash
  kelta records list <collection> --filter <field>=<value> --all
  ```

#### kelta records get

Read one record.

```text
kelta records get <collection> <id> [options]
```

| Option | Description |
|---|---|
| `--fields <fields>` | the fields to read |
| `--include <relationships>` | related records to include |

- one record with related ones:

  ```bash
  kelta records get <collection> <id> --include <relationship>
  ```

#### kelta records create

Create a record (--set field=value, --data).

```text
kelta records create <collection> [options]
```

The tenant's own flags: `kelta records create <collection> --help`.

| Option | Description |
|---|---|
| `--set <field=value>` | a field value, typed by the field (repeats) (repeats) |
| `--set-stdin <field>` | read one secret field value from standard input |
| `--data <json>` | field values as a JSON object: JSON, @file, or - for standard input |

- create a record, each value typed by its field:

  ```bash
  kelta records create <collection> --set <field>=<value>
  ```

#### kelta records update

Change the given fields of a record.

```text
kelta records update <collection> <id> [options]
```

The tenant's own flags: `kelta records update <collection> --help`.

| Option | Description |
|---|---|
| `--set <field=value>` | a field value, typed by the field (repeats) (repeats) |
| `--set-stdin <field>` | read one secret field value from standard input |
| `--data <json>` | field values as a JSON object: JSON, @file, or - for standard input |
| `--if-match <etag>` | refuse the write if the record changed (If-Match) |

- change fields unless the record changed:

  ```bash
  kelta records update <collection> <id> --set <field>=<value> --if-match <etag>
  ```

#### kelta records delete

Delete a record.

```text
kelta records delete <collection> <id> [options]
```

| Option | Description |
|---|---|
| `--yes` | do not ask before deleting |

- delete a record:

  ```bash
  kelta records delete <collection> <id> --yes
  ```

#### kelta records search

Search every collection you can read.

```text
kelta records search <text> [options]
```

| Option | Description |
|---|---|
| `--size <n>` | the number of hits (page[size]) |

- the ten best hits across collections:

  ```bash
  kelta records search <text> --size 10
  ```

### kelta manifest

Print every command as one JSON document (arguments, options, consent, examples, exit codes).

```text
kelta manifest [options]
```

It needs no session.

| Option | Description |
|---|---|
| `--group <group>` | only the commands of one group ("" for the top-level ones) |

- every command, before signing in:

  ```bash
  kelta manifest
  ```

- the commands of one group:

  ```bash
  kelta manifest --group mcp
  ```

### kelta docs

Print the agent guide and the other topics (kelta docs lists them).

```text
kelta docs [topic]
```

It needs no session.

- the topics:

  ```bash
  kelta docs
  ```

- the guide for an agent that drives the CLI:

  ```bash
  kelta docs agent
  ```

### kelta version

Print the version, commit and target of this build.

```text
kelta version
```

It needs no session.

- the version, commit and target:

  ```bash
  kelta version --output json
  ```

### kelta update

Install the kelta build the platform serves.

```text
kelta update [options]
```

It needs no session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--check` | only report whether the served build differs |
| `--base-url <url>` | the platform, <origin>/<slug> (default: the active profile’s) |
| `--yes` | install from an origin no profile names without asking |

- whether the platform serves another build:

  ```bash
  kelta update --check
  ```

- install the build the active profile's platform serves:

  ```bash
  kelta update
  ```

- install from a platform no profile names:

  ```bash
  kelta update --base-url https://<host>/<slug> --yes
  ```

## kelta flow-runs

Start, read, cancel and retry flow runs.

### kelta flow-runs start

Start a run of a flow, its input typed by the flow's inputSchema.

```text
kelta flow-runs start <flow> [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--input <json>` | the whole input: JSON, @file, or - for standard input |
| `--set <key=value>` | one input property, typed by the input schema (repeats) (repeats) |
| `--record <collection:id>` | the record a record flow runs against |
| `--test` | a test run |
| `--wait` | wait until the run is final; a failed or cancelled run exits 1 |
| `--timeout <seconds>` | how long --wait waits (default 300, at most 3600) |

- start a flow and wait for its outcome:

  ```bash
  kelta flow-runs start <flow> --set <key>=<value> --wait
  ```

- start a flow with a JSON input:

  ```bash
  kelta flow-runs start <flow> --input @<file>
  ```

### kelta flow-runs list

List runs, newest first.

```text
kelta flow-runs list [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--flow <flow>` | only this flow's runs (name or id) |
| `--status <status>` | only runs in this status |
| `--test` | only test runs |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- the latest failed runs of a flow:

  ```bash
  kelta flow-runs list --flow <flow> --status FAILED --max 20
  ```

### kelta flow-runs get

Show one run, and with --steps its step log.

```text
kelta flow-runs get <id> [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--steps` | also read the run's every step |

- one run with its steps:

  ```bash
  kelta flow-runs get <run-id> --steps
  ```

### kelta flow-runs cancel

Cancel a run that is not final.

```text
kelta flow-runs cancel <id> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--yes` | do not ask before cancelling |

- cancel a running flow run:

  ```bash
  kelta flow-runs cancel <run-id> --yes
  ```

### kelta flow-runs retry

Retry a run as a new run (--mode full or from-failure).

```text
kelta flow-runs retry <id> [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--mode <mode>` | full (default) or from-failure |
| `--wait` | wait until the run is final; a failed or cancelled run exits 1 |
| `--timeout <seconds>` | how long --wait waits (default 300, at most 3600) |

- retry a failed run and wait:

  ```bash
  kelta flow-runs retry <run-id> --wait
  ```

## kelta reports

List, run, export and check reports.

### kelta reports list

List the reports you can open, by title.

```text
kelta reports list [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--folder <name>` | only the reports in this folder (name or id) |
| `--mine` | only your own |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- your own reports:

  ```bash
  kelta reports list --mine
  ```

### kelta reports run

Run a report as you and print its tables.

```text
kelta reports run <report> [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--param <key=value>` | one of the report's choices, typed by the report; a date range is a preset or from..to; null is none (repeats) |
| `--dataset <key>` | run and print only this data set |

- a report's tables:

  ```bash
  kelta reports run <report>
  ```

- one data set, with a choice of yours, as JSON:

  ```bash
  kelta reports run <report> --param <key>=<value> --dataset <key> --output json
  ```

### kelta reports export

Make a file of a report and write it.

```text
kelta reports export <report> [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--format <format>` | pdf, xlsx or csv (required) |
| `--out <file>` | the file to write; an existing one is refused (required) |
| `--param <key=value>` | one of the report's choices, typed by the report (repeats) |
| `--dataset <key>` | csv: the data set to write, when the report has several |
| `--timeout <seconds>` | how long to wait for the file (default 300, at most 3600) |

- a report as a PDF:

  ```bash
  kelta reports export <report> --format pdf --out <file>
  ```

- one data set of a report as CSV:

  ```bash
  kelta reports export <report> --format csv --dataset <key> --out <file>
  ```

### kelta reports check

Check a report definition, and exit 1 when it has an error.

```text
kelta reports check <file>
```

It needs a session.

- the problems of a definition, a line each:

  ```bash
  kelta reports check <file>
  ```

## kelta users

Invitations, password resets, claim links and sign-in history (list and edit users with kelta records).

### kelta users invite

Send (or resend) a user's invitation.

```text
kelta users invite <user> [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--tenant <tenant>` | another tenant's user (platform admin): slug or id |

- send a user an invitation:

  ```bash
  kelta users invite <email>
  ```

### kelta users reset-password

Send a password reset; it ends the user's sessions and forces a change.

```text
kelta users reset-password <user> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--tenant <tenant>` | another tenant's user (platform admin): slug or id |
| `--yes` | do not ask first |

- send a password reset and end the user's sessions:

  ```bash
  kelta users reset-password <email> --yes
  ```

### kelta users claim-link

Mint a claim link that gives a user without a credential their first one.

```text
kelta users claim-link <user> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--tenant <tenant>` | another tenant's user (platform admin): slug or id |
| `--out <path>` | write the link to this new 0600 file instead of standard output |
| `--yes` | do not ask first |

- mint a claim link into a new private file:

  ```bash
  kelta users claim-link <email> --out <file> --yes
  ```

### kelta users sign-ins

A user's sign-ins, successes and failures, newest first.

```text
kelta users sign-ins <user> [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- a user's latest sign-ins:

  ```bash
  kelta users sign-ins <email> --max 20
  ```

## kelta tokens

Personal access tokens: your own, or with --user a user's.

### kelta tokens list

List personal access tokens (never the tokens themselves).

```text
kelta tokens list [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--user <user>` | a user's tokens (id or email; needs MANAGE_USERS) |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- your personal access tokens:

  ```bash
  kelta tokens list
  ```

### kelta tokens create

Mint a personal access token; it is shown once.

```text
kelta tokens create [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--name <name>` | the token's name (required) |
| `--expires-at <instant>` | when it expires (RFC 3339) |
| `--expires-in <days>` | days until it expires (default 30) |
| `--user <user>` | a user's tokens (id or email; needs MANAGE_USERS) |
| `--yes` | with --user: do not ask before minting a token that acts as the user |

- mint a token for yourself; it is printed once:

  ```bash
  kelta tokens create --name <name> --expires-in 30
  ```

- mint a token that acts as another user:

  ```bash
  kelta tokens create --name <name> --user <email> --yes
  ```

### kelta tokens revoke

Revoke a personal access token.

```text
kelta tokens revoke <id> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--user <user>` | a user's tokens (id or email; needs MANAGE_USERS) |
| `--yes` | do not ask first |

- revoke one of your tokens:

  ```bash
  kelta tokens revoke <token-id> --yes
  ```

## kelta quotas

The tenant's quotas; a platform admin sets them per tenant.

### kelta quotas list

Show the tenant's quotas: limit, where it comes from, and usage.

```text
kelta quotas list [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--tenant <tenant>` | another tenant's quotas (slug or id; platform admin) |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- the tenant's quotas and their use:

  ```bash
  kelta quotas list
  ```

### kelta quotas set

Set a tenant's quota (platform admin).

```text
kelta quotas set <key> <limit> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--tenant <tenant>` | the tenant (slug or id; platform admin) |
| `--yes` | do not ask first |

- set a tenant's quota (platform admin):

  ```bash
  kelta quotas set <key> <limit> --tenant <tenant> --yes
  ```

### kelta quotas clear

Clear a tenant's own quota value, so its tier's or the platform's applies (platform admin).

```text
kelta quotas clear <key> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--tenant <tenant>` | the tenant (slug or id; platform admin) |
| `--yes` | do not ask first |

- back to the default:

  ```bash
  kelta quotas clear <key> --tenant <tenant> --yes
  ```

## kelta tenants

Tenants (platform admin).

### kelta tenants list

List tenants (platform admin).

```text
kelta tenants list [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--status <status>` | only tenants in this status |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- the active tenants:

  ```bash
  kelta tenants list --status ACTIVE
  ```

### kelta tenants get

Show one tenant (platform admin).

```text
kelta tenants get <tenant>
```

It needs a session.

- one tenant by slug or id:

  ```bash
  kelta tenants get <tenant>
  ```

### kelta tenants create

Create a tenant and its first admin (platform admin).

```text
kelta tenants create [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--slug <slug>` | the tenant's slug (required) |
| `--name <name>` | the tenant's name (required) |
| `--tier <code>` | the tenant's tier (edition); default the platform's |
| `--admin-email <email>` | the first admin's email (required) |
| `--admin-first-name <name>` | the first admin's first name |
| `--admin-last-name <name>` | the first admin's last name |
| `--claim-link-out <path>` | write the first admin's claim link to this new 0600 file |

- create a tenant and write its first admin's claim link:

  ```bash
  kelta tenants create --slug <slug> --name <name> --admin-email <email> --claim-link-out <file>
  ```

### kelta tenants update

Change a tenant's name, tier or status (platform admin).

```text
kelta tenants update <tenant> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--name <name>` | the new name |
| `--tier <code>` | the new tier (edition) |
| `--status <status>` | the new status |
| `--yes` | do not ask before a status change |

- rename a tenant:

  ```bash
  kelta tenants update <tenant> --name <name>
  ```

- suspend a tenant:

  ```bash
  kelta tenants update <tenant> --status SUSPENDED --yes
  ```

## kelta audit

The audit logs: events, configuration changes, the platform.

### kelta audit events

The tenant's audit log, newest first.

```text
kelta audit events [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--category <category>` | only this category (sign-in, …) |
| `--type <eventType>` | only this event type |
| `--user <user>` | only this user's events (id or email) |
| `--since <instant>` | only entries at or after this instant (RFC 3339) |
| `--until <instant>` | only entries before this instant (RFC 3339) |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- audit events since a date:

  ```bash
  kelta audit events --category <category> --since 2026-11-01T00:00:00Z
  ```

### kelta audit config

Configuration changes, newest first.

```text
kelta audit config [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--type <configType>` | only this config type |
| `--since <instant>` | only entries at or after this instant (RFC 3339) |
| `--until <instant>` | only entries before this instant (RFC 3339) |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- the latest changes of one config type:

  ```bash
  kelta audit config --type <config-type> --max 50
  ```

### kelta audit platform

The platform's audit log, newest first (platform admin).

```text
kelta audit platform [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--type <eventType>` | only this event type |
| `--tenant <tenant>` | only events about this tenant (slug or id) |
| `--since <instant>` | only entries at or after this instant (RFC 3339) |
| `--until <instant>` | only entries before this instant (RFC 3339) |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- platform audit events about one tenant:

  ```bash
  kelta audit platform --tenant <tenant>
  ```

## kelta sandbox

Sandboxes: child tenants holding a copy of the tenant's configuration.

### kelta sandbox list

List the tenant's sandboxes, newest first.

```text
kelta sandbox list [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--status <status>` | only this status (PROVISIONING, ACTIVE, FAILED, ARCHIVING, ARCHIVED) |
| `--all` | read every page (links.next), up to --max rows |
| `--max <n>` | stop --all after n rows (default 10000, at most 100000) |
| `--size <n>` | the page size (page[size]); the server clamps it |

- the tenant's sandboxes:

  ```bash
  kelta sandbox list
  ```

- the sandboxes whose last step failed:

  ```bash
  kelta sandbox list --status FAILED
  ```

### kelta sandbox show

Show one sandbox by name: its slug, status and last failure.

```text
kelta sandbox show <name>
```

It needs a session.

- a sandbox's row:

  ```bash
  kelta sandbox show <name>
  ```

### kelta sandbox create

Create a sandbox: a child tenant with a copy of this tenant's configuration (a session only).

```text
kelta sandbox create <name> [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--description <text>` | a description (at most 500 characters) |
| `--empty` | copy no configuration: the sandbox holds only the core package |
| `--wait` | wait until it is ACTIVE; a failed sandbox exits 1 |
| `--timeout <seconds>` | how long --wait waits (default 900, at most 3600) |

- create a sandbox and wait until it is ACTIVE:

  ```bash
  kelta sandbox create <name> --wait
  ```

- a sandbox with only the core package:

  ```bash
  kelta sandbox create <name> --empty --description <text>
  ```

### kelta sandbox refresh

Copy this tenant's configuration onto a sandbox again: plan, show, then apply (the owner).

```text
kelta sandbox refresh <name> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--plan-only` | print the plan and stop |
| `--allow-destructive` | apply a plan that deletes or replaces the sandbox's own changes |
| `--yes` | do not ask first |

- what a refresh would change:

  ```bash
  kelta sandbox refresh <name> --plan-only
  ```

- refresh, replacing the sandbox's own changes:

  ```bash
  kelta sandbox refresh <name> --allow-destructive --yes
  ```

### kelta sandbox archive

Archive a sandbox: its tenant is decommissioned and its slug stays taken (a session only).

```text
kelta sandbox archive <name> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--yes` | do not ask first |

- archive a sandbox:

  ```bash
  kelta sandbox archive <name> --yes
  ```

## kelta mcp

Connect an MCP client to the tenant's kn-mcp.

### kelta mcp serve

A stdio MCP server that forwards each message to the tenant's kn-mcp with the profile's session.

```text
kelta mcp serve [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--admin` | use kn-mcp's admin address: the tools that change the workspace's setup |
| `--max-in-flight <n>` | requests sent at once, 1-32 (default 8) |
| `--timeout <seconds>` | each request's deadline, 10-600 (default 130) |

- what an MCP client runs (kelta mcp install writes it):

  ```bash
  kelta mcp serve --profile <profile>
  ```

- the same for the admin address (kelta mcp install --admin writes it):

  ```bash
  kelta mcp serve --profile <profile> --admin
  ```

### kelta mcp install

Write an MCP client's entry that runs kelta mcp serve for a profile (no token in it).

```text
kelta mcp install <client> [options]
```

It needs a session; may ask for consent (`--yes`).

| Option | Description |
|---|---|
| `--admin` | use kn-mcp's admin address: the tools that change the workspace's setup |
| `--name <name>` | the server name in the client (default kn-<profile>, with --admin kn-<profile>-admin) |
| `--print` | print the entry or the command; write and run nothing |
| `--no-check` | do not check kn-mcp answers first |
| `--yes` | replace an entry of the same name without asking |

- add the active profile's server to Cursor:

  ```bash
  kelta mcp install cursor
  ```

- register a profile with Claude Code:

  ```bash
  kelta mcp install claude-code --profile <profile>
  ```

- register the admin address beside the first entry:

  ```bash
  kelta mcp install claude-code --admin
  ```

- replace the project's VS Code entry:

  ```bash
  kelta mcp install vscode --yes
  ```

- print the entry for any stdio client:

  ```bash
  kelta mcp install generic --print
  ```

## kelta sdk

Generate TypeScript types for the tenant.

### kelta sdk types

Generate TypeScript types for the tenant's collections (@kn/sdk codegen).

```text
kelta sdk types [options]
```

It needs a session.

| Option | Description |
|---|---|
| `--out <file>` | the module to write (default kn-types.ts) |
| `--check` | write nothing; exit 1 (TYPES_STALE) when the file differs |
| `--schemas <dir>` | read *.schema.json files from a directory instead (no session) |

- the tenant's collections as types:

  ```bash
  kelta sdk types --out src/kn-types.ts
  ```

- fail CI when the types are stale:

  ```bash
  kelta sdk types --out src/kn-types.ts --check
  ```

- types from schema files, offline:

  ```bash
  kelta sdk types --schemas <dir> --out <file>
  ```
