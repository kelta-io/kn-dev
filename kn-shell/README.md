# kn-shell

Kelta Next shell (spec kn-dev `specs/p1/11-catalog-shell.md`): the single-page app that runs
every page from the seeded `ui-routes`, and its static image (unprivileged nginx). The edge
serves it on the Kelta origin.

Runtime values: `KELTA_AUTH_ISSUER_URI` (required, the issuer base) and `KN_SHELL_CLIENT_ID`
(default `kelta-platform`). The image listens on `:8080`.

Agent guide and commands: [`CLAUDE.md`](CLAUDE.md).

Every page uses one frame, Ledger's (kn-dev spec ops/ui-ledger R21). The old **App appearance**
setting (`ui.theme.appearance`) is deprecated: a stored `slate` is accepted and draws the same
frame, and a later release clears it (C3). Color mode and density stay each user's choice.
