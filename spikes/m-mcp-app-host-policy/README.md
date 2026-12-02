# MCP Apps host-policy spike (spec p8/08 R6a)

A zero-dependency MCP server whose two Views report what an MCP Apps host applies to them: the CSP
the View's document gets, what the sandbox allows, whether `WebAssembly.compile` succeeds, and
whether `data:` fonts load. The record of each run goes in
[`specs/p8/08-mcp-view-app.md`](../../specs/p8/08-mcp-view-app.md) §10. Re-run it when a host
changes: CI only replays a recorded policy (R23).

It is test tooling, not kn-mcp: it reads nothing from Kelta, holds no tenant data and needs no
sign-in. It sends the same `_meta.ui` as the view app will (R6: empty domain lists,
`prefersBorder`).

| Tool | What |
|---|---|
| `spike_small` | a View that compiles and calls a 1 KiB WASM module (13 KB of HTML) |
| `spike_core` | the same View plus `kn-ui-core`'s committed WASM inline as base64 (about 4.2 MB, the size of the real view app) |
| `spike_report` | app-only (`visibility: ["app"]`): the View sends its findings here |

Each report lands in `spikes/m-mcp-app-host-policy/reports/` (git-ignored, or `--out <dir>`) as
`report-<variant>-<time>.json`, and on stderr. The View also shows a summary and the full JSON, so
a run that cannot reach `spike_report` can still be copied by hand.

## Run it

Stand-in host (checks the probe itself; it is **not** a record of a real host):

```bash
node spikes/m-mcp-app-host-policy/server.mjs --http 8787
```

then open `http://127.0.0.1:8787/host?variant=core&csp=default` (or `csp=wasm`, `csp=none`).

### Claude Desktop (a local server)

1. Add the server to `~/Library/Application Support/Claude/claude_desktop_config.json`, with the
   absolute path of your checkout:

   ```json
   { "mcpServers": { "kn-mcp-app-spike": { "command": "node", "args": ["<checkout>/spikes/m-mcp-app-host-policy/server.mjs"] } } }
   ```

2. Quit and reopen Claude Desktop. In a new chat, ask: *"Run the small MCP Apps probe"*, then
   *"Run the core MCP Apps probe"*.
3. The reports are in `<checkout>/spikes/m-mcp-app-host-policy/reports/`. If no View appears, note what
   the chat shows instead (the text result, an error).
4. The iframe attributes are not readable from inside the View. With developer mode on
   (Help → Troubleshooting → Enable Developer Mode), open the developer tools on the chat window,
   find the View's `<iframe>` (there may be a proxy iframe with the View's iframe inside it), and
   copy its `sandbox` and `allow` attributes, and the document's CSP if a response header or
   `<meta>` carries one.

### claude.ai (a remote HTTPS server)

claude.ai reaches only a public HTTPS URL, so run the HTTP mode and put an HTTPS tunnel in front
of it. A quick tunnel needs no account:

```bash
node spikes/m-mcp-app-host-policy/server.mjs --http 8787
```

```bash
cloudflared tunnel --url http://127.0.0.1:8787
```

1. In claude.ai: Settings → Connectors → Add custom connector, URL `https://<tunnel host>/mcp`
   (no OAuth: the spike needs no sign-in).
2. Enable it in a new chat and run both probes as above.
3. The reports are in `spikes/m-mcp-app-host-policy/reports/` on the machine running the server.
4. In the browser's developer tools, find the View's `<iframe>` and copy its `sandbox` and `allow`
   attributes, and the CSP from the frame document's response headers (Network tab) or `<meta>`.
5. Remove the connector and stop the tunnel when done. Name the tunnel host only in the PR, never
   in the repo (rule 0).
