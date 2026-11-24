# kn-shell

Kelta Next shell (spec kn-dev `specs/p1/11-catalog-shell.md`): the single-page app that runs
every page from the seeded `ui-routes`, and its static image (unprivileged nginx). The edge
serves it on the Kelta origin.

Runtime values: `KELTA_AUTH_ISSUER_URI` (required, the issuer base) and `KN_SHELL_CLIENT_ID`
(default `kelta-platform`). The image listens on `:8080`.

Agent guide and commands: [`CLAUDE.md`](CLAUDE.md).

To preview Slate in one workspace, start the development shell with
`VITE_KN_SLATE_TENANT=<workspace-slug> pnpm dev`. The matching workspace’s app pages use
Slate with their existing theme colors. Setup, the portal, other workspaces and production
builds keep their standard appearance. Unset the variable and restart the dev server to return
to the default.
