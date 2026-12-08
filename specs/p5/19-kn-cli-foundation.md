# P5.19 — kn-cli foundation: sign-in, profiles, the token store, `api`, binaries and self-update

> **Status:** ✅ Built (2026-11-15: kelta-io/kn-cli#1, kelta-io/kn-sdk-rust#92, kelta-io/kn-core#267, kelta-io/kn-dev#593). 🟡 Spec reviewed (Craig, 2026-11-14: "i will accept your recommendations"; drafted
> 2026-11-14). Q1 is decided as recommended (§5). Security review: the CLI's token store. The reviewer bot reviewed this spec before Craig;
> its 21 findings and their answers are in §9. **Amended 2026-11-19** (Phase 5 gate diagnostic run
> 44630620541: the pinned image served `0.0.0-dev+<commit>`, which `kelta update` refuses): kn-cli
> has no `v*` tags in the monorepo, so C22 and C28 now make every image a release build whose
> version is its commit's committer time, `0.<YYYYMMDD>.<HHMMSS>`; C26 is unchanged.
> **Security paths it plans** (CLAUDE.md rule 10, added by the first code PR, §8):
>
> - kn-cli `src/auth/**` (the code flow, the loopback listener, refresh, sign-out);
> - kn-cli `src/credentials/**` (the token store: keychain, the `0600` file, the refresh lock);
> - kn-cli `src/update/**` (the binary that replaces itself);
> - kn-cli `src/http/**` (the `ApiSession` wrapper that attaches `Authorization` and refuses
>   redirects) and `src/commands/api.ts` (C18, the token's confinement);
> - kn-cli `docker/entrypoint.sh`, `nginx.conf` and `install.sh` (where the CLI sends a person to
>   sign in, and the installer every new machine runs);
> - kn-edge's new `kn-cli` upstream (C25), and kn-identity's seeded `kelta-cli` client (C11).
>
> **Repos:** kn-cli (new), kn-identity (the seeded client), kn-edge (the upstream), kn-core (the
> routes), kn-protocol (two schemas), kn-dev (`acceptance/platform-modules/`, compose,
> `distribution.yaml`). · **Extractor session:** the p5/19 extractor session, 2026-11-14 ·
> **Implementer session:** the p5/19 implementer session, 2026-11-15
> **Reference:** `kelta-io/kelta` at `2a24658`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `CLI/` =
`kelta-web/packages/cli/src/`, `DL/` = `kelta-cli-downloads/`, `SPEC/` =
`.claude/docs/specs/kelta-cli/`. "Spec p1/NN" to "p4/NN" are earlier slices, and their terms are
used as defined there: issuer, issuer base, client, grant, refresh family, reuse, PAT, base URL,
`ApiSession`, route, upstream. The README's design calls 8 and 12 and its Decisions Q5 and Q6
apply.

## 1. Scope

Inventory rows: `cli.auth-profiles`, `cli.distribution`.

A developer or an agent operates a tenant from a terminal with `kelta`, a single-file binary. This
slice builds the part every later command stands on (slices 20, 21 and 22 add commands):

- **Sign-in.** `kelta auth login` runs the code flow with PKCE through a loopback redirect, with
  the seeded `kelta-cli` client (spec p1/09a). The CLI keeps the OAuth tokens and refreshes them.
  It does not mint a PAT (spec p2/01 C2 and its Not-ported row).
- **Profiles.** Each profile is one tenant on one platform. `kelta profile list|show|use|rename|remove`.
- **The token store.** Tokens are kept in the OS keychain, or in a `0600` file when no keychain
  answers. A per-profile lock makes refresh safe when several commands run at once.
- **`kelta api`.** The raw escape hatch: one JSON:API request to the profile's tenant, with the
  profile's session, the answer printed verbatim.
- **Binaries the platform serves.** The kn-cli release image serves the binaries, their manifest
  and an install script under `/cli/**` of the platform's origin. `distribution.yaml` pins the
  image and each binary's SHA-256 (Q6). `kelta update` installs the version the signed-in platform
  serves, after checking the file's digest.

Phase 5's gate runs the black-box cases of this slice (`acceptance/platform-modules/`, slice 23)
and the CLI smoke probe, which reuses them.

### Terms

| Term | Meaning |
|---|---|
| profile | A named entry of the CLI's config file: a base URL (`<origin>/<slug>`), the tenant's issuer, the client id, a profile id and the store that holds its secret. |
| profile id | A random UUID the CLI gives a profile when it creates it. The secret store is keyed by it, so a rename moves no secret. |
| secret record | The one JSON object the store holds for a profile: an OAuth record `{kind: "oauth", accessToken, accessExpiresAt, refreshToken}` (strings; `accessExpiresAt` RFC 3339; `refreshToken` absent when the issuer sent none) or a PAT record `{kind: "pat", token, tokenId}` (`tokenId` the PAT's id, or null, C6). The secrets are `accessToken`, `refreshToken` and `token`; the other fields are not. Never written anywhere else. |
| store | Where secret records live: `keychain` (the OS credential store) or `file` (one file per profile, `credentials/<profile id>.json`, mode `0600`, in a `0700` directory). |
| served build | The CLI build a platform serves under `/cli/`: the kn-cli image that `distribution.yaml` pins. |
| manifest | `/cli/manifest.json`: the served build's version, commit and one entry per target with its path, size and SHA-256 (kn-protocol `schemas/cli/manifest.v1.schema.json`). |
| target | `<os>-<arch>` of a binary: `linux-x64`, `linux-arm64`, `darwin-arm64` (Q6). |

## 2. Behavior to keep

Each row is a job today's CLI does, with the reference that shows it. §3 says how Kelta Next does it.

| # | Rule | Reference |
|---|---|---|
| R1 | `auth login` signs a person in through the browser: authorization code with PKCE S256, a `state` checked on the callback, a loopback listener on `127.0.0.1` with a port the OS picks, the tenant's callback path `/{slug}/auth/callback`, a deadline. | `CLI/auth/loginFlow.ts:55-96`, `CLI/auth/loopbackServer.ts:25-111`, `CLI/auth/pkce.ts` |
| R2 | `--no-browser` prints the sign-in URL instead of opening a browser; without it the CLI opens the system browser and still prints the URL. | `CLI/auth/loginFlow.ts:79-89`, `CLI/auth/browser.ts` |
| R3 | A callback with an `error` or no code fails the sign-in with a stable code and exit 3; a sign-in with no callback before the deadline fails with `LOGIN_TIMEOUT`. (Amended by C3: today a wrong `state` also fails it; here the listener waits on.) | `CLI/auth/loopbackServer.ts:41-89` |
| R4 | A headless sign-in stores a token the person already has (a PAT), with no browser. | `CLI/commands/auth.ts:57-60`, `:116-136` |
| R5 | Named profiles: login saves one, `profile list` lists them with the active one marked, `use` sets the default, `show` shows one, `rename` keeps its credential, `remove` deletes it and its credential. A missing profile is exit 4, an existing name on rename exit 5. | `CLI/commands/profile.ts` |
| R6 | A login without an explicit profile never replaces the credential of a profile bound to another tenant: it refuses with `PROFILE_TENANT_MISMATCH`, exit 2, and changes nothing. | `CLI/commands/auth.ts:86-101` |
| R7 | The active profile is `--profile`, else the environment, else the config's default. The environment can supply a whole connection (base URL and token) with no profile on disk. | `CLI/config/resolve.ts:16-31`; `e2e-tests/tests/admin/cli-smoke.spec.ts:33-46` |
| R8 | `auth status` shows the resolved profile, URL, tenant and whether it is authenticated, never the token. | `CLI/commands/auth.ts:229-264` |
| R9 | `auth logout` removes the stored credential; with `--revoke` it also revokes the credential on the server first. | `CLI/commands/auth.ts:183-227` |
| R10 | Credentials are kept apart from the config, in a file written with mode `0600`. | `CLI/config/store.ts:44-73` |
| R11 | A command that needs a session and has none fails with `AUTH_REQUIRED`, exit 3, before any request. | `CLI/config/resolve.ts:48-62`; `cli-smoke.spec.ts › missing auth fails …` |
| R12 | Stable exit codes: `0` ok, `1` API or other failure, `2` usage, `3` authentication, `4` not found, `5` conflict or rate limit. Errors are machine-readable on stderr. An API answer maps as: `401` → 3; `404` → 4; `409`, `429` → 5; any other `4xx` or `5xx` (`403` included) and a network failure → 1. | `CLI/errors.ts:5-13`, `:74-84`, `:215-235` |
| R13 | `kelta api <METHOD> <path>` sends one request under the tenant prefix with the profile's credential and prints the answer verbatim. `--data` takes JSON, `@file` or `-`; `--header Name:value` repeats. A path must start with `/`. A non-GET is a dangerous command (`--yes`). | `CLI/commands/api.ts` |
| R14 | `kelta version` prints the version, commit and target; `--version` prints the version alone. | `CLI/commands/update.ts:9-24` |
| R15 | `kelta update` downloads the binary for this target, checks its SHA-256 against the manifest, and replaces itself atomically: a `.new` file beside the binary, `chmod 755`, `rename(2)`. A mismatch aborts and leaves the binary untouched. A target the release lacks fails with `TARGET_NOT_PUBLISHED`. `--check` only reports. A dev build refuses to update. | `CLI/update/selfUpdate.ts:48-108`; its tests |
| R16 | A passive check, at most once a day, on a terminal only, within 750 ms, prints one line when a newer version is served. It never installs. It is off with an environment variable. | `CLI/update/passiveCheck.ts` |
| R17 | Binaries are single files built with `bun build --compile` on the Linux runners, and served with a manifest, checksums and an install script that verifies the checksum. | `SPEC/6-distribution.md` §1; `DL/install.sh` |

## 3. Deliberate changes

### Sign-in

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The CLI keeps the OAuth tokens and refreshes them; it mints no PAT.** `auth login` stores the access token, its expiry and the refresh token as the profile's secret record. Before a request the CLI refreshes when the access token expires within `KN_CLI_REFRESH_SKEW_SECONDS` (default 60, 0–3600). A `401` refreshes once and resends once (spec p2/10 R3, through the CLI's `ApiSession`). A refresh answered `invalid_grant` deletes the secret record and fails `SESSION_ENDED`, exit 3. The CLI's grant is bound to the browser session it signed in through (spec p1/09b "Ends when", spec p2/11 C19): a sign-out of that browser session ends the CLI's session, and a reuse on the CLI ends the browser session; kn-cli's README says so. Today: the JWT is thrown away and a 90-day PAT is minted per login (`CLI/auth/loginFlow.ts:129-148`). | yes | A PAT cannot issue credentials (spec p2/01 C2), so slice 21's `token create` needs a session. A refresh family ends on sign-out, password change, deactivation or idle (spec p1/09b), and reuse detection revokes a stolen copy. A PAT does none of that. |
| C2 | **The issuer comes from the platform.** `auth login --base-url <origin>/<slug>` reads `<origin>/cli/config.json` (`{issuerBase, clientId}`, kn-protocol `schemas/cli/config.v1.schema.json`). The issuer is `<issuerBase>/<slug>`. `--issuer` and `--client-id` override both. The CLI then reads `<issuer>/.well-known/openid-configuration` and refuses (`ISSUER_MISMATCH`, exit 3) a document whose `issuer` differs or whose endpoints are not `https` (or `http` on a loopback host, spec p2/10 H6). A sign-in into an existing profile whose issuer differs from the one the profile recorded is refused the same way, before the browser opens: a moved issuer is a new profile. The CLI prints the issuer's origin beside the sign-in URL. `config.json` also carries `version` (§7), which the CLI ignores. Today: `api.` is swapped for `auth.` in the host, else `--auth-url` (`CLI/auth/loginFlow.ts:36-48`). | yes | Rule 1: the issuer base is install data (`KELTA_AUTH_ISSUER_URI`), and the two topologies place it differently (all-in-one path `/auth`, split its own origin). The shell reads it the same way (`/ui/shell/config.json`, spec p1/11). |
| C3 | **The loopback listener waits on.** A request that is not this sign-in's callback (another path, another method, a wrong `state`) is answered `400` and the listener keeps waiting, as `kn config approve` does (`kn/src/config_export/plan/sign_in.rs:103-160`). Only a `GET` on `/{slug}/auth/callback` with this sign-in's `state` ends it: with `code`, the sign-in goes on; with `error`, it fails `AUTHORIZATION_DENIED`, exit 3. The deadline is `--timeout <seconds>` (default 300, 10–1800). `--port <n>` (1024–65535) binds that port instead of one the OS picks, so a person on SSH can forward it (`ssh -L <n>:127.0.0.1:<n>`); the client's redirect rule accepts any port (spec p1/09a). The listener closes on every outcome. Its pages send `Cache-Control: no-store`, `Referrer-Policy: no-referrer` and no script. Today: the first request on the path ends the sign-in, a wrong `state` included (`CLI/auth/loopbackServer.ts:41-71`). | yes | A local process that guesses the port could otherwise end a person's sign-in. |
| C4 | **The scope is `openid`.** The CLI reads the user from `GET /api/me`, not from ID-token claims, and ignores the ID token. Today: `openid profile email` (`CLI/auth/loginFlow.ts:75`). | no | The ID token carries no scope claims for the CLI (spec p1/09a C12); the least scope does the job. |
| C5 | **A headless sign-in reads the token from standard input.** `auth login --with-token` reads one line from stdin (no echo on a terminal). A PAT profile has a PAT record and never refreshes (`tokenSession`, spec p2/10 H7). There is no `--token <value>` flag. Today: `--token <token>` (`CLI/commands/auth.ts:59`). | yes | A command-line argument is visible to every process on the machine (spec p2/10 → Outside the browser). |
| C6 | **Sign-out revokes on the server first.** `auth logout` sends the refresh token (else the access token) to the issuer's `revocation_endpoint` as the public client (RFC 7009; spec p1/09b C9 revokes the whole grant), then deletes the secret record. For a PAT profile, `--revoke` revokes the PAT by its `tokenId` (`DELETE /api/me/tokens/{id}`, spec p2/01). `auth login --with-token` checks the token with `GET /api/me`, then lists `GET /api/me/tokens` and records the id of the one row whose `tokenPrefix` is the PAT's first 8 characters; when zero or several rows match it stores `tokenId: null`, and a later `--revoke` refuses (`PAT_NOT_IDENTIFIED`, exit 1) without deleting anything on the server or locally. A failed revocation still deletes the local record, says so and exits 1. Today: an OAuth sign-out did not exist (the PAT was the credential), and `--revoke` matched by prefix (`CLI/commands/auth.ts:192-208`). | yes | A deleted local copy alone leaves a live refresh family behind. |
| C7 | **Profile names and binding.** A profile is bound to one base URL and one issuer. `auth login` without `--profile` uses the active profile when it is bound to the same base URL; with no active profile it creates one named after the slug, which becomes the default. A login whose base URL differs from the active profile's refuses `PROFILE_TENANT_MISMATCH`, exit 2, and changes nothing (R6). A name is 1–64 characters of `[A-Za-z0-9._-]`. Today: the profile defaults to `default`, and the API URL is an origin with the tenant apart (`CLI/commands/auth.ts:14-16`, `:102-114`). | yes | One base URL is the tenant (spec p2/10 `parseBaseUrl`); the slug is the name people use. |
| C8 | **`profile remove` and `rename`.** `remove` signs the profile out as `auth logout` does (C6), then deletes it. `rename` changes only the config: the store is keyed by the profile id (Terms), so no secret moves. | yes (remove revokes) | A removed profile must not leave a live session; a rename that copies secrets is a second place to get wrong. |
| C9 | **The environment.** `KN_PROFILE` selects a profile. `KN_BASE_URL` with `KN_API_TOKEN` (a PAT, as `kn config` reads it, spec p2/31 R46) is a connection with no profile on disk: nothing is read from or written to the store. `KN_BASE_URL` alone is refused (`AUTH_REQUIRED`). `KN_CONFIG_DIR` moves the config directory. Today: `KELTA_URL`, `KELTA_TENANT`, `KELTA_TOKEN`, `KELTA_PROFILE`, `KELTA_CONFIG_DIR` (`CLI/config/resolve.ts`, `CLI/config/paths.ts`). | yes | One token variable for every platform CLI; a base URL holds the tenant. Names change freely (Guiding rule 1). |
| C10 | **`auth status` adds what a person needs to act**: profile, base URL, issuer, client id, method (`oauth` or `pat`), store (`keychain` or `file`), the user's email from `GET /api/me` (skipped with `--offline`), and when the session or token ends. It never prints a token or its prefix. Today: the token's first 8 characters (`CLI/commands/auth.ts:238`). | yes | A prefix of an OAuth token identifies nothing; a PAT's prefix is listed by `GET /api/me/tokens` for whoever needs it. |
| C11 | **The seeded `kelta-cli` client gets refresh tokens.** kn-identity's seeded `identity.clients` entry for `kelta-cli` sets `refreshTokens: true`. Its access token stays 900 s; its refresh family follows the tenant's `identity.refresh.idle-timeout-seconds` (30 days) and `identity.refresh.max-age-seconds` (90 days). It gets no refresh cookie and no post-logout redirect. Its families are bound to the browser session as C1 says. An install whose stored `identity.clients` overrides the seed keeps its value until an operator sets the field (staging runbook). A CLI whose token answer has no refresh token stores the access token alone and says when the session ends. Today: the CLI client has no refresh token (spec p1/09a seed, spec p1/09b R6). | yes | C1 needs it. 90 days matches today's PAT default, and the idle limit ends an unused sign-in after 30 days. |
| C12 | **kn-dev's fixtures keep a client without refresh tokens.** Spec p1/09b's cases that need one (`refresh.spec.ts › a client without refresh tokens cannot refresh`, the CLI part of `revocation.spec.ts`) read it from a fixture copy of `kelta-cli` with `refreshTokens: false`, and every fixture copy of `kelta-cli` sets `refreshTokens` explicitly (`acceptance/gate/fixtures.sh` step 4 copies it with an access TTL of 7200 s, which the validator refuses with refresh tokens). It also changes `acceptance/gate/env.sh` (`OIDC_CLIENT_ID` for the identity suite points at the copy), `acceptance/gate/test/fixtures.test.mjs`, `acceptance/identity/support/sessions.ts` (`cli()`'s comment) and the local exports in `acceptance/identity/README.md` and `acceptance/platform/README.md`. `kn config approve` (`kn/src/config_export/plan/sign_in.rs`) and the fixtures' and scripts' sign-ins with `kelta-cli` now receive a refresh token they do not keep: each revokes its grant at `revocation_endpoint` when it is done, so no unused 30-day family is left. Lands with C11. | no | The Phase 1–4 cases keep their meaning on a Phase 5 stack. |

### The token store

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **The keychain first, the file second.** The store is chosen per profile when it signs in: `credentialStore` in the config (`auto`, `keychain`, `file`; default `auto`), or `KN_CREDENTIAL_STORE`. `auto` uses the OS keychain through Bun's `Bun.secrets` (macOS Keychain, Linux Secret Service), service `kelta-cli`, account the profile id. Only an "unavailable" answer (no keychain service, no session bus, no library) makes it use the file, with one notice line on stderr. A keychain that answers late (a pending unlock prompt) is waited for, never replaced by the file. `keychain` fails (`CREDENTIAL_STORE_UNAVAILABLE`, exit 3) instead. The profile records its store, so a later command never searches. Today: a plain file only (`CLI/config/store.ts`). | yes | A keychain is encrypted at rest and per user; a headless Linux box often has no Secret Service, so the file stays. |
| C14 | **The file store is checked like an SSH key.** The config directory is `$KN_CONFIG_DIR`, else `$XDG_CONFIG_HOME/kelta`, else `~/.config/kelta`, created `0700`. Each profile's record is its own file, `credentials/<profile id>.json` (directory `0700`), created `0600` whatever the umask, so two profiles never write one file. Each write goes to a new `0600` file in the same directory (exclusive create, no symlink followed), is flushed, then renamed over the old one. A read refuses (`CREDENTIAL_STORE_UNSAFE`, exit 3), and the CLI sends no request, when the config directory, `credentials/` or the file is a symbolic link, is not owned by the user, or grants any permission to group or others. The config file (`config.json`, no secrets) is written the same way. Today: `writeFileSync` with `mode` (ignored for an existing file, subject to the umask; `CLI/config/store.ts:44-47`), no checks on read. | yes | A token readable by another user is a leaked token; refusing beats repairing silently. |
| C15 | **A secret record lives only in the store.** The store's secrets (Terms), the authorization code and the PKCE verifier are never written to `config.json`, stdout, stderr, a log, an error, a child process's arguments or environment, or the update-check stamp. (A token the server returns in an answer body, as `api POST /api/me/tokens` does, is that answer's data and is printed verbatim, R13.) `--verbose` prints request lines with `Authorization` replaced by `[redacted]`, never prints `Cookie` or `Set-Cookie`, and never prints the bodies of issuer requests or answers (token, refresh, revocation). A child process (the browser opener) gets the CLI's environment without `KN_API_TOKEN`, and is spawned without a shell, with the URL as one argument. | partly (outputs) | Rule 5's intent on the client: a credential has one home. |
| C16 | **Refresh holds a per-profile lock.** Before a refresh the CLI takes `<config dir>/locks/<profile id>.lock` (exclusive create, holding its hostname, pid and start time) and reads the secret record again. When its refresh token differs from the one read before the lock, another command has refreshed: the CLI uses that record and does not refresh. Otherwise it refreshes, writes the new record, then deletes the lock. The token request has a 10 s deadline, well under the stale age. A lock older than 30 s, or one from this host whose pid is gone, is stale; a lock from another host is live until it is stale. A stale lock is taken over atomically: the CLI writes a new lock file and renames it over the stale one, then reads the lock back and proceeds only when it holds its own pid and start time. A second command waits up to 30 s, then fails `PROFILE_BUSY`, exit 1. Today: no refresh existed. | yes | kn-identity treats a second use of a rotated refresh token as theft and revokes the family (spec p1/09b reuse). Two commands at once must not sign the person out. |
| C17 | **A failed write after a refresh ends the session cleanly.** When the new record cannot be written, the CLI revokes the new refresh token at `revocation_endpoint` (which ends the family, spec p1/09b C9), deletes the old record (or, when the store refuses that too, leaves it, since its tokens are now revoked), and fails `CREDENTIAL_STORE_WRITE_FAILED`, exit 1; the person signs in again. A refresh whose answer was lost (timeout, a dropped connection) is never retried with the same token, since a retry is a reuse (spec p1/09b: no grace window): the CLI fails `SESSION_UNCERTAIN`, exit 3, and keeps the record, so the next command's refresh decides. | yes | Revoking first avoids a false theft alarm (`refresh.reuse_detected`) and an ended browser session on the next command. |

### `kelta api` and errors

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C18 | **The request stays on the tenant's API.** The path must start with `/api/` and is joined under `<origin>/<slug>`, so the token never reaches the shell's pages or the realtime socket. It is refused (`INVALID_ARGUMENTS`, exit 2, no request) when it is an absolute URL, starts with `//`, holds a `\`, a `.` or `..` segment, a percent-encoded `/`, `\` or `.`, or a fragment. A `--header` named `Authorization`, `Cookie`, `Host`, `Kn-Assertion`, `Content-Length` or `Transfer-Encoding`, or holding a CR or LF, is refused. Methods: `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`. A body defaults to `Content-Type: application/vnd.api+json` (rule 2). Redirects are not followed. Today: any path under the tenant prefix through axios, with any header (`CLI/commands/api.ts:52-75`). | yes | The session's token goes to the platform's origin and nowhere else. |
| C19 | **A dangerous command needs consent.** `api` with a method other than `GET` or `HEAD` asks on a terminal; `--yes` skips the question; with no terminal and no `--yes` it refuses (`CONFIRMATION_REQUIRED`, exit 2) before any request. Today: the same contract through the registry's `dangerous` (`CLI/commands/api.ts:42`). | yes | Kept; named so slices 20–22 inherit one rule. |
| C20 | **Errors are JSON:API error objects.** With `--output json`, or when stderr is not a terminal, a failure is one line on stderr: `{"errors":[…]}`. An API failure carries the server's error objects unchanged; a CLI failure is one object with `code`, `title`, `detail` and `meta.exitCode`. `--output text` prints `error: <code>: <detail>`. The exit codes are R12's. Today: `{error:{…}, errors?}` (`CLI/errors.ts:215-235`). | yes | Rule 2: one error shape for every Kelta Next client. |

### Binaries and self-update

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C21 | **Three targets, built and run in CI** (Decision Q6). kn-cli's CI builds `linux-x64`, `linux-arm64` and `darwin-arm64` with the pinned Bun (`.bun-version`, `bun build --compile --target=bun-<target>`, with `--define` for the version, commit and target). It runs `version` and the binary smoke (`kelta version`, `auth status` with no profile, `api` with no session) on `linux-x64` natively and on `linux-arm64` under QEMU in Docker on the `kn-runner`. `darwin-arm64` is built only, and the job checks its Mach-O file carries a valid ad-hoc code signature (`LC_CODE_SIGNATURE`): the code directory's flags hold `ADHOC` and its page digests equal those `rcodesign compute-code-hashes` computes from the file (kn-cli `scripts/check-darwin-signature.sh`; `rcodesign verify` checks only CMS signatures and refuses an ad-hoc one). Apple silicon kills an unsigned arm64 binary. Bun signs the binary ad hoc when it compiles it; the Linux targets are built on a glibc host (on musl, Bun builds musl binaries). No Developer ID signing or notarization; no Windows (`later`). Today: five targets, only linux-x64 executed (inventory finding). | yes | Q6 as decided. |
| C22 | **The release image serves the files.** Every main commit that changes kn-cli's inputs builds `ghcr.io/kelta-io/kn-cli:<commit>` (kn-dev's `Images` job), a release build (C28): an unprivileged nginx serving `/cli/manifest.json`, `/cli/SHA256SUMS`, `/cli/install.sh`, `/cli/releases/<version>/kelta-<target>` and `/cli/config.json`. Its entrypoint writes `config.json` from `KELTA_AUTH_ISSUER_URI` (and `KN_CLI_CLIENT_ID`, default `kelta-cli`) with the shell's checks (kn-shell `docker/entrypoint.sh`: a missing or invalid value stops the container). `manifest.json` and `config.json` are `Cache-Control: no-cache`; release files `public, max-age=31536000, immutable`; binaries `application/octet-stream`, never compressed. Today: a downloads host per environment (`DL/`), with `latest.txt`. | yes | The `kn-*` repos are private and the CLI must match the platform's API (design call 12). |
| C23 | **The distribution pins the build and every file.** `distribution.yaml` gains the service `kn-cli`: image digest, the commit it was built from, and `files`, one `{sha256, size}` per target. `distribution.py pin` reads them from the image's `manifest.json`; `check` fails when the image's manifest, its `SHA256SUMS` or a file's digest differs from the pin. `schemas/distribution.schema.json` gains the field. | no (operators) | Decision Q6: the pin decides what a platform serves, and the gate and `check` prove it before a stack runs. The CLI itself trusts the platform it signs in to over TLS (C26); it does not read `distribution.yaml`. |
| C24 | **Install from the platform.** `curl -fsSL https://<host>/cli/install.sh \| sh -s -- --origin https://<host>` reads the manifest, downloads this machine's target, checks its SHA-256 against `SHA256SUMS`, and installs it as `$KN_INSTALL_DIR/kelta` (default `~/.local/bin`, mode `0755`). It refuses an `http` origin off a loopback host (loopback as spec p2/10 H6: `localhost`, `*.localhost`, `127.0.0.1`, `[::1]`) and a target the manifest lacks. It downloads to a temporary file in the install directory and renames it into place, and pins the protocol (`curl --proto =https --proto-redir =https`, `http` allowed only for a loopback origin). Today: a fixed downloads host (`DL/install.sh:7`). | yes | The script cannot know the public origin; the person typing the command does. |
| C25 | **The edge routes `/cli/**` to kn-cli.** kn-core's routes gain a `kn-cli` system package: `cli.files`, base `root`, no tenant, `/cli/**`, `GET` and `HEAD`, `auth: public`, target service `kn-cli`, a new `static` header profile (kn-edge's package seed, setting `edge.response-headers`: `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, no CSP and no caching header, so kn-cli's `Cache-Control` stands; kn-cli's nginx sends no `Set-Cookie`). The route's target needs kn-sdk-rust's `kn_routes::Service` to name `kn-cli`. `cli` becomes a reserved top-level segment (spec p1/10): a tenant slugged `cli` is unreachable, `warn-tenants-on-edge-segments` warns about one, and the route-table snapshot gains `cli.files`. kn-edge gains the optional upstream `KN_CLI_URL` like `KN_SHELL_URL`; the route answers as `KN_SHELL_URL`'s routes do: unset, `503 SERVICE_UNAVAILABLE`; down, `502 UPSTREAM_UNAVAILABLE`. Compose: a `kn-cli` service in the shared Phase 5 overlay `compose/overlays/p5.yaml` from `KN_CLI_IMAGE`, not published, with the all-in-one issuer base; `compose/overlays/split.p5.yaml` gives it the split issuer base and sets `KN_CLI_URL` on `kn-edge`; `compose/overlays/p5.test.yaml` (all-in-one test and gate stacks) sets it on `kn`. Each declares `x-kn-phase: 5`. A shared overlay cannot name `kn` or `kn-edge`, which only one topology runs; no gate overlay is needed, since every stack runs the pinned image. | yes | Edge routes come from the registry (rule 7); one static upstream per kind of file. |
| C26 | **Self-update follows the platform, not "latest".** `kelta update` reads the manifest from the active profile's origin (or `--base-url`). When the served `version` and `commit` equal the binary's, it says so and exits 0. Otherwise it downloads the target's `path` from the same origin, without `Authorization`, checks the size and SHA-256, and replaces itself as R15 does. The `path` must be path-absolute, under `/cli/releases/`, with no `.` or `..` segment and no percent-encoding; neither the manifest nor the binary download follows a redirect. The `.new` file is created exclusively without following a symlink; a symlinked binary is resolved first and its target replaced. **Threat model:** the binary is as trusted as the platform's origin over TLS; the pin in `distribution.yaml` decides what that origin serves (C23), and the CLI does not see the pin. So an install (not `--check`) with `update --base-url` takes only the origin of a configured profile without asking; another origin asks on a terminal, and with no terminal and no `--yes` is refused (`CONFIRMATION_REQUIRED`, exit 2) before any request. A served version older than the binary's installs too, and says "older". It refuses when the binary is not a compiled release (`NOT_A_RELEASE_BINARY`, exit 2) or its directory is not writable (`UPDATE_NOT_WRITABLE`, exit 1). `--check --output json` prints `{current, served, updateAvailable, target}`. Today: newer-only, from one fixed host (`CLI/update/manifest.ts:3`, `:68-77`). | yes | The binary must match the API of the platform it talks to; the platform's pin is the right version (→ Q1). |
| C27 | **The passive check is per origin.** At most once per 24 h per origin (`<config dir>/update-check.json`, written before the request), only when stderr is a terminal, within 750 ms, one stderr line when the served build differs. `KN_UPDATE_CHECK=0` turns it off; so does `updateCheck: false` in the config. Today: one global host, env only (inventory finding). | yes | Profiles may point at platforms with different pins. |
| C28 | **Every image is a release; its version is its commit's time.** The image's build (`scripts/binaries.ts --release`) stamps the version `0.<YYYYMMDD>.<HHMMSS>`: the commit's committer time in UTC, each part a plain number (`2026-11-19T09:05:07Z` is `0.20261119.90507`), and the commit the built one. Every build of a commit names the same version, a later main commit a higher one, and it needs no history or tag. Any other build (`pnpm run binaries`, CI's `CLI binaries` job) is `0.0.0-dev+<commit>`, and a source run `0.0.0-dev+unknown`; neither is a release (C26). The platform release (`platform/v<YYYY>.<M>.<n>`) re-tags the pinned image and does not rebuild it, so the binary cannot carry the platform version; `kelta version` and the manifest name the commit, which identifies the platform's build. Today: `MAJOR.MINOR.<run_number>` per merge (`SPEC/6-distribution.md` §1). | yes | Amended 2026-11-19: kn-cli has no tags of its own in the monorepo (one platform version, images per commit), so a tag rule made every served build a dev build. Deriving the version from the commit keeps it deterministic and monotonic on main, and the pin decides which one a platform serves (C23). |
| C29 | **Base URLs.** Every `--base-url` (and `KN_BASE_URL`) is `<origin>/<slug>` by spec p2/10's `parseBaseUrl`, `https`, or `http` only on a loopback host (spec p2/10 H6). Any other value is refused `INVALID_ARGUMENTS`, exit 2, before any request, by `auth login`, `update` and every command. | yes | A token or a binary never travels in clear text off the machine. |

### The repo

- **kn-cli** is a new private repo: TypeScript (strict, Biome), pnpm, `@kn/sdk` from kn-sdk-web by
  git tag (through `KN_DEPLOY_KEYS`, like kn-shell), commander for the parser. Logic tests run on
  Node 24 with Vitest under the org template `ts-ci.yml` (`typecheck`, `test`, `build`), and the
  binary jobs of C21 run in a second job of its own workflow. Code that needs Bun (`Bun.secrets`,
  `Bun.spawn`) sits behind two small ports (`Keychain`, `Process`) with Node fakes in tests.
- **The command shape** slices 20–22 extend: one command module exports its definition (group,
  name, summary, options, `dangerous`, `requiresSession`) and a handler that returns data; one
  renderer prints `text` or `json`. Slice 22's manifest is generated from the same definitions.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The PAT minted at each browser login (`kelta-cli <host> <time>`, 90 days) | C1: the CLI keeps its OAuth session. | `CLI/auth/loginFlow.ts:129-148`; spec p2/01 Not-ported row |
| `--token <value>` on `auth login` | C5: arguments are visible to every process. | `CLI/commands/auth.ts:59` |
| `--expires-in` on `auth login` | No PAT is minted; the family's lifetimes are the tenant's settings. | `CLI/commands/auth.ts:61-65` |
| `deriveAuthUrl` (`api.` → `auth.`) and `--auth-url` | C2 reads the issuer from the platform. | `CLI/auth/loginFlow.ts:36-48` |
| The `~/.keltarc` migration | No Kelta Next user has one; tenants move with fresh sign-ins (Phase 7). | `CLI/config/store.ts:83-105` |
| `KELTA_UPDATE_URL` and one fixed downloads host | C26: each platform serves its own build. | `CLI/update/manifest.ts:3`, `:31-33` |
| Windows (`install.ps1`, the `.exe` rename dance) | Decision Q6: `later`. | `DL/install.ps1`; `CLI/update/selfUpdate.ts:40-46`, `:99-104` |
| `darwin-x64` | Decision Q6 lists macOS arm64 only. | `SPEC/6-distribution.md` §1 |
| `latest.txt` | The manifest names the version. | `DL/install.sh:23` |
| A device-authorization grant | kn-identity has none. A box without a browser signs in with `--with-token` (C5), or forwards one loopback port from a machine with a browser (`--port`, C3). | `SPEC/README.md` D4 |

## 5. Open questions

For Craig. Product calls only; everything else is a design call above.

- **Q1. Should `kelta update` install an older build when the platform serves one?** **Decided
  (Craig, 2026-11-14: "i will accept your recommendations"), as recommended:** yes (C26). A person who
  signs in to a platform pinned to an older CLI gets a binary that may call API shapes that
  platform lacks. *Recommendation:* yes, install the served build whichever way it moves, and say
  "older" (C26). The platform's pin is the build that matches its API, and the person can still
  refuse by not running `update`. The alternative, newer-only, leaves a person who uses two
  platforms on whichever is newest, which can break the older one.

## 6. Test map

### Black-box (`acceptance/platform-modules/tests/cli.spec.ts`, `forSlice('p5/19')`)

The cases need this slice's stack: the kn-cli service behind the edge, and a kn-identity whose
`kelta-cli` client has refresh tokens. The CLI cases download the binary for the runner's target
from the stack's `/cli/` and run it, so they test the pinned build. Each case runs in its own
config directory with `KN_CREDENTIAL_STORE=file` (the runner has no keychain), except the `auto`
case. Browser sign-ins are tenant A's admin (`UI_USERNAME`, `UI_PASSWORD`) on the issuer's own
page. Every token the CLI stores (the secret fields of Terms) is registered with the run's secret
inventory, so the gate's scan finds one in any output. Each browser sign-in uses a new browser
context, so the issuer shows its form every time. A case that checks a revocation through the edge
polls until `REVOCATION_BOUND_MS` (default 10000), since markers reach the edge asynchronously
(spec p1/09b C10, spec p2/01).

| Rule | Case |
|---|---|
| C22, C23 | `the manifest names the served build, its three targets and their digests` |
| C23 | `the manifest's digests equal the distribution's pin` |
| C22, R17 | `each target downloads with the manifest's size and SHA-256` |
| C22 | `the manifest and config are not cached, and release files are immutable` |
| C2, C22 | `config.json names the stack's issuer base and the CLI client` |
| C25 | `/cli/** answers only GET and HEAD, and no other path` |
| C24 | `install.sh installs the served binary after checking its digest` |
| R14, C28 | `version prints the served build's version, commit and target` |
| R1, R2, C1, C4 | `auth login signs in through the browser and api reaches the tenant as the user` |
| R10, C14, C15 | `the file store is 0600 in a 0700 directory under umask 000, and no output or config holds a token` |
| C13 | `auto uses the file and says so when no keychain answers` |
| C3, R3 | `a wrong state, another path or a POST on the callback port is refused and the sign-in waits` |
| R3, C3 | `an error callback with the sign-in's state fails the sign-in with exit 3 and stores nothing` |
| R3, C3 | `no callback before --timeout fails LOGIN_TIMEOUT and closes the port` |
| C2 | `a discovery issuer that differs from the configured one is refused` |
| C1, C16 | `a due access token is refreshed, and parallel due commands never trip reuse detection` |
| C1 | `a stolen copy of the store is detected: reuse revokes the session for both copies` |
| R9, C6 | `logout revokes the session on the server before deleting it` |
| R8, C10 | `auth status shows the profile, issuer, method and store, never a token` |
| R5, C7, C8 | `profiles: list marks the default, use switches, rename keeps the session, remove revokes it` |
| R5 | `profile show and remove of a missing profile exit 4; rename onto an existing one exits 5` |
| R6, C7 | `a login for another tenant without --profile changes nothing and exits 2` |
| R4, C5, C6 | `with-token stores a PAT from stdin, and logout --revoke revokes it` |
| R7, C9 | `KN_BASE_URL with KN_API_TOKEN works with no profile and writes nothing` |
| R11, R12, C20 | `a command with no session fails AUTH_REQUIRED, exit 3, as a JSON:API error` |
| C14 | `a store readable by others or a symlinked store is refused` |
| R13, C18 | `api answers verbatim and maps statuses to exit codes` |
| C18 | `api refuses a path outside /api/, a dot segment and a forbidden header` |
| R13, C19 | `a non-GET api call without --yes and no terminal is refused before any request` |
| C26, R15 | `update with the served build installed changes nothing` |
| C26 | `update from an origin no profile names needs --yes` |
| C29 | `an http base URL off a loopback host is refused` |

### Internal (kn-cli unit and binary tests)

| Rule | Test |
|---|---|
| R1 | `auth/pkce.test.ts › the verifier is 43 base64url characters and the challenge RFC 7636 S256` |
| R1, C3 | `auth/loopback.test.ts › binds 127.0.0.1 only`, `› --port binds that port`, `› ignores other paths, methods and states`, `› closes on every outcome`, `› pages send no-store, no-referrer and no script` |
| R2, C15 | `auth/browser.test.ts › spawns the opener without a shell, the URL as one argument` |
| C2 | `auth/issuer.test.ts › issuer from config.json and the slug`, `› a profile's recorded issuer that moved is refused`, `› --issuer overrides`, `› refuses a mismatched discovery issuer`, `› refuses http endpoints off loopback` |
| C1 | `auth/session.test.ts › refreshes within the skew`, `› a 401 refreshes once and resends once`, `› invalid_grant deletes the record and fails SESSION_ENDED`, `› no refresh token keeps the access token alone` |
| C5 | `auth/withToken.test.ts › reads one line from stdin`, `› does not echo on a terminal` |
| C6 | `auth/logout.test.ts › revokes the refresh token as the public client`, `› deletes locally and exits 1 when revocation fails`, `› --with-token records the id of the one matching PAT`, `› --revoke refuses PAT_NOT_IDENTIFIED with zero or several matches` |
| C7, R6 | `profiles/binding.test.ts › first login names the profile after the slug`, `› another base URL without --profile changes nothing`, `› names are 1-64 of [A-Za-z0-9._-]` |
| C8, R5 | `profiles/commands.test.ts › rename moves no secret`, `› remove signs out first` |
| C9, R7 | `config/resolve.test.ts › precedence flag, KN_PROFILE, default`, `› KN_BASE_URL with KN_API_TOKEN touches no store`, `› KN_BASE_URL alone is AUTH_REQUIRED` |
| C13 | `credentials/choose.test.ts › auto falls back to file on unavailable with one notice`, `› a slow keychain is waited for`, `› keychain fails when unavailable`, `› a profile reads only its recorded store` |
| C14 | `credentials/file.test.ts › creates 0700 and 0600 under umask 000`, `› replaces by exclusive temp file and rename`, `› refuses a symlink, another owner, group or other bits` |
| C15 | `credentials/leaks.test.ts › no secret in config.json, stdout, stderr, errors, the stamp or a child's env` (a canary token through every command), `› --verbose prints no issuer body and no cookie`, `› a child gets no KN_API_TOKEN` |
| C29 | `config/baseUrl.test.ts › parseBaseUrl's refusals`, `› http only on loopback` |
| C16 | `credentials/lock.test.ts › a second refresher waits and reuses the first's record`, `› two profiles refresh in parallel and both records survive`, `› a stale or dead lock is taken over atomically by one waiter`, `› another host's lock is live until stale`, `› the token request's deadline is 10 s`, `› PROFILE_BUSY after 30 s` |
| C17 | `credentials/writeFailure.test.ts › a failed write revokes the new refresh token and deletes the old record`, `› a lost refresh answer is not retried (SESSION_UNCERTAIN)` |
| C18 | `commands/api.test.ts › path refusals` (each form of C18, a path outside `/api/` included), `› refused headers` (CR, LF, `Content-Length`, `Transfer-Encoding`), `› no redirect is followed`, `› default content type` |
| C19 | `commands/api.test.ts › asks on a terminal`, `› --yes skips`, `› refuses with no terminal` |
| C20, R12 | `errors.test.ts › JSON:API objects pass through`, `› CLI errors carry meta.exitCode`, `› status to exit code` |
| R15, C26 | `update/update.test.ts › replaces atomically after the digest`, `› a mismatch leaves the binary`, `› a path outside /cli/releases/, with a dot segment or percent-encoding is refused`, `› no redirect is followed`, `› .new is created exclusively without following a symlink`, `› a symlinked binary's target is replaced`, `› --base-url of no profile asks or needs --yes`, `› no Authorization on downloads`, `› older installs and says so`, `› not writable`, `› dev build refuses` |
| R16, C27 | `update/passive.test.ts › once per origin per day, stamped first`, `› terminal only`, `› KN_UPDATE_CHECK=0 and updateCheck false`, `› silent offline` |
| C21 | the `Binaries` job: three targets built; `linux-x64` and `linux-arm64` (QEMU) run the binary smoke; `darwin-arm64` passes `scripts/check-darwin-signature.sh` (ad-hoc flags, page digests) |
| C22 | `docker/entrypoint.test.sh` (the shell's cases: missing, `http` off loopback, trailing slash, userinfo), `› writes config.json before nginx starts` |
| C24 | `install.test.sh › installs and verifies`, `› refuses a bad digest`, `› refuses http off loopback`, `› accepts *.localhost`, `› refuses a missing target`, `› renames from a temporary file`, `› pins https with --proto` |
| C28 | `version.test.ts › a release is the commit time as 0.<YYYYMMDD>.<HHMMSS>`, `› a later commit is a higher version`, `› any other build is 0.0.0-dev+<commit>, not a release` |

### Internal (other repos)

| Rule | Test | Where |
|---|---|---|
| C11 | `identity_settings::tests::seeded_clients_refresh_fields` (the CLI entry now `refreshTokens: true`, access 900 s) | kn-identity unit |
| C12 | `acceptance/identity/tests/refresh.spec.ts › a client without refresh tokens cannot refresh` and `revocation.spec.ts`'s CLI part, on the fixture copy; `acceptance/gate/test/fixtures.test.mjs`; `kn config approve`'s `sign_in.rs` test that it revokes its grant | kn-dev (existing cases, new fixture) |
| C23 | `scripts/test_distribution.py › kn-cli files pinned from the manifest`, `› check fails on a changed digest` | kn-dev |
| C25 | kn-core's route-table snapshot (`cli.files`), the reserved segment `cli` and its tenant warning; kn-edge `bootstrap::tests::cli_url_is_optional`, `pipeline::tests::an_unset_kn_cli_url_answers_unavailable` (unset `503`, down `502 UPSTREAM_UNAVAILABLE`) | kn-core, kn-edge unit |
| C25 | `kn/tests/compose.rs › the kn-cli service is in the phase 5 overlays only, unpublished, with KN_CLI_URL on the edge` | kn-dev |

## 7. Contracts touched

- kn-protocol `schemas/cli/manifest.v1.schema.json` (new): `manifestVersion: 1`, `version` (semver),
  `commit` (40 hex), `builtAt`, `targets` (object keyed by target; each `path`, `sha256` 64 hex,
  `size` > 0); no other properties.
- kn-protocol `schemas/cli/config.v1.schema.json` (new): `issuerBase` (as `KELTA_AUTH_ISSUER_URI`),
  `clientId`, `version`.
- kn-dev `schemas/distribution.schema.json`: the `kn-cli` service's `files`.
- No OpenAPI change: the CLI calls existing routes (`GET /api/me`, `/api/me/tokens`, the
  issuer's discovery, token and revocation endpoints).

## 8. Docs to update

- kn-dev `CLAUDE.md` rule 10: the security paths listed in the status block (first code PR).
- kn-dev `CLAUDE.md` → `distribution.yaml` and Dev stack: the `kn-cli` service, `KN_CLI_IMAGE`,
  `KN_CLI_URL`.
- kn-cli `CLAUDE.md` (new): package map, the command shape, the store, the binary jobs, how to run
  the binary against a local stack.
- kn-cli `README.md`: install, sign-in, profiles, the environment, exit codes.
- kn-identity `CLAUDE.md` and spec p1/09a's seeded-client paragraph: `kelta-cli` has refresh tokens.
- homelab-argo staging runbook (`specs/ops/homelab-staging.md`): the `kn-cli` deployment and the
  `refreshTokens` field on a stored `identity.clients`.
- `acceptance/platform-modules/README.md`: the environment and the inventory table.
- Inventory rows `cli.auth-profiles`, `cli.distribution`: `built:` notes when built.
- This status line; `specs/p5/README.md` row 19.

## 9. Review

The reviewer bot reviewed this spec and its cases at kn-dev `9a5182b` (kelta-io/kn-dev#570, its
comment "Reviewer bot — spec p5/19"). All 21 findings are accepted and fixed in this spec and the
cases.

| Finding | Answer |
|---|---|
| 1 (blocker) Profiles shared one `credentials.json` under per-profile locks, so parallel refreshes of two profiles lost a record and tripped reuse | One file per profile, `credentials/<profile id>.json` (Terms, C14); unit test `› two profiles refresh in parallel and both records survive`. |
| 2 (blocker) Two sign-ins in one browser page: the second meets an issuer session and shows no form | `login()` uses a new browser context per sign-in (`support/cli.ts`); §6 says so. |
| 3 (major) The CLI never checks the `distribution.yaml` pin; `update --base-url` installs from any origin | C26 states the threat model (TLS to the platform; the pin decides what it serves, C23 reworded); `--base-url` of no profile asks or needs `--yes`, before any request; no redirects. New case `update from an origin no profile names needs --yes`. |
| 4 (major) The token-confining code was outside the security paths | `src/http/**`, `src/commands/api.ts` and `install.sh` added to the status block. |
| 5 (major) C17's failure path caused a false theft alarm and ended the browser session | C17 revokes the new refresh token and deletes the old record; a lost refresh answer is never retried (`SESSION_UNCERTAIN`). |
| 6 (major) The stale-lock rule could cause reuse | C16: 10 s token deadline, atomic takeover by rename and read-back, hostname in the lock. |
| 7 (major) Two cases raced revocation propagation | Both poll with `REVOCATION_BOUND_MS` (`eventually`); the logout case checks the refresh path first. |
| 8 (major) `storedSecrets` registered non-secret strings (expiry timestamps) | It reads only `accessToken`, `refreshToken`, `token`; Terms gives the record's fields and types. |
| 9 (minor) C12 missed files, and other `kelta-cli` sign-ins leave unused families | C12 lists `env.sh`, `fixtures.test.mjs`, `sessions.ts` and the READMEs; `kn config approve` and fixture sign-ins revoke their grant when done. |
| 10 (minor) The CLI grant's binding to the browser session was unstated | C1 and C11 state it; kn-cli's README says it. |
| 11 (minor) The parallel case could not show one shared refresh | C16: a record that changed after the lock is used without refreshing. The case asserts what is observable black-box (no reuse); the single refresh is a unit test. Retitled. |
| 12 (minor) The file-store case did not test what it claimed; `auto` fails on darwin | The CLI now creates the directory under `umask 000`; the "before any request" claim moved to unit tests; `auto` skips off Linux. |
| 13 (minor) PAT revocation by an 8-character prefix could hit the wrong token; inherited `KN_API_TOKEN` | C6 records the PAT's id at sign-in only on a unique match and refuses `PAT_NOT_IDENTIFIED` otherwise; C15 drops `KN_API_TOKEN` from children. |
| 14 (minor) C15 contradicted `api` printing a minted PAT; `--verbose` bodies | C15 covers the store's secrets, excepts answer bodies, and never prints issuer bodies or cookies. |
| 15 (minor) Five contradictions | R3 marked amended by C3; `config.json`'s `version` in C2; R14 split; C29 for base URLs; R12 gains the status table. |
| 16 (minor) `/cli/**` reserves a segment; `static` profile undefined | C25 names the reserved `cli` segment, the tenant warning and the snapshot, and defines `static`. |
| 17 (minor) Update and install gaps | C26: path normalization, no redirects, exclusive `.new` without symlinks, symlinked binary resolved. C24: temp file and rename, `--proto =https`, H6's loopback. |
| 18 (minor) An unsigned darwin-arm64 binary is killed | C21 checks the ad-hoc signature with `rcodesign verify`. |
| 19 (minor) A moved issuer silently rebinds a profile | C2 refuses `ISSUER_MISMATCH` before the browser opens and prints the issuer's origin. |
| 20 (minor) `api` could send the token to non-API paths | C18 requires `/api/`, refuses CR/LF, `Content-Length`, `Transfer-Encoding`. |
| 21 (minor) A slow keychain moved a profile to the file for good | C13 falls back only on "unavailable"; a slow keychain is waited for. |
