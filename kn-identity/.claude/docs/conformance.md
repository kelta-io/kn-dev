# OpenID conformance (spec Q2)

The OpenID Foundation conformance suite runs the Basic OP plan (code flow, `client_secret_basic`)
against one tenant's issuer on the test stack (spec §6): the all-in-one `kn` image (core and
identity) on Postgres 15 and NATS 2.11, `kn migrate`, `kn bootstrap` with
`KELTA_BOOTSTRAP_ADMIN_PASSWORD`, and the test edge in front.

Setup:

1. Add the suite's confidential clients to `identity.clients` (redirect rule `exact`, the
   suite's callback URIs).
2. For each client, `kn identity-client-secret <clientId> --out <path>`; hand the file's content
   to the suite's config. The secret is never printed.
3. Run the suite image (pinned by digest) with the runner (pinned by commit) and the plan
   config; keep the logs as the job's artifact.

The CI job and the test edge (`tools/test-edge`) are follow-ups of the 09a build; until they
land the plan runs by hand on the compose test stack.
