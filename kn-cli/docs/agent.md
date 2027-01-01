# The kelta CLI for agents

`kelta` drives one Kelta Next tenant from a shell. This guide is what an agent needs to use it
without reading help pages. `kelta manifest` prints every command as JSON; `kelta docs commands`
is the same as a reference.

## Sign-in and connections

A profile is one tenant (`<origin>/<slug>`). The active connection is, in order: `--profile`,
`KN_PROFILE`, `KN_BASE_URL` with `KN_API_TOKEN` (a personal access token, nothing stored), or the
default profile.

```bash
kelta auth login --base-url https://<host>/<slug>
kelta auth status --output json
```

A browser sign-in stores the session in the OS keychain or a private file and refreshes it. In CI,
set `KN_BASE_URL` and `KN_API_TOKEN` instead. A token is never an argument: `--with-token` reads
it from standard input.

## Output and errors

- `--output json` prints the JSON:API document (or the command's own JSON) on stdout. Text is for
  people; parse JSON.
- A failure prints one JSON:API error document on stderr (`{"errors":[…]}`) when stderr is not a
  terminal or with `--output json`. Each error has `code`, `title`, `detail` and
  `meta.exitCode`; an API failure carries the server's error objects.
- Read `code`, never the text of `detail`.

## Exit codes

| Exit | Means |
|---|---|
| 0 | Done |
| 1 | The request or the machine failed |
| 2 | Invalid arguments, or a confirmation was needed |
| 3 | Not signed in, or the session ended |
| 4 | Not found |
| 5 | A conflict or a rate limit |

## Consent and --yes

A command that changes or deletes something important asks first on a terminal. With no terminal
it is refused (`CONFIRMATION_REQUIRED`, exit 2) unless it carries `--yes`. The manifest marks such
commands `dangerous`. Pass `--yes` only when the change is what you mean.

## Filters, sorting, fields and pages

`kelta records list` takes the platform's JSON:API grammar:

- `--filter <field>=<value>`, or `--filter <field>.<op>=<value>` (`eq`, `neq`, `gt`, `gte`, `lt`,
  `lte`, `in`, `contains`, `startsWith`, `isNull`); repeated filters are ANDed.
- `--sort <field>,-<field>`: `-` for descending.
- `--fields <field>,<field>`: the attributes to read.
- `--size <n>` sets `page[size]`; `--all` follows `links.next` up to `--max` rows.

A command's tenant-specific flags come from the tenant: `kelta records create <collection> --help`
lists a collection's fields, `kelta config <type> schema` a config type's.

## The escape hatch

`kelta api <METHOD> <path>` sends one request under `/api/` with the session and prints the answer
verbatim. A method other than `GET` or `HEAD` asks first.

```bash
kelta api GET /api/me
kelta api PATCH /api/<collection>/<id> --data @<file> --yes
```

## The manifest

`kelta manifest` needs no session and sends no request: read it before signing in. Each command
lists its arguments, its options (`takesValue`, `repeat`), `dangerous`, `requiresSession` and
runnable examples; `config` and `records` list their verbs.

```bash
kelta manifest --group records
```

## MCP

`kelta mcp install <client>` registers the tenant's kn-mcp in an MCP client; the client runs
`kelta mcp serve`, which forwards each message with the profile's session. The client holds no
token. With `--admin`, both use kn-mcp's admin address, whose tools change the workspace's setup.
`kelta docs mcp` says more.

## Canonical examples

```bash
kelta auth login --base-url https://<host>/<slug>
kelta manifest
kelta records list <collection> --filter <field>=<value> --sort -createdAt --output json
kelta records get <collection> <id> --output json
kelta records create <collection> --set <field>=<value> --output json
kelta records update <collection> <id> --set <field>=<value> --output json
kelta records delete <collection> <id> --yes
kelta config <type> apply -f <file> --dry-run
kelta flow-runs start <flow> --set <key>=<value> --wait
kelta reports run <report> --param <key>=<value> --output json
kelta api GET '/api/<collection>?page[size]=5'
```

## Gotchas

- A list prints one page unless `--all` is given; `--all` stops at `--max` rows.
- An update changes only the fields given; `--if-match <etag>` refuses a write over a newer one.
- A secret field is never an argument: `--set-stdin <field>` reads it from standard input.
- `KN_BASE_URL` alone is refused: it needs `KN_API_TOKEN`.
