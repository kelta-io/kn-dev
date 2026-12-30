# P5.22 — kn-cli agent ergonomics: the manifest, `docs`, `mcp install`, `mcp serve`, `sdk types`, the "use with" snippet

> **Status:** ✅ Built ([#678](https://github.com/kelta-io/kn-dev/pull/678); 2026-11-19; implementer session separate from the extractor;
> departures in §10). **Amended 2026-12-04** (C7): the proxy forwards MCP 2026-07-28 messages,
> which declare their version in `_meta` and send no `initialize`, with the headers spec p8/12 C1 and
> C3 require. Spec reviewed (Craig, 2026-11-19: "continue the plan and approve everything for
> me"; drafted 2026-11-18). Q1 is decided as recommended under that approval (§5).
> **Security review:** `mcp serve` sends the profile's session to kn-mcp from a long-running
> process, `mcp install` writes a command line into another program's configuration, and the
> created-token dialog puts a fresh PAT into a copyable snippet. So the reviewer bot read this spec
> before it merged; its findings and their answers are in §9.
> **Security paths it plans** (CLAUDE.md rule 10, added to `.github/security-paths.yaml` by the
> code PR, §8):
>
> - kn-cli `src/commands/mcp/**` (the proxy and the client-config writer);
> - kn-cli `src/http/**` (already listed: C7 adds the one fixed kn-mcp target to the session's
>   confinement);
> - kn-protocol `cli/mcp-clients.json` and `schemas/cli/mcp-clients.v1.schema.json` (the client
>   catalog and the schema that confines its templates: they decide what a client runs and where a
>   token is written), and the symlinks to the catalog in kn-cli and kn-shell (a PR could point one
>   at another file);
> - kn-shell `src/account/ApiTokens.tsx` and `src/account/useWith.ts` (the dialog that holds a
>   minted token, and the snippet renderer);
> - kn-cli `src/http/sdk.ts` (C15's adapter) falls under `src/http/**`.
>
> Every code PR of this slice touches one of them, so none auto-merges.
> **Repos (directories of the kn-dev monorepo):** `kn-cli/`, `kn-shell/`, `kn-protocol/`
> (two schemas, one data file), `acceptance/platform-modules/`. No kn-core, kn-identity, kn-mcp or
> kn-edge change: every command calls a route that exists. · **Extractor session:** the p5/22
> extractor session, 2026-11-18 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2fe937b2c` (kn-cli's sources last changed at `0d93c0467`).
> Trust the code at that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is
> dropped (Craig, 2026-11-02).
> **Amended by p8/41** ([kn-dev spec p8/41](../p8/41-mcp-small-tool-list.md), 2026-12-30): C7, C12, C13: `kelta mcp serve` and `mcp install` take `--admin`, the second fixed address (R29); C16: the dialog offers the address when the caller holds both permissions (R29).

Reference paths are relative to the `kelta-io/kelta` checkout. `CLI/` =
`kelta-web/packages/cli/src/`, `UI/` = `kelta-ui/app/src/`, `SPEC/` =
`.claude/docs/specs/kelta-cli/`. "Spec p1/NN" to "p5/NN" are earlier slices, and their terms are
used as defined there: base URL, profile, session, connection, secret record, `ApiSession`,
`CommandDefinition`, passthrough, collection schema, PAT, endpoint (kn-mcp's, spec p5/14 Terms),
install. The README's design calls 8 and 12 apply. Spec p5/19 (built) is the foundation: its exit
codes (R12), its error rendering (C20), its consent rule (C19), its token confinement (C18), its
environment (C9) and its secrets rule (C15) hold for every command here.

## 1. Scope

Inventory row: `cli.agent-ergonomics` (`cli-command:manifest`, `api`, `docs`, `mcp install`,
`mcp serve`, `sdk types`).

An agent, or a developer wiring one up, finds and uses everything the CLI does without a person
reading help pages, and connects an MCP client to the tenant's kn-mcp without pasting a token:

- **`kelta manifest`.** One JSON document describing every command: arguments, options, consent,
  whether it needs a session, and runnable examples. Generated from the `CommandDefinition`s at
  run time; nothing is hand-kept.
- **`kelta docs [topic]`.** The agent guide and the other topics, compiled into the binary.
- **`kelta mcp serve`.** A stdio MCP server that forwards each message to the tenant's kn-mcp
  endpoint (spec p5/14) with the profile's session. The MCP client holds no credential.
- **`kelta mcp install <client>`.** Writes (or prints) the client's configuration entry that runs
  `kelta mcp serve` for a profile, from a catalog of clients in kn-protocol.
- **`kelta sdk types`.** Runs `@kn/sdk/codegen` (spec p2/10) with the CLI's session: the tenant's
  collection schemas in, one TypeScript module out; `--check` for CI.
- **The created-token dialog's "use with" snippet** (kn-shell, spec p2/01 → Not ported): after a
  person mints a PAT, the dialog shows the MCP client configuration for kn-mcp with that token, from
  the same catalog.

`kelta api` (the raw request, inventory `cli-command:api`) is built by slice 19 (spec p5/19 R13,
C18); this slice only lists it in the manifest and the guide. Phase 5's gate runs this slice's
black-box cases (`acceptance/platform-modules/`, slice 23).

### Terms

| Term | Meaning |
|---|---|
| manifest | The JSON document `kelta manifest` prints (kn-protocol `schemas/cli/command-manifest.v1.schema.json`). Not the served build's `/cli/manifest.json` (spec p5/19 Terms), which keeps that name; this one is the *command* manifest. |
| example | A `{command, description}` pair on a `CommandDefinition`: a command line starting with `kelta`, runnable as written against a tenant that has the named things. |
| topic | One markdown document `kelta docs` prints, compiled into the binary from kn-cli `docs/<topic>.md`. |
| client catalog | kn-protocol `cli/mcp-clients.json` (schema `schemas/cli/mcp-clients.v1.schema.json`): one entry per MCP client with how to register a stdio server and how to configure an HTTP server. Platform data, versioned with the release. |
| proxy | `kelta mcp serve`: reads MCP messages from stdin, forwards each to the endpoint, writes the answers to stdout. |
| server name | The key of the entry in the client's configuration: `kn-<profile>` for `mcp install` (`--name` overrides), `kn-<slug>` for the snippet. 1–64 of `[A-Za-z0-9._-]`, starting with a letter or digit. |

## 2. Behavior to keep

Each row is a job today's CLI or UI does, with the reference that shows it. §3 says how Kelta Next
does it.

| # | Rule | Reference |
|---|---|---|
| R1 | `kelta manifest` prints a machine-readable catalog of every command, derived from the command registry: name, group, summary, arguments, options, dangerous, needs auth, examples, plus the exit codes, output formats and error envelope. `--group <g>` prints one group. The shape is versioned (`manifestVersion: 1`), additive within a major. | `CLI/commands/manifest.ts`, `CLI/registry/manifest.ts`; `SPEC/4-ai-ergonomics.md` §1, §3 |
| R2 | Every command carries examples, and a test parses each example against its command, so examples cannot drift from the code. | `CLI/registry/examples.test.ts`; `CLI/registry/types.ts` (`examples` required) |
| R3 | `kelta docs` lists the topics (`list`, the default) and prints one; `agent` is a condensed guide (auth model, output contract, exit codes, query grammar, the escape hatch, canonical examples, gotchas). An unknown topic is a usage error (exit 2) that names the topics. | `CLI/commands/docs.ts`, `CLI/docsgen/agentGuide.ts` |
| R4 | The command reference in the docs is generated from the registry, and a test fails when the checked-in copy is stale. | `CLI/docsgen/docsgen.test.ts`, `kelta-web/scripts/gen-docs.mjs` |
| R5 | `kelta mcp serve` is a stdio MCP server for a profile. stdout carries MCP frames only; every log line goes to stderr. It serves until the client closes stdin. | `CLI/commands/mcp.ts:186-254`; `CLI/registry/stdoutOwnership.test.ts` |
| R6 | The server forwards each JSON-RPC message to the hosted MCP endpoint with the profile's credential as the bearer; JSON-RPC ids pass through unchanged; a notification gets no answer. The hosted server is stateless, so the bridge is a per-message forwarder. | `CLI/mcp/remote.ts`; `SPEC/5-local-mcp.md` §1, §3 |
| R7 | `kelta mcp install <client>` produces the client configuration that launches `kelta mcp serve --profile <p>`, so the credential stays in the CLI's store, for `claude-code`, `claude-desktop`, `cursor` and `generic`. A GUI client gets the binary's absolute path (it does not inherit the login shell's `PATH`). | `CLI/commands/mcp.ts:98-108`, `:256-364` |
| R8 | `kelta sdk types` generates TypeScript types for the tenant through the CLI's authenticated client, writes them to `--out` (default a file in the current directory) and reports how many it wrote. | `CLI/commands/sdk.ts` |
| R9 | The created-token dialog shows, beside the token, a copyable command that registers the tenant's MCP server in Claude Code with that token as the bearer. | `UI/pages/ApiTokensPage/ApiTokensPage.tsx:223-230`, `:340-363` |

## 3. Deliberate changes

### The manifest and docs

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The manifest is generated from the `CommandDefinition`s, at run time, offline.** `kelta manifest` reads `COMMANDS` (kn-cli `src/cli.ts`) and prints, on stdout, always JSON (whatever `--output`): `{manifestVersion: 1, cli: {version, commit, target}, globalOptions, exitCodes, errorShape, environment, commands}`. `globalOptions` are the program's (`--profile`, `--output`, `--verbose`, `--version`); `exitCodes` is `errors.ts`'s `EXIT` map; `errorShape` names spec p5/19 C20's document; `environment` lists the variables of kn-cli's README table with one line each. Each command: `command` (`"kelta auth login"`), `group` (or null), `name`, `summary`, `arguments` (`name`, `description`, `required`), `options` (`flags`, `name` (the long flag), `takesValue`, `repeat`, `description`), `dangerous`, `requiresSession`, `passthrough`, `examples` (C2), and for a passthrough command `verbs` (C3). Commands are in `COMMANDS` order. `--group <g>` keeps that group's commands (a top-level command's group is `""`); an unknown group is `INVALID_ARGUMENTS`, exit 2, naming the groups. It needs no session, sends no request and reads no config, so an agent runs it before `auth login`; the passive update check (spec p5/19 C27) is skipped after `manifest`, `docs` and `mcp serve` as it is after `update` and `version` (kn-cli `src/cli.ts`). Today: zod schemas converted to JSON Schema per command (`CLI/registry/inputSchema.ts`). | yes | Rule 1's spirit for code: one source. Kelta Next's definitions carry commander flags, not zod schemas; the flags with `takesValue` and `repeat` are what an agent needs to build a line, and a JSON Schema would be a second, derived description of the same flags. |
| C2 | **Examples are required and parse-checked.** `CommandDefinition` gains `examples: readonly Example[]` (`{command: string, description: string}`), required and non-empty for every definition (`tsc` refuses a missing one; a unit test refuses an empty one). An example's `command` starts with `kelta `, is one line, and names only placeholders written `<like-this>` for values a reader supplies (a collection, an id). The unit test `manifest.test.ts › every example parses` replaces each placeholder with a fixed token and parses the line with the real commander program in a dry mode (no `run`), and fails when it parses to another command or is refused. An example whose line would ask for consent (spec p5/19 C19: `api` with a method other than `GET` or `HEAD`, a `delete`, a replacing `mcp install`) carries `--yes`; the unit test checks it by running the command's consent rule on the parsed line, so `kelta api GET …` needs none. | yes | R2. An example that does not parse is worse than none: an agent copies it. |
| C3 | **Passthrough commands describe their verbs.** `config` and `records` are passthrough (their verbs and flags come from the tenant, spec p5/20 C11, p5/21 C9). Their definitions gain `verbs`: one static entry per verb (`config <type> list`, `get`, `schema`, `apply`, `delete`; `records list`, `get`, `create`, `update`, `delete`, `search`) with its static options and examples, and the manifest prints them. Tenant-specific flags are not in the manifest: each verb's entry says where they come from (`kelta config <type> schema`, `kelta records create <collection> --help`), and the guide says the same. The manifest stays the same for every tenant. | yes | Rule 0 and rule 1: the binary names no collection or type; a manifest that read the tenant would need a session and would differ per caller. |
| C4 | **`kelta docs`.** `kelta docs` and `kelta docs list` print one line per topic, `<topic> — <its first heading>`, sorted. `kelta docs <topic>` prints the topic's markdown. Topics are kn-cli `docs/*.md`, compiled in at build (`import … with {type: 'text'}`): `agent` (sign-in and connections, the output and error contract, exit codes, consent and `--yes`, JSON:API filter, sort, fields and page grammar, `kelta api`, `kelta manifest`, MCP, ten canonical examples), `mcp` (`mcp install`, `mcp serve`, the snippet, troubleshooting by error code) and `commands` (C5). An unknown topic is `INVALID_ARGUMENTS`, exit 2, listing the topics. `--output json` prints `{topics: [{topic, title}]}` for the list and `{topic, title, markdown}` for one. No session. Today: `agent` plus authoring topics (`CLI/docsgen/authoringDocs.ts`). | yes | R3. Authoring topics are configuration docs, served by kn-mcp's resources (spec p5/14 C15) and slice 15; the CLI's docs cover the CLI. |
| C5 | **The command reference is generated.** `docs/commands.md` is rendered from the manifest (`scripts/gen-docs.ts`: one section per group, each command's usage, summary, options and examples) and checked in; `README.md`'s command section links it. `docs.test.ts › commands.md equals the generation` fails when it is stale, and `pnpm run gen:docs` rewrites it. Every `kelta …` line in `docs/agent.md` and `docs/mcp.md` code blocks is parse-checked as C2's examples are. | no | R4. |

### `kelta mcp serve`

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **A thin stdio proxy to one endpoint.** `kelta mcp serve` resolves the connection as every command does (spec p5/19 R7, C9: `--profile`, `KN_PROFILE`, `KN_BASE_URL`+`KN_API_TOKEN`, the default); with none it fails `AUTH_REQUIRED`, exit 3, before reading stdin. It then reads stdin as MCP's stdio transport (MCP 2025-11-25 → Transports → stdio): UTF-8, one JSON-RPC message per line, no embedded newline. Each message is `POST`ed to the endpoint (C7) and each answer written to stdout as one line. It adds no tool, resource or prompt of its own, and changes no message: the JSON-RPC `id`, `method` and `params` reach kn-mcp as sent, and kn-mcp's answer reaches the client as sent (re-serialized on one line). It runs until stdin ends: then it waits for answers still in flight (each bounded by C9's deadline), and exits 0. `SIGINT` or `SIGTERM` stops it at once with exit 0 (spec p5/19 `onInterrupt`). Today: an in-process MCP SDK server merging the hosted tools with `cli_` local tools (`CLI/mcp/server.ts`, `localTools.ts`). | yes | README design call 8: the tools are kn-mcp's, generated for the caller. A local tool set would be a second catalog to keep in step; an agent that needs a CLI command runs the CLI. No MCP SDK dependency: the proxy is line in, `POST`, line out. |
| C7 | **One fixed target.** The endpoint is `<origin>/<slug>/modules/kn-mcp` of the connection's base URL (spec p5/14 C6): no flag, setting or message changes it. kn-cli's `http/` gains `sendModule(rt, connection, log, req)`, which builds exactly that URL and nothing else, attaches the session's token as spec p5/19 C18 does for `/api/`, follows no redirect, and refreshes once and resends once on a `401` (spec p5/19 C1). The proxy sends `Content-Type: application/json`, `Accept: application/json, text/event-stream`, and the MCP headers of the message, decided per message (amended 2026-12-04 for spec p8/12): a message whose `params._meta["io.modelcontextprotocol/protocolVersion"]` is a string is an MCP 2026-07-28 message, sent with `MCP-Protocol-Version: <that string>`, `Mcp-Method: <method>`, and, for `tools/call` and `resources/read`, `Mcp-Name: <params.name or params.uri>`; any other message gets `MCP-Protocol-Version: <the initialize answer's result.protocolVersion>` once `initialize` has been answered, and nothing else, as before. `Mcp-Name` is the value as is when it is printable ASCII with no leading or trailing space and does not itself look like the sentinel (starts `=?base64?` and ends `?=`), else the revision's `=?base64?<RFC 4648 standard alphabet, padded, of its UTF-8>?=`. A value that cannot be a header (a version outside `[0-9A-Za-z.-]{1,32}`, a method that is not printable ASCII, a non-string name) is left out, so kn-mcp refuses the message (`-32020`, p8/12 C3) rather than the proxy guessing; no other header. `--verbose` prints request lines with the token redacted (spec p5/19 C15) and never a message body. | yes | Spec p5/19 C18's confinement, extended by one path: the session's token goes to the tenant's API and kn-mcp's endpoint, and nowhere else. kn-mcp admits a PAT or an access token (spec p5/14 C10). |
| C8 | **Answers.** kn-mcp answers a request `200` `text/event-stream` with one `message` event (spec p5/14 C8): the proxy writes its `data` as one stdout line, and ignores `: keep-alive` comments. A `200` `application/json` answer is written the same way (MCP allows either). A `202` (a notification or a response from the client) writes nothing. Any other answer to a message with an `id` becomes one JSON-RPC answer with that `id`: when the body is a JSON-RPC error answer (kn-mcp's `400`s, spec p5/14 C9), its `error` object unchanged; otherwise `{code: -32000, message: "<CLI code>: <detail>", data: {status, errors}}`, `errors` being the platform's JSON:API error objects when the body is one. A JSON-RPC answer whose `id` is `null` is written with the request's `id` when the request had one, so the client can match it. The CLI codes are spec p5/19's (`SESSION_ENDED`, `SESSION_UNCERTAIN`, `AUTH_REQUIRED`, `TOKEN_INVALID` for a `401` after the one refresh) and `MCP_NOT_INSTALLED` for a `404` (kn-mcp is not installed or is disabled on the tenant, spec p5/14 C10). For a notification that fails, one line on stderr. Lines answered locally, with nothing sent, as JSON-RPC 2.0 says: a line that is not JSON, `-32700` (parse error), `id: null`; JSON that is not one object (an array, a scalar), `-32600` (invalid request), `id: null`; a line over 1 MiB (kn-mcp's `maxBodyBytes`), `-32600`, `id: null`, the proxy buffering at most 1 MiB and discarding the rest of that line up to its newline. After any of these the proxy keeps serving. stderr carries one start line (`kelta mcp serve: <base URL> as <profile or "environment">`) and error lines; stdout carries only JSON-RPC lines. | yes | R5, R6. The client shows the reason on the call it made; a dead proxy would hide it. |
| C9 | **Order, concurrency and deadlines.** The first message is forwarded alone: later lines wait until its answer is written (MCP's lifecycle starts with `initialize`, and its answer fixes the protocol version header). Then up to 8 requests are in flight at once (`--max-in-flight`, 1–32); further requests wait in order. Notifications and `ping` never wait behind the cap. Answers are written as they arrive, each line whole, so two answers never interleave. Each request has a deadline of `--timeout` seconds (default 130, 10–600: kn-mcp's route timeout is 120 s, spec p5/14 C6); a request past it is aborted and answered `-32000` `MCP_TIMEOUT`. A `notifications/cancelled` from the client aborts the named request locally (its answer is not written, as MCP's cancellation says) and is forwarded too; a request still waiting for a slot is dropped. | yes | Rule 8: every remote call has an enforced timeout. A long tool call must not block a short one; kn-mcp is stateless, so a cancel only takes effect in the proxy. |
| C10 | **The session in a long-running process.** The proxy uses the connection's session as every command does: refresh before expiry and after a `401` under the per-profile lock (spec p5/19 C1, C16), so a proxy and other commands on the same profile never trip reuse detection. The session is read from the store on each request (kn-cli `auth/session.ts`): when it ends (`invalid_grant`), the record is deleted and that request is answered `SESSION_ENDED`, later ones `AUTH_REQUIRED`, until `kelta auth login` signs the profile in again; the next request then uses the new session, with no restart. The proxy does not exit, so the client shows the reason. Neither the token nor any part of the secret record reaches stdout, stderr, a log line or an error's `data` (spec p5/19 C15); `credentials/leaks.test.ts` gains the proxy. | yes | The client config holds no credential (R7), so the CLI's store is the only copy. |

### `kelta mcp install`

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C11 | **The clients are data.** kn-protocol `cli/mcp-clients.json` lists each client: `id`, `title`, `stdio` (how to register a stdio server) and, optionally, `http` (how to configure kn-mcp's endpoint with a bearer token, used only by C16's snippet). `stdio` is one of three kinds. `{kind: "file", paths: {<os>: <path>}, scope, pointer, entry}`: a JSON file (path `~`-relative for a `user` scope, relative to the working directory for a `project` scope), the JSON pointer of the servers object in it (`/mcpServers`, `/servers`), and the entry's template. `{kind: "command", add, remove?}`: the client's own registration command as argv templates, run without a shell. `{kind: "print", entry}`: printed only. `http` is `{pointer, entry}`: a JSON document, rendered as the object holding `{<name>: entry}` at `pointer`; there is no command-line form, so a token never lands on a command line or in shell history. Placeholders are whole JSON values or whole argv elements, never part of a longer string: `{name}`, `{command}`, `{args}`, `{env}` (stdio), `{entry}` (the rendered stdio entry as one JSON string, argv only), `{url}`, `{authorization}` (`Bearer <token>` as one value) (http). The schema (`additionalProperties: false`, a pattern on every string) refuses any other placeholder, a placeholder inside other text, a literal URL in an `http` template, and an `http` entry without `{url}` and `{authorization}`. The first catalog (Q1): `claude-code` (`command`: add `["claude", "mcp", "add-json", "--scope", "user", "{name}", "{entry}"]`, remove `["claude", "mcp", "remove", "--scope", "user", "{name}"]`; http: pointer `/mcpServers`, `{type: "http", url, headers: {Authorization}}`, the project file `.mcp.json`), `claude-desktop` (`file`, darwin `~/Library/Application Support/Claude/claude_desktop_config.json`, `/mcpServers`; no http), `cursor` (`file`, `~/.cursor/mcp.json`, `/mcpServers`; http `{url, headers: {Authorization}}`), `vscode` (`file`, project `.vscode/mcp.json`, `/servers`, `{type: "stdio", command, args}`; http `{type: "http", url, headers}`), `generic` (`print`). kn-cli and kn-shell read the file in place through symlinks (`monorepo/symlinks.txt`, spec ops/monorepo D6) and compile it in. Today: four clients hard-coded in `CLI/commands/mcp.ts`, and a Claude Code command in the UI. | yes | Rule 1: an operator adding a client is a data change, and the CLI and the shell describe one client the same way. Not tenant data: a tenant-editable template that holds a token is a path to exfiltrate it (C17). |
| C12 | **`kelta mcp install <client>` writes the entry.** It needs a profile (`--profile` or the default); an environment connection (`KN_BASE_URL`+`KN_API_TOKEN`) is refused `PROFILE_REQUIRED`, exit 2, since its token has no store to point at. A `--name` outside Terms' rule, which also refuses a leading `-` or `.`, is `INVALID_ARGUMENTS`, exit 2, before anything is read, written or run; so is an unknown client, listing the catalog's ids. The entry runs `{command}` = the absolute path of the running binary (symlinks resolved; a dev build that is not a compiled release writes `kelta`, and says so), `{args}` = `["mcp", "serve", "--profile", <profile>]`, and `{env}` = `KN_CONFIG_DIR` and `KN_CREDENTIAL_STORE` when they are set in install's environment, so the launched proxy finds the same profile and store (omitted when neither is set). It holds no token, no base URL and no other variable. **`file`:** the file is read (absent: created with its directories, `0700` directories and a `0600` file under `~`); a symbolic link, or a file that is not one JSON object (comments included), is `CLIENT_CONFIG_INVALID`, exit 1, nothing written, and the entry is printed for the person to merge; the servers object at `pointer` is created when missing; the entry `{name}` is added. An entry of that name that differs is replaced only after consent (spec p5/19 C19: a terminal question, or `--yes`; else `CONFIRMATION_REQUIRED`, exit 2, nothing written); an equal one is a no-op ("already installed"). Every other key keeps its value and order; the file is rewritten with two-space indentation through a temporary file in the same directory and a rename, keeping the file's mode (spec p5/19 C14's writer). **`command`:** `add` is run without a shell, with a 30 s deadline, and with the CLI's environment minus `KN_API_TOKEN` and `KN_BASE_URL` (spec p5/19 C15's child rule). The CLI cannot read the client's state, so a re-run is not compared: with `--yes` it runs `remove` first (its failure ignored), then `add`; without `--yes`, a failing `add` (the name exists) is `CLIENT_COMMAND_FAILED`, exit 1, with the program's stderr and a hint to pass `--yes`. A missing program is `CLIENT_NOT_FOUND`, exit 1, and the command prints the argv it would have run. **`print`**, and `--print` for any kind: nothing is written or run; the bare entry (JSON) or the argv is printed. A client with no path for this OS is `CLIENT_NOT_ON_THIS_OS`, exit 2. `--output json` prints `{client, name, written: <path> \| null, ran: <argv> \| null, changed}`. Today: printed only, never written (`SPEC/5-local-mcp.md` → Open). | yes | R7. The entry names a profile, so the credential stays in the CLI's store and refreshes there; a rotated session changes nothing in the client. |
| C13 | **It checks the endpoint first.** Before writing, `mcp install` sends one `initialize` through C7's target with the profile's session (`--no-check` skips it). `200` goes on; `404` is `MCP_NOT_INSTALLED`, exit 4 ("an administrator installs kn-mcp on this tenant"); `403` (no `KN_MCP__USE`, spec p5/14 C7) is the platform's error, exit 1; no session is `AUTH_REQUIRED`, exit 3. Nothing is written on a failure. | yes | An entry that can never connect fails later inside a client that shows little. |
| C14 | **No HTTP variant.** `mcp install` never writes kn-mcp's URL with a bearer token into a client's file. A client that needs the HTTP form gets it from the created-token dialog (C16), where the person holds a token made for it. Today: `--direct` printed the hosted config with a `<YOUR_PAT>` placeholder (`CLI/commands/mcp.ts:318-341`). | yes | Cut a feature an existing one covers. A CLI that minted a PAT into a third-party file would leave a 90-day credential outside every store. |

### `kelta sdk types`

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **The SDK's generator with the CLI's session.** `kelta sdk types [--out <file>] [--check]` runs `@kn/sdk/codegen`'s `schemasFromApi` with an `@kn/sdk` client whose requests go through kn-cli's `http/api.ts` `sendApi` (a small adapter in `src/http/sdk.ts`, so `Authorization` is still attached only in `src/http/`; spec p2/10 G11: the caller's readable collections, field security applied, so no hidden field is named) and `generateTypes` (G1–G10), then writes `--out` (default `kn-types.ts` in the working directory) through a temporary file and a rename. `--schemas <dir>` reads `schemasFromDir` instead and needs no session. `--check` writes nothing and exits 1 (`TYPES_STALE`) when the file differs from the generation, 0 when equal: a tenant application's CI fails on stale types (spec p2/10 → `kn-sdk-types`). A generation failure (G1's collision or name rule, G10's newer core schema) is `TYPES_GENERATION_FAILED`, exit 1, with the generator's messages as error objects. Text output: `wrote <n> collections to <file>` or `<file> is up to date`; `--output json`: `{file, collections: [{name, schemaHash}], changed}`. With no session and no `--schemas`, `AUTH_REQUIRED`, exit 3, before any request. There is no second generator, and no `--token` (spec p5/19 C5). Today: an OpenAPI document through an axios client (`CLI/commands/sdk.ts`). | yes | R8 and spec p2/10 → Handoffs ("no second generator"). The collection schemas are the one description (spec p2/10 K3). |

### The created-token dialog (kn-shell)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C16 | **"Use with an MCP client".** When `api-token-created-dialog` (spec p2/01 → Shell) shows a token the caller minted for themself, and the caller's `systemPermissions` (`GET /api/me/permissions`, which the shell already holds) has `KN_MCP__USE: true`, the dialog adds a section `api-token-use-with`: a client select (`api-token-use-with-client`, the catalog's clients with an `http` entry, first one selected, option values the catalog ids), the rendered snippet in a read-only code block (`api-token-snippet`), the file it belongs in (the catalog's project or user file, as text), and Copy (`copy-api-token-snippet`). The snippet is the client's `http` document (C11) with `{name}` = `kn-<slug>`, `{url}` = `<origin>/<slug>/modules/kn-mcp` (the shell's own base, spec p2/10 `apiUrl`'s origin and slug) and `{authorization}` = `Bearer <minted token>`, rendered by `useWith.ts` as JSON (`JSON.stringify` of the built value, two-space indentation). Below it, one line: "Or, with the CLI: `kelta mcp install <client>`" (C12, no token). A caller without `KN_MCP__USE` sees the dialog as spec p2/01 has it. The admin's `user-api-tokens-dialog` shows no snippet: that token is handed to its user. | yes | R9, with the one endpoint (README design call 8) and the clients as data. The reference's command line put the PAT in shell history (spec p5/19 C5's reason); a file snippet does not. |
| C17 | **The snippet holds the token only where the token already is.** The snippet lives in the dialog's component state with the token (spec p2/01: no web storage, no query or mutation cache entry, no log), and closing the dialog discards both. The templates are platform data compiled into the shell bundle (C11), never tenant settings, so no tenant admin can shape a snippet that carries a user's token elsewhere; the schema forces the URL to be `{url}`, which is always the shell's own origin. The section says that the client stores the token in its configuration. | yes | A copyable command with a credential is a credential; it gets the token's own rules, and its template gets a security-path owner. |

### Errors

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C18 | **New codes** in kn-cli `errors.ts`, with their exits: `PROFILE_REQUIRED` (2), `CLIENT_CONFIG_INVALID` (1), `CLIENT_NOT_FOUND` (1), `CLIENT_COMMAND_FAILED` (1), `CLIENT_NOT_ON_THIS_OS` (2), `MCP_NOT_INSTALLED` (4), `MCP_TIMEOUT` (1, only inside a proxy answer); `TOKEN_INVALID`, `SESSION_ENDED` and `AUTH_REQUIRED` are spec p5/19's, `TYPES_STALE` (1), `TYPES_GENERATION_FAILED` (1). No new exit code. | yes | Spec p5/19 R12's codes stay the contract. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `--toolset user\|admin\|all` and two endpoints per tenant | One endpoint; tools follow the caller (README design call 8, spec p5/14 → Not ported). | `CLI/commands/mcp.ts:96`, `CLI/mcp/remote.ts` |
| `--source auto\|remote\|local` and the `cli_*` local tools, `--enable-api-tool` | C6: kn-mcp is the one tool catalog; an agent with a shell runs the CLI, and `kelta manifest` describes it. | `CLI/mcp/localTools.ts`; `SPEC/5-local-mcp.md` §1 |
| `--mcp-url` and `deriveMcpUrl` | C7: the endpoint is fixed by the base URL. | `CLI/mcp/remote.ts` |
| `--tenant <slug>` and `--token-env <var>` on `mcp serve`/`install` | A profile is one tenant (spec p5/19 C7); another tenant is another profile, or `KN_BASE_URL`+`KN_API_TOKEN` in the client's environment for `serve`. | `CLI/commands/mcp.ts:114-160` |
| `mcp install --direct` | C14. | `CLI/commands/mcp.ts:318-341` |
| Per-command `inputSchema` (zod → JSON Schema) in the manifest | C1. | `CLI/registry/inputSchema.ts` |
| Authoring doc topics in `kelta docs` | C4: kn-mcp's doc resources and slice 15. | `CLI/docsgen/authoringDocs.ts` |
| `sdk types` from `GET /api/docs/openapi.json` | C15: collection schemas are the source (spec p2/10). | `CLI/commands/sdk.ts:392` |
| `--no-color` / `KELTA_NO_COLOR` | The CLI prints no color (reference `agentGuide.ts` says the same); a flag would do nothing. | `SPEC/4-ai-ergonomics.md` → Open |
| The "/mcp/user" and "/mcp/admin" pair in the dialog | One endpoint. | `UI/pages/ApiTokensPage/ApiTokensPage.tsx:291-292` |

## 5. Open questions

Decided as recommended (Craig, 2026-11-19: "continue the plan and approve everything for me").

- **Q1. Which MCP clients does the first catalog list?** *Recommendation:* Claude Code, Claude
  Desktop, Cursor and VS Code (C11), plus `generic` (print only). These are today's three and the
  most used editor that has its own MCP file. Adding one later is a data change to
  `cli/mcp-clients.json` with its schema, no code. **Decided:** as recommended.

Design calls this spec makes, open to review:

- **D1. `mcp serve` is a proxy, not an MCP server.** No SDK, no local tools, no state beyond the
  negotiated version (C6). kn-mcp's stateless transport (spec p5/14 C8) makes a per-message
  forwarder exact.
- **D2. `mcp install` writes a profile reference, never a token** (C12, C14). The HTTP form with a
  token is offered only where a token was minted for it (C16).
- **D3. The manifest is static and offline** (C1, C3): the same for every tenant and caller, so an
  agent can read it before sign-in, and a test can snapshot it.

## 6. Test map

### Black-box (`acceptance/platform-modules/tests/cli-agent.spec.ts`, `forSlice('p5/22')`)

The cases run the binary the stack serves (spec p5/19 §6), each in its own config directory with the
file store and its own `HOME` (a temporary directory, so no case touches a real client's
configuration). The MCP cases need kn-mcp installed on tenant A (`support/mcp.ts`
`ensureInstalled`). A session case signs tenant A's admin in through the browser (`login`); the
others connect with `KN_BASE_URL` and `KN_API_TOKEN` (`API_TOKEN`). Every token is registered with
the run's secret inventory.

| Rule | Case |
|---|---|
| R1, C1 | `manifest describes every command offline, with the binary's version and the exit codes` |
| R1, C1 | `manifest --group keeps one group; an unknown group exits 2` |
| R2, C2 | `every command has an example, and every example names a command of the manifest` |
| C3 | `config and records describe their verbs, and the manifest is the same for two tenants` |
| R3, C4 | `docs lists its topics and prints the agent guide; an unknown topic exits 2` |
| R5, R6, C6, C8 | `mcp serve proxies initialize, tools/list and tools/call to kn-mcp` |
| C8 | `mcp serve writes nothing for a notification and only JSON-RPC lines on stdout` |
| C8 | `mcp serve answers a line that is not JSON with -32700 and keeps serving` |
| C6 | `mcp serve with no session exits 3 before reading stdin` |
| C8, C10 | `mcp serve with a revoked token answers each request with a JSON-RPC error and never prints the token` |
| C10 | `mcp serve on a browser sign-in reaches kn-mcp as the signed-in user` |
| R7, C12 | `mcp install cursor writes a stdio entry with no secret and keeps the file's other servers` |
| C12 | `the installed entry's command serves MCP` |
| C12 | `mcp install over a changed entry of the same name needs --yes; an equal one changes nothing` |
| C12 | `mcp install on a file that is not one JSON object changes nothing and exits 1` |
| C12 | `mcp install with an environment connection exits 2 and writes nothing` |
| C12 | `mcp install --print and generic write nothing` |
| C11, C12 | `mcp install claude-code runs the client's own command without a shell` |
| R8, C15 | `sdk types writes the tenant's types, and --check finds them stale after a field is added` |
| C15 | `sdk types without a session exits 3; --schemas needs none` |

### Black-box, browser (`acceptance/platform-modules/tests/token-snippet.spec.ts`, `forSlice('p5/22')`)

| Rule | Case |
|---|---|
| R9, C16 | `the created-token dialog shows a use-with snippet with the endpoint and the token` |
| C16, C17 | `the snippet's URL and header reach kn-mcp, and closing the dialog leaves the token in no storage` |

### Internal (kn-cli unit tests)

| Rule | Test |
|---|---|
| C1 | `commands/manifest.test.ts › the document matches command-manifest.v1`, `› one entry per definition in COMMANDS order`, `› no request and no config read`, `› no passive check after manifest, docs or mcp serve`, `› --group`, `› json whatever --output` |
| C2 | `commands/manifest.test.ts › every definition has an example`, `› every example parses to its own command`, `› an example that would ask carries --yes` |
| C3 | `commands/manifest.test.ts › passthrough verbs are listed` |
| C4, C5 | `commands/docs.test.ts › list and one topic`, `› unknown topic`, `› commands.md equals the generation`, `› every kelta line in the docs parses` |
| C6, C8 | `commands/mcp/serve.test.ts › forwards each line and writes each answer on one line`, `› ids and bodies unchanged`, `› 202 writes nothing`, `› json and event-stream answers`, `› keep-alive comments ignored`, `› status to JSON-RPC error`, `› kn-mcp's JSON-RPC 400 passes through`, `› -32700 for bad JSON, -32600 for a non-object and an oversize line (bounded buffer)`, `› a null-id JSON-RPC error gets the request's id`, `› stdout holds only JSON-RPC lines`, `› EOF waits for in-flight then exits 0`, `› SIGTERM exits 0` |
| C7 | `http/module.test.ts › the URL is <origin>/<slug>/modules/kn-mcp only`, `› no redirect`, `› 401 refreshes once`, `› only the three headers`, `› --verbose redacts and prints no body` |
| C7 (2026-07-28) | `http/module.test.ts › the MCP 2026-07-28 routing headers, when given`, `› mcpNameHeader: plain ASCII as is, anything else in the base64 sentinel form`; `commands/mcp/serve.test.ts › a 2026 request without initialize carries its version, Mcp-Method and Mcp-Name`, `› a 2025 session is unchanged: no routing headers, the negotiated version`, `› a message's own _meta version wins over the negotiated one`, `› a JSON -32022 reaches the client as the JSON-RPC error, with its id`, and the `mcpHeaders` cases |
| C9 | `commands/mcp/serve.test.ts › the first message is alone`, `› MCP-Protocol-Version after initialize`, `› at most --max-in-flight`, `› answers never interleave`, `› deadline answers MCP_TIMEOUT`, `› notifications and ping bypass the cap`, `› a cancel aborts locally and writes no answer` |
| C10 | `commands/mcp/serve.test.ts › a refresh under the lock while another command refreshes`, `› SESSION_ENDED, then AUTH_REQUIRED, then a new sign-in is used without a restart`; `credentials/leaks.test.ts › mcp serve` |
| C11 | `commands/mcp/catalog.test.ts › the catalog matches mcp-clients.v1`, `› placeholders are JSON values or whole argv elements`, `› an unknown placeholder, a placeholder inside text, a literal URL and an http entry without {url} or {authorization} are refused by the schema` |
| C12 | `commands/mcp/install.test.ts › absolute path of the binary`, `› dev build writes kelta`, `› PROFILE_REQUIRED`, `› creates 0700/0600 under ~`, `› CLIENT_CONFIG_INVALID on comments`, `› keeps keys and order`, `› temp file and rename, mode kept, no symlink followed`, `› consent for a changed entry`, `› equal entry is a no-op`, `› command clients run without a shell, 30 s deadline, no KN_API_TOKEN in their environment`, `› --yes runs remove then add`, `› a leading - in --name is refused`, `› a symlinked file is refused and the entry printed`, `› env holds only KN_CONFIG_DIR and KN_CREDENTIAL_STORE`, `› CLIENT_NOT_FOUND prints the argv`, `› CLIENT_NOT_ON_THIS_OS`, `› --print` |
| C13 | `commands/mcp/install.test.ts › 404 is MCP_NOT_INSTALLED and writes nothing`, `› --no-check sends nothing` |
| C15 | `commands/sdk.test.ts › schemasFromApi through the session`; `http/sdk.test.ts › requests go through sendApi only`, `› --check exit codes`, `› TYPES_GENERATION_FAILED carries the messages`, `› --schemas needs no session`, `› temp file and rename` |
| C18 | `errors.test.ts › the new codes and exits` |

### Internal (kn-shell unit tests)

| Rule | Test |
|---|---|
| C16 | `account/useWith.test.ts › renders each catalog client's http template`, `› JSON values are escaped`, `› the document holds the entry at the pointer`, `› url is the shell's origin and slug`; `account/apiTokens.test.tsx › the section shows only with KN_MCP__USE`, `› no snippet in the admin's user dialog` |
| C17 | `account/apiTokens.test.tsx › closing the dialog discards the snippet`, `› no storage, cache or log holds the token` |

## 7. Contracts touched

- kn-protocol `schemas/cli/command-manifest.v1.schema.json` (new): C1's document; additive within v1.
- kn-protocol `schemas/cli/mcp-clients.v1.schema.json` (new) and `cli/mcp-clients.json` (new, data):
  C11's catalog. Symlinked into kn-cli and kn-shell (`monorepo/symlinks.txt`).
- No OpenAPI change: the commands call `GET /api/collection-definitions`, kn-mcp's endpoint
  (`openapi/modules/kn-mcp.yaml`) and `GET /api/me/permissions`, which exist.

## 8. Docs to update

- `.github/security-paths.yaml` (code PR): the paths in the status block; `scripts/codeowners.py`
  regenerates CODEOWNERS.
- kn-cli `CLAUDE.md`: the map (`src/commands/mcp/`, `manifest.ts`, `docs.ts`, `sdk.ts`, `docs/`,
  `scripts/gen-docs.ts`), the security paths, the `examples` rule of `CommandDefinition`.
- kn-cli `README.md`: the new commands, the error codes, a link to `docs/commands.md`.
- kn-shell `CLAUDE.md`: `account/useWith.ts` and the catalog symlink.
- `kn-mcp/CLAUDE.md` → connecting a client: `kelta mcp install` and the dialog.
- `acceptance/platform-modules/README.md`: the file table, the inventory table, the `HOME` note.
- Inventory row `cli.agent-ergonomics`: `built:` note when built.
- This status line; `specs/p5/README.md` row 22.

## 9. Reviewer bot

Review of `9468f7d0` (kelta-io/kn-dev#672, comment 7001867213): 5 major, 11 minor, no blocker.
Each finding was checked against the file it cites; all 16 are accepted.

| Finding | Disposition | Where |
|---|---|---|
| 1 (major) the catalog broke its own placeholder rule; the URL was not forced | Accepted. `{entry}` and `{authorization}` are placeholders; placeholders are whole values only; the schema refuses a literal URL and an `http` entry without `{url}` and `{authorization}` | C11, C16, C17, §6 C11 |
| 2 (major) the Claude Code http snippet put a PAT on a command line | Accepted. `http` templates are JSON documents only; Claude Code's is its `.mcp.json` form | C11, C16 |
| 3 (major) the catalog's schema and symlinks were not security paths | Accepted | status block |
| 4 (major) an entry with no environment loses a non-default config dir or store | Accepted. `{env}` holds `KN_CONFIG_DIR` and `KN_CREDENTIAL_STORE` when set, nothing else; the cases assert it | C12, `cli-agent.spec.ts` |
| 5 (major) `-32700` for an array or scalar; ids of local and passed-through errors | Accepted. `-32700` bad JSON, `-32600` a non-object or an oversize line (bounded buffer), all `id: null`; a passed-through `null` id gets the request's id | C8, `cli-agent.spec.ts`, §6 C8 |
| 6 (minor) no `ApiSession` in kn-cli; `Authorization` outside `src/http/` | Accepted. `src/http/sdk.ts` adapts `@kn/sdk` to `sendApi` | C15, status block |
| 7 (minor) `UNAUTHORIZED` does not exist | Accepted. `TOKEN_INVALID` | C8, C18 |
| 8 (minor) the `SESSION_ENDED` latch contradicted `session.ts` | Accepted. `SESSION_ENDED` once, then `AUTH_REQUIRED`; a new sign-in is used without a restart | C10, §6 C10 |
| 9 (minor) `ping` and cancels waited behind the cap; a forwarded cancel does nothing | Accepted. Notifications and `ping` bypass the cap; a cancel aborts locally and writes no answer | C9, §6 C9 |
| 10 (minor) the case required `--yes` on `kelta api GET` | Accepted. The rule is "an example that would ask"; checked by a unit test, removed from the case | C2, `cli-agent.spec.ts` |
| 11 (minor) the record tools are absent without a user collection | Accepted. The case makes a scratch collection | `cli-agent.spec.ts` |
| 12 (minor) the snippet's wrapping was undefined | Accepted. `http` is `{pointer, entry}`, rendered as the whole document | C11, C16 |
| 13 (minor) the passive check ran after `manifest` and `docs` | Accepted. Skipped after `manifest`, `docs` and `mcp serve` | C1, §6 C1 |
| 14 (minor) `claude` inherited `KN_API_TOKEN`; option injection by name; re-runs | Accepted. The child's environment drops `KN_API_TOKEN` and `KN_BASE_URL`; a name cannot start with `-` or `.`; `--yes` runs `remove` then `add` | C12, §6 C12 |
| 15 (minor) `generic` fit neither kind | Accepted. A `print` kind | C11 |
| 16 (minor) a symlinked client file | Accepted. Refused `CLIENT_CONFIG_INVALID`, the entry printed | C12 |

## 10. Departures and answers found while building

Questions the spec left open, answered in the code PR (CLAUDE.md → Operating procedure, step 3).

- **"Compiled" is `build.commit !== 'unknown'`** (C12). A dev run (`bun src/main.ts`, Vitest) has
  no `--define`d commit, so its entry runs `kelta` from `PATH` and says so on stderr; every built
  binary, the stack's `0.0.0-dev+<commit>` included, writes the real path of `process.execPath`.
- **The `http` template has a `file` member** (C11, C16): the file the snippet belongs in, shown
  as text in the dialog. `{pointer, entry}` alone did not say where to paste it. The schema
  requires it (a `.json` path, `~/`-relative or project-relative, no `..`).
- **The `command` kind carries an `entry` template** (C11): the stdio entry `{entry}` becomes (one
  JSON string argument), so every kind renders its entry the same way.
- **`prefixItems` is not in the schema** (C11): ajv's strict mode refuses a one-item tuple with
  open `items`. "The program is a literal" is checked by `cli-contract.test.mjs` and
  `catalog.test.ts` instead.
- **`asks(args, options)` on `CommandDefinition`** (C2): whether one line would ask for consent,
  since `dangerous` is per command and `api`, `config`, `records`, `tokens create --user`,
  `tenants update --status` and `update` ask only for some lines. Default: `dangerous`. The
  manifest test requires `--yes` exactly on the examples that would ask.
- **The docs are text imports** (C4): Bun compiles `import … with { type: 'text' }`; Vitest reads
  `.md` through a small plugin in `vitest.config.ts`, and `src/text.d.ts` types them.
- **ajv is a devDependency of kn-cli** (C1's schema test), at the version the lockfile already
  held for kn-protocol.
- **`--print` in `--output json` mode** (C12) prints `{client, name, written: null, ran: null,
  changed: false, printed}`, where `printed` is the entry or the argv; text mode prints the entry
  (or the argv) alone.
- **An error the proxy raises before or instead of a request** (a lost answer, `MCP_TIMEOUT`,
  `SESSION_ENDED`, `AUTH_REQUIRED`) has `data: {status: null, errors: [<the CLI error object>]}`
  (C8, C10); an HTTP refusal has the answer's status.
- **`CLIENT_CONFIG_INVALID` carries the entry in its `detail`** (C12), so the person can paste it
  by hand; there is no other channel on a failure.
- **The kn-shell descriptor `shell.api-tokens` is 1.1.0**, for its new parts `api-token-use-with`,
  `api-token-use-with-client`, `api-token-snippet` and `copy-api-token-snippet` (spec p2/09 S1).

