# ops — Homelab staging: the Phase 1 platform, split topology, in Kubernetes

> **Status:** 🔵 Building (deployed before review, at Craig's request, 2026-11-02). Craig reviews
> this spec after the fact; every design call is listed in §5. Since 2026-12-02 staging runs on
> the cluster's shared Postgres and Mailpit (Craig's call); NATS (C9) and kn-files' store (C11)
> stay its own. Since 2026-12-02 staging is public on the internet (Craig's call, §5 Q2): MCP
> clients whose connectors run in their vendor's cloud (spec p8/07, p8/08) must reach it.
> **Repos:** kn-dev (this spec, `.github/workflows/staging-mirror.yml`); homelab-argo (the
> `kelta-next-staging/` app: manifests, sealed secrets, hostnames, the pin script).
> **Reference:** no behavior is ported. The shape is the split stack's (`compose.split.yaml`,
> spec p1/12 → The split topology).

## 1. Scope

Run `distribution.yaml`'s platform as a **staging** environment on the homelab cluster, in the
split topology: one Deployment per binary, the migrate steps and `kn bootstrap` as Jobs, behind
the cluster's ingress with TLS. Staging only: no real tenant and no real data; production keeps
running today's Kelta. It is where the Phase 7 "staging hostname" e2e runs will point later
(ROADMAP → Phase 7), and it closes the deploy half of ROADMAP Phase 0 item 2 (registry project
and pull robot, CNPG database, DNS-01 certificates, sealed secrets).

No inventory row changes: staging adds no behavior. Concrete host names, addresses and emails
live only in homelab-argo (rule 0).

## 2. What staging runs

| # | Piece | Shape |
|---|---|---|
| S1 | Argo CD app | A new app, separate from the Phase 0 `kelta-next` app (the `prod-clone` cluster), in its own namespace. |
| S2 | Database | The cluster's shared CNPG cluster (homelab-argo `postgres/`): PostgreSQL 18, three instances, WAL and base backups to the cluster's Garage. Spec p1/02's role contract as kn-core `docs/schema.md` → CNPG gives it: managed roles `kn_platform` (NOLOGIN, BYPASSRLS) and `kn_app` (LOGIN, NOINHERIT, member of `kn_platform`, password from a sealed basic-auth secret) in `postgres/cluster.yaml`, and a `Database` resource `kelta_next` owned by `kn_platform` with collation and ctype `C` from `template0` (`postgres/database-kelta-next.yaml`). No migration creates a role. The cluster sets `log_parameter_max_length` and `log_parameter_max_length_on_error` to `0` for every database on it (spec p2/32 C22). The DSN names the shared cluster's read-write Service. |
| S3 | NATS | Staging's own, not the cluster's (C9): a StatefulSet of `distribution.yaml`'s NATS 2.11 image with JetStream on a PVC, reachable only from the namespace. |
| S4 | Schema and first tenant | Argo `Sync` hook Jobs in order: kn-core `migrate` (wave 1), kn-identity `migrate` (wave 2), `kn bootstrap` from the all-in-one image (wave 3). Each reruns on every sync; each is idempotent. The serving Deployments come after them (waves 4–6), so an upgrade migrates before it rolls. |
| S5 | Services | kn-core ×2, kn-identity (internal listener 8081 for the edge's JWKS), kn-edge (the only pod the ingress reaches), kn-shell. Readiness `GET /actuator/health/readiness`, liveness `GET /actuator/health/liveness` on 8080; the shell's on `GET /ui/shell/config.json`. Every pod has `enableServiceLinks: false`: Kubernetes would otherwise inject `KN_CORE_PORT`, `KN_EDGE_SERVICE_HOST`, … and the services refuse unknown `KN_*` names (rule 6). |
| S6 | Origins | Two origins of one site, as split D2: the app origin and the issuer base on its own subdomain with an empty path (`KELTA_AUTH_ISSUER_URI`). One certificate covers both, from the cluster's DNS-01 issuer. |
| S7 | Exposure | Public (Craig, 2026-12-02): the app and issuer routes carry no IP allow-list, so any client on the internet reaches the edge, and the edge's own authentication and rate limits are the gate. The ingress sees real client addresses (its Service keeps the client address). The edge runs with `KN_EDGE_PUBLIC_SCHEME=https` and PROXY `off`. Staging still holds no real tenant and no real data. |
| S8 | Secrets | Generated fresh for staging, never the dev values; sealed with kubeseal, namespace-scoped; never printed: the `kn_app` password, `KELTA_ENCRYPTION_KEY`, `KN_INTERNAL_TOKEN`, identity's `JWK_SET` (RSA 3072, `kid` named for staging) and `KN_IDENTITY_HASH_KEY`, the edge's P-256 signing key (a mounted file, `KN_EDGE_ASSERTION_SIGNING_KEY_FILE`), the bootstrap admin's email and password. The edge key's public half is `KN_ASSERTION_PUBLIC_KEYS` for core and identity, in a ConfigMap: it is not a secret. |
| S9 | First admin | `kn bootstrap` with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` and `KN_BOOTSTRAP_ADMIN_EMAIL` from the sealed secret: stored with `force_change`, so the admin changes it at the first sign-in. The first sign-in is the admin's own: `scripts/stack-origin.sh` run by the admin against the staging origins (`STACK_ORIGIN`, `ISSUER`, `NEW_PASSWORD`) adds the app origin to the SPA client and to `identity.cors.allowed-origins` in the same step. Nothing automated signs the admin in. |
| S10 | Images | The GHCR packages are private and the cluster has no GHCR credential. `staging-mirror.yml` (kn-dev) copies every service image `distribution.yaml` pins into the homelab registry's private `kn` project with `crane copy`, which keeps the digest; it runs on each push to `main` that changes `distribution.yaml`, and on demand. Its job token reads GHCR (`packages: read`); a push robot writes. The cluster pulls with a separate pull robot. The manifests pin the same digests as `distribution.yaml`. |
| S11 | Upgrades | **Every green main commit deploys** (Craig, 2026-12-02). `staging-deploy.yml` (kn-dev) runs after `ci` passes on a push to `main`: it copies that commit's `ghcr.io/kelta-io/<image>:<commit>` images (each kn-dev image, `monorepo/affects.toml` `[images.*]`, that the app pins from the registry's `kn` project) with `crane copy`, checks each digest, writes the digests into the app's kustomization (`images:`) and the commit into `deployed-commit` beside it, and pushes to homelab-argo's default branch with a write deploy key (`KN_STAGING_DEPLOY_KEY`; `vars.KN_STAGING_DEPLOY_REPO`, `vars.KN_STAGING_DEPLOY_PATH`). A run whose commit is not ahead of `deployed-commit` changes nothing, so a late older run never rolls staging back. Argo's sync then runs S4's Jobs and rolls the Deployments. Other pins (NATS, module images) still come from `distribution.yaml` through `staging-mirror` and homelab-argo's pin script; a dispatch of `staging-deploy` redeploys main's head or a given main commit. |
| S12 | Observability | Every service exports traces and metrics over OTLP/HTTP (`OTEL_EXPORTER_OTLP_ENDPOINT`, kn-telemetry) to the cluster's collector, with `OTEL_SERVICE_NAME` set per service; logs go to stdout, which the node agents already ship. |
| S13 | Network policy | Ingress to every pod only from the namespace; the edge also from the ingress controller's namespace. No database runs in the namespace. The files store also from the ingress controller's namespace (S15). Egress stays open (DNS, the API server, the shared database, the registry, the collector), except kn-notify's: DNS, kn-core, NATS, the shared database, the shared Mailpit's SMTP port and the collector, so no mail leaves the cluster. |
| S14 | Mail | kn-notify sends to the cluster's shared Mailpit (settings `notify.smtp.host` and port), a sink: nothing is delivered outside. |
| S15 | Files store | Staging's own MinIO, not the cluster's Garage (C11): a Deployment on a PVC in the namespace, a Sync hook Job that creates the bucket `kn-files` and a key scoped to it, region `us-east-1`, path-style addressing; the key held only in the vault credential that `files.store.credential` names. Presigned links use a LAN-only route of their own to it (an IP allow-list on that route), the `files.store.public-endpoint` setting. It passes all five checks of kn-files' store self-test. |

**Phase 5: the CLI (spec p5/19).** The `kn-cli` Deployment runs the pinned kn-cli image
(unprivileged nginx on 8080, read-only root, `/tmp` emptyDir) with `KELTA_AUTH_ISSUER_URI` and an
optional `KN_CLI_CLIENT_ID` (default `kelta-cli`); its readiness and liveness are
`GET /cli/config.json`. The edge gets `KN_CLI_URL` to its Service. The seeded `kelta-cli` client
now has refresh tokens (C11): an install whose stored `identity.clients` overrides the seed keeps
its value, so set `refreshTokens: true` on its `kelta-cli` entry (access token 900 s) when the
Phase 5 pin reaches staging.

## 3. Deliberate choices

| # | Choice | Why |
|---|---|---|
| C1 | Its own namespace and Argo app, not the `kelta-next` namespace | The Phase 0 `prod-clone` cluster holds a full copy of production, and its NetworkPolicy admits every pod of its namespace. Staging pods there could open a connection to it. A separate namespace keeps them out without touching `prod-clone`, and a separate app means a staging sync can never prune or disturb it. |
| C2 | The cluster's shared Postgres and Mailpit, not staging's own | One database cluster to run, upgrade and back up instead of two: staging gets the shared cluster's three instances and its backups for free. Isolation is a database and roles of staging's own, not a cluster. Staging still holds no real data; a rebuild is `kn migrate` + `kn bootstrap`. |
| C3 | No PgBouncer | The split stack has none; kn-db works direct and through transaction-mode PgBouncer alike. Add it when connection counts call for it. |
| C4 | HTTP ingress, PROXY off | `KN_EDGE_PROXY_PROTOCOL=required` refuses every connection until the runtime setting `edge.proxy-protocol.trusted-senders` lists the ingress, and only a platform admin can set it: a chicken-and-egg on a fresh install. The ingress terminates TLS and forwards HTTP; the edge sees the ingress pod as the client until `edge.trusted-proxies` lists the pod network (§5 Q4). |
| C5 | Public, not LAN-only (Craig, 2026-12-02) | Claude's connectors, on the desktop and the web, reach a remote MCP server and its OAuth endpoints from Anthropic's cloud, not from the user's machine, so a LAN-only staging cannot test spec p8/07's sign-in or p8/08's view app. Allow-listing one vendor's ranges would need updating per vendor and per range change. Staging holds no real data, and the edge authenticates every API call. Before, an allow-list on the route kept it LAN-only (the homelab's wildcard DNS sends every name to the public address, so DNS could not). |
| C6 | Sync hooks, not PreSync | A PreSync hook runs before NATS exists on the first sync. Sync-phase hooks in waves after it run in order on every sync. The migrate Jobs retry (`backoffLimit`) instead of waiting for their dependencies: the shared database is another app's, so wave order cannot wait for it. |
| C7 | Images mirrored, not pulled from GHCR | A GHCR pull credential needs a personal token with `read:packages`; the mirror needs none, and the homelab registry keeps working if GHCR is unreachable. |
| C8 | Main deploys by a pushed pin, not an in-cluster image updater | The cluster cannot read GHCR (C7), so something outside it must copy the images anyway; the job that copies them knows the exact digests and writes them to git, so what staging runs is always a commit in homelab-argo, and a rollback is a revert. An updater watching the registry's `kn` project would add a controller and a write credential in the cluster, and pick tags by pattern. |
| C9 | Staging's own NATS, not the cluster's (Craig, 2026-12-02) | The shared NATS (2.10, no auth, one account) holds today's Kelta production streams `KELTA_RECORDS` and `KELTA_EVENTS`, names `kn-core migrate` also creates: on the shared server staging would write into production's streams. Moving to it needs an account of staging's own there and 2.11 (`distribution.yaml`'s) first. |
| C10 | PostgreSQL 18 here, 15 in the gate | The shared cluster runs 18; the gate and `distribution.yaml`'s infrastructure major are 15. Every migrate Job passed on 18. Staging is therefore no evidence for 15, and the gate none for 18, until the two majors agree. |
| C11 | Staging's own MinIO as kn-files' store, not the cluster's Garage (2026-12-02) | Garage ignores `If-None-Match: *` on PutObject: a second conditional PUT is accepted (seen on v1.0.1, v1.3.1 and v2.6.0). kn-files' store self-test refuses such a store (`kn-files/crates/kn-files/src/store/selftest.rs`, `Unsafe::IgnoresCondition`) with `FILES_STORE_UNSAFE`, and every files route answers `424`. Garage cannot be kn-files' store until it honours conditional PUT. |

## 4. Not done

| What | Why |
|---|---|
| Full upgrade automation (a bot PR on every pin) | the pin script is enough at one pin a week; automate when it is not |
| `KN_EDGE_PROXY_PROTOCOL=required` behind a TCP route | C4; the edge's PROXY handling is covered by kn-edge's tests |

## 5. Open questions

Recommendations, decided as recommended so the deploy could go ahead; Craig may overturn any.

1. **Hostnames.** Recommend an app origin and its `auth.` subdomain under the homelab domain, not
   under the product domain: staging must never look like production to a tenant.
2. **Exposure.** Recommended LAN-only until a tenant's e2e had to reach staging from outside
   (Phase 7), then drop the allow-list and rely on the edge's own rate limits. **Decided (Craig,
   2026-12-02):** public now, so cloud-hosted MCP clients can test p8/07 and p8/08 (C5, S7).
   Q4 matters more once public: until `edge.trusted-proxies` lists the pod network, every outside
   client shares the ingress pod's address in the rate limits and the audit.
3. **First admin.** Recommend the admin signs in first themselves, through `stack-origin.sh`,
   so no automation ever holds the admin's working password.
4. **Client addresses.** Recommend the admin sets `edge.trusted-proxies` to the pod network after
   the first sign-in, so audit and rate limits see the real client.

## 6. Test map

Staging is checked by hand after each deploy (homelab-argo `kelta-next-staging/README.md` →
Verify):

| Check | How |
|---|---|
| V1 every pod Ready, no pod of an old ReplicaSet | `kubectl get pods`, `kubectl rollout status` |
| V2 the edge answers through the ingress with a valid certificate | `curl` the app origin |
| V3 readiness `200` | `GET /actuator/health/readiness` on the app origin |
| V4 OIDC discovery on the issuer origin | `GET <issuer>/<slug>/.well-known/openid-configuration`, `issuer` equals the request's base |
| V5 the shell loads | `GET /<slug>/` answers the shell's HTML |
| V6 a JSON:API list with a token | a second tenant, bootstrapped for the check (its admin is not the platform admin): code flow with the CLI client, the forced password change, then a list call |
| V7 reachable from outside the LAN | `GET /actuator/health/readiness` on the app origin from a non-LAN address answers `200`; an unauthenticated `GET /<slug>/api/me` from there answers the edge's `401`, not the ingress's `403` |
| V8 a record change reaches a subscribed socket through the ingress (spec p2/02) | with V6's token: open `wss://<app origin>/<slug>/ws/realtime` with the subprotocols `kn.realtime.v1` and `kn.bearer.<token>`, subscribe a collection, create a record, receive `record.changed`; the socket stays open for 90 s (pings cross the ingress) |
| V9 an API send reaches the shared Mailpit (spec p2/07) | with V6's token: `POST /<slug>/api/notify/email-messages` of a package template to an `example.com` address; the message reaches `SENT` and the cluster's Mailpit holds the mail; nothing leaves the cluster (S13: kn-notify's egress) |
| V10 members never load setup code (spec p2/09a) | as V6's second-tenant member (a user without a setup permission): open `/<slug>/app/home` with the browser's network log; no request goes under `/ui/setup/`. As an admin, open `/<slug>/setup`: `/ui/setup/ui-manifest.json` answers `no-cache`, the hub renders, and the CSP's `script-src` holds one `'sha256-…'` |
| V11 the sample tree applies through git and stays in sync (spec p2/37 R21) | `config-staging.yml` (a caller of `config.yml`, base URL and PAT from repository configuration) applies `samples/staging-tree/` to staging's sample tenant on each pin, then `drift` plans an empty diff; the sample tenant's `config.managed-by-git` is `block`, so a user's config write there answers `403 CONFIG_MANAGED_BY_GIT` |

## 7. Contracts touched

None.

## 8. Docs to update

`.claude/docs/stacks.md` → Split stack (what the homelab app is); `compose.split.yaml`'s header; this status
line; homelab-argo `kelta-next-staging/README.md`.


## Unreleased source-candidate previews

An explicitly requested staging preview can use exact source commits without new version tags
or changing the released `distribution.yaml`. Dispatch the distribution workflow on main with
its closed `candidate_request` and `mirror_to_staging: true`. The existing authoritative source,
CI, artifact, Cargo/Node/WASM and immutable-image checks run first. The copy planner requires
the freshly retained four-member packet, exact workflow/run binding and unchanged hashes;
only the six first-party images at their verified digests can be copied. Destination digests
are checked after copying. Registry credentials are confined to a temporary auth directory.

Then update the homelab staging manifest pins from that exact candidate, include required
service/migration wiring, validate and merge its PR, and verify Argo sync and actual served
versions. A preview is not a released distribution or evidence that the Phase 2 integration
gate passed. Record known runtime limitations alongside its exact source/proof identity.
