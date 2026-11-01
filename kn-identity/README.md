# kn-identity

Kelta Next identity (spec p1/09a): the per-tenant OpenID Connect provider (authorization code
with PKCE), password sign-in, claim links, test-only direct login, and the bootstrap admin
commands. A security repo: every change needs a human review.

- `crates/kn-identity`: the service (`service()`) and the split binary `kn-identity`
  (`serve`, `migrate`).
- `crates/kn-identity-admin`: `kn bootstrap` and `kn identity-client-secret`, linked only by
  the all-in-one `kn` binary in kn-dev.

Agent guide and test commands: [`CLAUDE.md`](CLAUDE.md). Deep dives: [`.claude/docs/`](.claude/docs/).
