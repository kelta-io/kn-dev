# kn-edge

Kelta Next edge (spec p1/10): the one public entry point. It resolves the tenant from the slug,
matches the route table that packages declare, checks the access token, reads the principal,
runs the Cedar route check, signs `Kn-Assertion` and forwards to kn-core, kn-identity or
kn-shell. A security repo: every change needs a human review.

- `crates/kn-edge-core`: the whole request pipeline, the registries and the startup tasks. It
  has no Pingora dependency and is tested without a socket.
- `crates/kn-edge`: the Pingora adapter (listeners, PROXY, deadlines, the upstream pool) and
  the split binary. Pingora comes from the fork `kelta-io/pingora` ([`docs/pingora.md`](docs/pingora.md)).

Agent guide, the seam between the two crates and the test commands: [`CLAUDE.md`](CLAUDE.md).
The route table: [`docs/routes.md`](docs/routes.md).
