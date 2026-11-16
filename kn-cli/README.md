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

## Output and exit codes

`--output text|json` (default `text`). With `--output json`, or when stderr is not a
terminal, a failure prints a JSON:API error document on stderr with its code in `meta.exitCode`.

| Exit | Means |
|---|---|
| 0 | Done |
| 1 | The request or the machine failed (network, store, server, digest) |
| 2 | Invalid arguments, or a confirmation was needed |
| 3 | Not signed in, or the session ended |
| 4 | No such profile |
| 5 | The profile already exists |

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
