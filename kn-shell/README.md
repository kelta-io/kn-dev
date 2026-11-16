# kn-shell

Kelta Next shell (spec kn-dev `specs/p1/11-catalog-shell.md`): the single-page app that runs
every page from the seeded `ui-routes`, and its static image (unprivileged nginx). The edge
serves it on the Kelta origin.

Runtime values: `KELTA_AUTH_ISSUER_URI` (required, the issuer base) and `KN_SHELL_CLIENT_ID`
(default `kelta-platform`). The image listens on `:8080`.

Agent guide and commands: [`CLAUDE.md`](CLAUDE.md).
