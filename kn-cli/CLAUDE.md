# kn-cli — agent guide

Shared rules: the root [`CLAUDE.md`](../CLAUDE.md) of kn-dev, the monorepo this directory lives
in (spec ops/monorepo). Read it first: git, CI and releases are there. This file adds what is
specific to `kn-cli/`. Spec: kn-dev
`specs/p5/19-kn-cli-foundation.md` (sign-in, profiles, the token store, `api`, the binaries and
the image), `specs/p5/20-cli-config-commands.md` (`kelta config`),
`specs/p5/21-cli-records-flows-admin.md` (records, flow runs, users, tokens, quotas, tenants,
audit), `specs/p5/22-cli-agent-ergonomics.md` (`manifest`, `docs`, `mcp serve`, `mcp install`,
`sdk types`) and `specs/p5/15-mcp-config-tools.md` C14 and `specs/p8/06-mcp-admin-read-plan.md` R13 (`kelta approve`) and `specs/p6/03-sandboxes.md` (`kelta sandbox`) and `specs/p11/07-everywhere.md` R21 (`kelta reports`) and `specs/p9/13-provider-console.md` R22, R23 (`kelta auth switch`, `login --select-account`). The user-facing guide
is [`README.md`](README.md).

**Security paths** (rule 10; the list is kn-dev's `.github/security-paths.yaml`): `src/auth/**` (sign-in, refresh, sign-out),
`src/credentials/**` (the token store), `src/update/**` (self-update), `src/http/**` (the one
HTTP client: no redirect, timeouts, redaction), `src/commands/api.ts` (it sends the session's
token where a person asks), the commands that print a credential (`src/commands/tokens.ts`,
`src/commands/users/`, `src/commands/tenants.ts`: kn-dev spec p5/21 C28, C23, C31), `src/commands/mcp/**` (the stdio
proxy that sends the session to kn-mcp, the client-config writer and the catalog symlink; kn-dev
spec p5/22), `docker/entrypoint.sh`, `nginx.conf`, `install.sh`, `Dockerfile`,
`scripts/` (the binaries' build), `package.json` and the root `pnpm-lock.yaml`. A PR touching
one names it in its body, needs Craig's review and never gets auto-merge. Adding or bumping a dependency touches a manifest: its own small PR.

## Map

| Path | Owns |
|---|---|
| `src/main.ts` | The binary's entry: Node's machine APIs (`platform/node.ts`), Bun's keychain (`platform/bun.ts`), `buildInfo`, `runCli` |
| `src/cli.ts` | The program: the global options (`--profile`, `--output`, `--verbose`, `--version`), one commander command per `CommandDefinition`, error rendering, the passive update check after a command |
| `src/command.ts` | `CommandDefinition` (group, name, arguments, options, `dangerous`, `requiresSession`, `passthrough`, `examples` (required: `kelta …` lines with `<placeholders>`, `--yes` exactly where `asks` says the line would ask), `asks`, `verbs` for a passthrough command, `run`), `Context` (with `commands`, for `manifest`), `GLOBAL_OPTIONS`, `render`, `confirm` (`CONFIRMATION_REQUIRED` with no terminal and no `--yes`) |
| `src/commands/` | `auth.ts` (`login` (`--select-account`), `logout`, `status`, `switch`: with no argument `GET /api/me` and `GET /api/me/org-assignments?include=orgNode,profile`, printed in the served order with `*` on `/api/me`'s `orgAssignment`, never kept; with an id, `auth/switch.ts`), `profile.ts` (`list`, `show`, `use`, `rename`, `remove`), `api.ts`, `version.ts`, `update.ts` |
| `src/commands/manifest.ts`, `docs.ts`, `describe.ts`, `reference.ts` | `kelta manifest` (kn-protocol `schemas/cli/command-manifest.v1.schema.json`, from the definitions, offline), `kelta docs` (`docs/*.md` as text imports), a commander command's static arguments and options (the passthrough verbs), and `docs/commands.md`'s renderer |
| `src/commands/mcp/` | `serve.ts` (the stdio proxy: bounded lines, the first message alone, `--max-in-flight`, deadlines, cancels, answers to JSON-RPC lines; `mcpHeaders`: a 2026-07-28 message's `_meta` version, `Mcp-Method` and `Mcp-Name`, a 2025 message's negotiated version), `install.ts` (a client's entry, `--admin` for the admin address beside the first (kn-dev spec p8/41 R29): the endpoint check, a JSON file through a temp file and a rename, or the client's command with no shell), `catalog.ts` and `mcp-clients.json` (a symlink to kn-protocol `cli/mcp-clients.json`), `protocol.ts` |
| `src/commands/sdk.ts` | `kelta sdk types` (`@kn/sdk/codegen` through `http/sdk.ts`) |
| `src/commands/approve.ts` | `kelta approve --digest <digest> -f <file>` (kn-dev spec p5/15 C14): plans the file's plan request, prints it, refuses another digest (`PLAN_CHANGED`), asks, then `POST /api/admin/config/approvals` with the request and `planDigest`; prints the expiry |
| `src/commands/approvePlan.ts`, `operationPlan.ts`, `agent-tools.json` | `kelta approve <plan-id>`, `--reject`, `--list` (kn-dev spec p8/06 R13): a session profile only (`PLAN_NEEDS_SESSION`, exit 1), a terminal on stdin and stdout and no `--yes` (`CONFIRMATION_REQUIRED`); the plan read, the request built from `agent-tools.json` (a symlink to kn-protocol `generated/agent-tools.json`, compiled in: server `/{tenantSlug}` through `http/api.ts`, `{issuer}` through `http/issuer.ts`'s `sendIssuerPath`; plan-tier operations and `createRecord`/`patchRecord`/`deleteRecord` with `collection`, else `PLAN_UNKNOWN_OPERATION`), its request digest (`requestDigest`, as kn-sdk-rust `kn_service::operation_plan`) checked (`PLAN_CHANGED`); prints the request, each `x-kn-ref` id's record and the note as the agent's text; a config or module basis planned again, a sandbox refresh planned and its digest put in; the id's first 8 characters typed (`io.readLine`, `NOT_CONFIRMED`); sent with `Kn-Operation-Plan` |
| `docs/` | `agent.md`, `mcp.md` and the generated `commands.md` (`pnpm run gen:docs`, `scripts/gen-docs.ts`; `docs.test.ts` fails when it is stale), compiled into the binary |
| `src/commands/config/` | `kelta config` (kn-dev spec p5/20), a `passthrough` definition: `dispatch.ts` (the types read on every run, a commander command per verb), `types.ts`, `flags.ts` (flags generated from a type's schema), `items.ts` (every page, `links.next` kept under the tenant's API), `list.ts`, `get.ts` (`get`, `schema`), `apply.ts` (files, flag edits, `ITEM_CHANGED`, `KEY_MISMATCH`), `delete.ts`, `plan.ts` (plan, show, consent, apply through the items form; `DESTRUCTIVE_NEEDS_SESSION`'s `kelta approve` hint), `output.ts`, `canonical.ts`, `seed.ts` (`kelta config seed pull <collection>`, kn-dev spec p10/11 R8: read-only; the published rows of `field-definition-sets` and their items as `seed/<collection>/<key>.json`, never overwriting a file; seed keys are `[a-z0-9_-]`, an upper-case letter written `_x` and `_` written `__`) |
| `src/commands/records/` | `kelta records` (kn-dev spec p5/21 C9–C14), a `passthrough` definition: `index.ts` (a commander command per verb, the text columns), `definition.ts` (one definition read per run, nearest names), `coerce.ts` (`--set` by field type, attributes and relationships, secret fields), `filter.ts`, `help.ts` (fields in `create`/`update --help`, never a refresh) |
| `src/commands/flowRuns/` | `kelta flow-runs` (C15–C19): `index.ts` (start, list, get, cancel, retry), `input.ts` (typed by `inputSchema`), `wait.ts` (`--wait`'s backoff, timeout and interrupt) |
| `src/commands/reports/` | `kelta reports` (kn-dev spec p11/07 R21): `index.ts` (`list`, `run`), `export.ts` (ask for a file, wait, stream it), `check.ts`, `resolve.ts` (which report a name is), `params.ts` (`--param` by the report's `page.parameters`), `tables.ts` (`report-result.v1` as text, what a data set says about itself on stderr) |
| `src/commands/users/`, `tokens.ts`, `quotas.ts`, `tenants.ts`, `audit.ts` | The admin commands (C20–C32); `users/` calls the issuer through `http/issuer.ts` |
| `src/commands/sandbox.ts` | `kelta sandbox` (`list`, `show`, `create`, `refresh`, `archive`) (kn-dev spec p6/03 → The setup page and the CLI): a sandbox found by name in the list, `create --wait` (`SANDBOX_FAILED`, `WAIT_TIMEOUT`), `refresh` (plan through `refresh-plans`, printed with `config/output.ts` plus `rebound` and the exclusions, applied with the digest only after consent; `409 PLAN_STALE` plans again, prints it, `REFRESH_PLAN_STALE`), `archive` |
| `src/commands/shared/` | What every p5/21 command shares: `lists.ts` (C5–C7: `--all` along `links.next` kept under the tenant's API, `--max`, `--size`, the table), `request.ts` (one JSON:API call), `segments.ts` (C8), `refs.ts` (a tenant or user argument), `session.ts` (C4: a PAT cannot issue credentials), `input.ts`, `files.ts` (a new `0600` file; `writeWholeFile`: a temp file renamed when whole, kn-dev spec p11/07 R21) |
| `src/errors.ts` | The exit codes, every `CliError` code with its exit, `ApiFailure`, the JSON:API error rendering on stderr |
| `src/build.ts` | The build's identity (`--define KN_CLI_VERSION/COMMIT/TARGET`), the targets, `releaseVersion` (C28) |
| `src/runtime.ts` | The ports every module takes: env, io (with `stdinChunks` and `readLine`), fetch, keychain, process (with `onInterrupt`, `onStop`, `cwd` and `run`: a child with no shell and a deadline), clock, random. Tests pass fakes (`src/testing/`) |
| `src/config/` | `baseUrl.ts` (`<origin>/<slug>` through `@kn/sdk`'s `parseBaseUrl`), `paths.ts` (the config directory), `store.ts` (`config.json`: profiles, no secret), `resolve.ts` (the active profile: `--profile` > `KN_PROFILE` > `KN_BASE_URL`+`KN_API_TOKEN` > default) |
| `src/credentials/` | `stores.ts` (keychain or file, `auto`'s choice), `safeFs.ts` (0600/0700, owner, no symlink, exclusive temp + rename), `record.ts` (the secret record), `lock.ts` (the per-profile refresh lock, stale takeover) |
| `src/auth/` | `issuer.ts` (`/cli/config.json`, discovery), `pkce.ts`, `loopback.ts` (the callback listener), `browser.ts`, `oauth.ts` (code exchange, refresh, revocation), `session.ts` (`Connection`: refresh before expiry and after a 401, C17's failure path in `storeRefreshed`), `login.ts` (`--select-account` sends `prompt=select_account`), `switch.ts` (kn-dev spec p9/13 R22, R23: under the profile's lock, the stored refresh token with `org_assignment`, the user's id checked only as a UUID; `invalid_target` is `ASSIGNMENT_NOT_LIVE`, `insufficient_user_authentication` or no refresh token `STEP_UP_REQUIRED`, both exit 2 with nothing changed; `invalid_grant` deletes the record, `SESSION_ENDED`), `withToken.ts`, `logout.ts` |
| `src/http/` | `fetch.ts` (`redirect: 'manual'`, a timeout on every call; `download` hands a `2xx` body over as it arrives), `api.ts` (JSON:API requests through the session; `downloadApi`), `verbose.ts` (`--verbose` with the token redacted), `module.ts` (`sendModule`: kn-mcp's two fixed endpoints, user and admin (kn-dev spec p8/41 R29), and the MCP headers, `mcpNameHeader`'s base64 sentinel form, kn-dev spec p5/22 C7), `sdk.ts` (`@kn/sdk`'s `ApiClient` over `sendApi`, reads only), `issuer.ts` (kn-identity's `user-invitations`, `admin-password-resets` and `claim-links` on the recorded issuer, or the discovered one for an environment connection; kn-dev spec p5/21 C3) |
| `src/update/` | `manifest.ts` (the served manifest, its path rule), `selfUpdate.ts` (download, digest, `.new` + rename), `passive.ts` (once a day per origin, 750 ms, silent on failure) |
| `src/profiles/binding.ts` | Which profile a sign-in writes (`PROFILE_TENANT_MISMATCH`) |
| `src/testing/` | `fakes.ts` (`fakeRuntime`, `FakePlatform`: config, discovery, token with rotation and reuse detection, revocation, `/api/me`, PATs), `seed.ts` (`browserLogin` through the real loopback listener), `config.ts` (`FakeConfig`, the config routes on `FakePlatform.extra`, approvals included; `configWorld`), `world.ts` (`FakeWorld`: the routes of the p5/21 commands, `world`, `envWorld`), `reports.ts` (`installReports`, `reportsWorld`: the report routes), `sdk.ts` (`sdkWorld`: `/api/collection-definitions` for `sdk types`), `argv.ts` (`parseLine`: an example parsed by the real program, nothing run); not in coverage |
| `scripts/binaries.ts` | `bun build --compile` per target with the version, commit and target defined; writes `manifest.json`, `SHA256SUMS` and `releases/<version>/kelta-<target>` |
| `scripts/smoke.sh` | The binary smoke: `version`, `auth status` with no profile, `api` with no session |
| `scripts/check-darwin-signature.sh` | darwin-arm64's ad-hoc signature: the code directory's flags hold `ADHOC` and its page digests equal those `rcodesign compute-code-hashes` computes (`rcodesign verify` checks only CMS signatures and refuses an ad-hoc one) |
| `install.sh` | The installer the image serves (C24); `install.test.sh` checks it against a local server |
| `docker/entrypoint.sh` | Validates `KELTA_AUTH_ISSUER_URI` and `KN_CLI_CLIENT_ID` (kn-shell's checks), writes `/tmp/kn-cli/config.json`, starts nginx; `docker/entrypoint.test.sh` checks it |
| `nginx.conf` | `/cli/manifest.json`, `config.json`, `SHA256SUMS`, `install.sh` (`no-cache`), `/cli/releases/**` (`immutable`, `application/octet-stream`, never compressed); GET and HEAD only; nothing else |
| `Dockerfile` | Build every target on Node + the pinned Bun, serve on unprivileged nginx, both pinned by digest; the last step checks, as the runtime user, every file, the digests and the entrypoint |

The edge serves `/cli/**` on the Kelta origin (route `cli.files`, upstream `kn-cli` =
`KN_CLI_URL`, header profile `static`). This image sets no security header.

## Idioms

- **Ports, not globals.** A module reads the environment, the clock, the network and the
  keychain only through `Runtime`. A test builds `fakeRuntime()` with a `FakePlatform` handler
  and drives the program with `cli(rt, argv)`; the loopback listener and the file store are real.
- **Every failure is a `CliError` code** from `errors.ts` with its exit code. A new code is added
  there with its exit and a line in the README's table if it is a new exit.
- **No redirect, a timeout everywhere.** Every request goes through `http/fetch.ts`.
- **Secrets never reach output.** `--verbose` redacts `Authorization` and hides cookies and the
  issuer's bodies; `credentials/leaks.test.ts` checks every output and the config file.
- **The store is decided at sign-in** and recorded on the profile; a profile never moves stores
  silently.

## Build and test

Node 24, pnpm 10 and Bun (`.bun-version`) are pinned at the kn-dev root. There is one pnpm
workspace and one `pnpm-lock.yaml`, at the root: install there. The `pnpm run` lines run in
`kn-cli/`, or from the root as `pnpm --filter kn-cli run <script>`.

| Command | Does |
|---|---|
| `pnpm install --frozen-lockfile` (at the root) | Installs, including the pinned Bun (`bun` devDependency = the root `.bun-version`) |
| `pnpm run test` | Vitest with coverage on Node, then `docker/entrypoint.test.sh` and `install.test.sh` |
| `pnpm run typecheck`, `pnpm run lint` | `tsc`, Biome |
| `pnpm run build` | This machine's binary in `dist/host/` and the smoke |
| `pnpm run binaries` | Every target in `dist/cli/` (the image's layout) |
| `docker build -f kn-cli/Dockerfile -t kn-cli .` (at the root) | The image: the root is the context, `Dockerfile.dockerignore` admits its inputs (spec ops/monorepo D10) |

CI is kn-dev's one `.github/workflows/ci.yml` (spec ops/monorepo D7): the `TypeScript` job (Biome,
typecheck, tests, build, audit on a lock change) and the `CLI binaries` job (C21): the three
targets, the smoke on `linux-x64` and on `linux-arm64` under QEMU (it registers QEMU on the node
when the node has none), and darwin-arm64's signature. On a push to main its `Images` job pushes
the image as `ghcr.io/kelta-io/kn-cli:<commit>`.

kn-cli has no versioned tags or releases of its own; `main-binaries.yml` keeps the rolling
prerelease `kn-cli/main` of the image's binaries (root `.claude/docs/ci.md` → Main binaries). The
platform release (kn-dev `release.yml`) pins the
image by digest in `distribution.yaml`, with the binaries' files. The image's build runs
`binaries.ts --release`, so every image is a release build: its version is the commit's own,
`0.<YYYYMMDD>.<HHMMSS>` of the committer time in UTC (`releaseVersion`, C28). Any other build
(`pnpm run binaries`, `pnpm run build`, CI's `CLI binaries` job) is `0.0.0-dev+<commit>`, and
`kelta update` refuses to replace it.

## Run against a local stack

The kn-dev Phase 5 stack runs this image as `kn-cli` (`KN_CLI_IMAGE`, edge `KN_CLI_URL`). Build
the image, then point the CLI at a tenant:

```bash
pnpm run build
dist/host/releases/*/kelta-linux-x64 auth login --base-url http://localhost:8080/<slug>
```

kn-dev's `acceptance/platform-modules` suite (`cli.spec.ts`) drives the served binary against the
stack.
