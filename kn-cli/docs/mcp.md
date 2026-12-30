# MCP clients and kn-mcp

kn-mcp is the tenant's MCP server: its tools are generated for the caller, so the tools follow the
caller's permissions. An administrator installs kn-mcp on the tenant. It has two addresses:

| Address | Endpoint | For | Permission |
|---|---|---|---|
| user | `<origin>/<slug>/modules/kn-mcp` | everyday work: records, flows, approvals | `KN_MCP__USE` |
| admin (`--admin`) | `<origin>/<slug>/modules/kn-mcp/admin` | the workspace's setup: configuration and administration | `KN_MCP__ADMIN` |

## Install a client

```bash
kelta mcp install cursor
kelta mcp install claude-code --profile <profile>
kelta mcp install claude-code --profile <profile> --admin
kelta mcp install vscode --yes
kelta mcp install generic --print
```

`kelta mcp install <client>` writes the client's entry, named `kn-<profile>` (`--name` changes
it), that runs `kelta mcp serve --profile <profile>`. The entry holds no token and no URL: the
session stays in the CLI's store and refreshes there. The clients are `claude-code` (its own
`claude mcp add-json` command), `claude-desktop`, `cursor`, `vscode` (the project's
`.vscode/mcp.json`) and `generic` (printed only).

- `--admin` writes an entry for the admin address, named `kn-<profile>-admin`, that runs
  `kelta mcp serve --profile <profile> --admin`. Both entries can be installed side by side.
- An entry of the same name that differs is replaced only with consent (`--yes`); an equal one is
  left as it is.
- `--print` writes and runs nothing: it prints the entry, or the client's command.
- Before writing, it checks that kn-mcp answers (`--no-check` skips that).

## Serve

```bash
kelta mcp serve --profile <profile>
```

`kelta mcp serve` reads JSON-RPC lines on stdin and writes the answers on stdout; it logs on
stderr only. A client starts it; it runs until the client closes stdin. Up to `--max-in-flight`
requests run at once, each with a `--timeout` deadline. With `--admin` it serves the admin address.
The session goes to these two endpoints only, and nothing but `--admin` chooses between them.

## The created-token dialog

A person who mints a personal access token in the web app sees, beside it, the HTTP configuration
of kn-mcp for their client with that token. With both permissions they choose the address. Use it for a client that cannot run a command. The
client then stores that token in its configuration file.

## Troubleshooting

A failed request comes back to the client as a JSON-RPC error with code `-32000`; its message
starts with the CLI's code.

| Code | Means | Do |
|---|---|---|
| `AUTH_REQUIRED` | The profile has no session | `kelta auth login --profile <profile>` |
| `SESSION_ENDED` | The session was signed out, revoked or expired | Sign in again; the running server picks it up |
| `TOKEN_INVALID` | kn-mcp refused the token | Sign in again, or mint a new token |
| `MCP_NOT_INSTALLED` | kn-mcp is not installed or is disabled on the tenant, or is too old to have the admin address | An administrator installs or upgrades it |
| `MCP_TIMEOUT` | No answer within `--timeout` | Retry, or raise `--timeout` |
| `PROFILE_REQUIRED` | `mcp install` with `KN_BASE_URL`/`KN_API_TOKEN` | Sign in and pass `--profile` |
| `CLIENT_CONFIG_INVALID` | The client's file is a link or not one JSON object | Merge the printed entry yourself |
| `CLIENT_NOT_FOUND` | The client's program is not on `PATH` | Install the client, or run the printed command |
