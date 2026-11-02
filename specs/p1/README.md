# Phase 1 — Walking skeleton

Scope and gate: `ROADMAP.md` → Phases → Phase 1. Every slice below gets its spec from
[`../_template.md`](../_template.md) just before it is built (extractor ≠ implementer). Inventory
rows are the `target.phase: 1` rows of `inventory/features.yaml`.

**Gate:** `@contract` and every Phase 1 Kelta Next suite (spec
[p1/12](12-gate-run.md) → The gate cases: auth, collections, the wizard, fields, records, the
router goldens, the edge, identity, the platform probes), green twice in a row on **both**
topologies (all-in-one and split). **Passed 2026-11-02** (`gate.yml` run 41391314036): report
[`reports/p1-parity.md`](../../reports/p1-parity.md), tag `phase-1`.

| # | Slice | Repo | Inventory rows | Depends on | Spec |
|---|---|---|---|---|---|
| 01 | Workspace skeleton: bootstrap config, explicit wiring, health + graceful shutdown, all-in-one and split binaries, CI template, route-table snapshot test | kn-core, kn-sdk-rust, kn-dev | `platform-ops.health-shutdown` | — | [✅ Built](01-workspace-skeleton.md) |
| 02 | `kn-db`: `TenantTx`/`PlatformTx`, fail-closed platform role, per-tx timeouts, explicit tenant predicate, Kelta Next's own database and schema conventions, migrate job | kn-sdk-rust, kn-core, kn-dev | `core.storage.rls`, `core.storage.migrate-job` | 01 · spike a | [✅ Built](02-kn-db.md) |
| 03 | Kernel metamodel + core metadata package loader; metadata contract items 1, 2, 5, 6, 8 as framework (validators, generic CRUD, history, broadcast, provenance) | kn-core, kn-sdk-rust, kn-protocol, kn-dev | `core.metadata.system-collections-package`, `core.metadata.field-types`, `core.metadata.history` | 02, 05 | [✅ Built](03-kernel-metadata.md) |
| 04 | Settings service: definitions, values, precedence, cache + NATS invalidation | kn-core, kn-sdk-rust, kn-protocol, kn-dev | `core.settings.tenant-settings`, `core.settings.platform-properties` | 03, 05 | [✅ Built](04-settings.md) |
| 05 | Transactional outbox + `ConfigChanged` broadcast + record-change events | kn-sdk-rust, kn-core | `core.events.record-change-events`, `core.events.config-broadcast`, `core.events.subscription-infra` | 02 · spike j | [✅ Built](05-outbox-events.md) |
| 06 | Tenants, users, `/api/me` (security): tenant lifecycle, platform-admin grant, users, caller identity verifier | kn-core, kn-sdk-rust, kn-protocol, kn-dev | `core.tenancy.tenants`, `core.identity-data.users`, `core.identity-data.me` | 03, 04, 05 | [✅ Built](06-tenants-users-me.md) |
| 07 | Collections, fields (basic types), relationships, DDL + reconcile, wizard API | kn-core | `core.metadata.collections`, `core.metadata.collection-wizard`, `core.metadata.fields`, `core.metadata.relationships`, `core.storage.physical-ddl` | 03, 05 | [✅ Built](07-collections-fields.md) |
| 08 | JSON:API record CRUD, list query (filters, sort, pagination clamps), optimistic locking, error envelope, data-driven collection permissions (security: access stage); router goldens for CRUD | kn-core, kn-protocol, kn-sdk-rust | `core.query.record-crud`, `core.query.list-query`, `core.query.optimistic-locking`, `core.query.error-envelope` | 07 | [✅ Built](08-record-crud.md) |
| 09a | Identity core (security): OIDC auth code + PKCE, password login with today's form markup, test-only direct login behind a setting, bootstrap admin | kn-identity | `identity.oidc-provider`, `identity.password-login`, `identity.direct-login`, `identity.bootstrap-admin` | 06, 04, 05 | [🔵 Building — follow-ups](09a-identity-core.md) |
| 09b | Identity sessions (security): refresh-token rotation, sessions + sign-out revocation, password change | kn-identity | `identity.refresh-rotation`, `identity.sessions-signout`, `identity.password-change` | 09a, 04, 05, 06 · spike h | [✅ Built](09b-identity-sessions.md) |
| 10 | Edge (security): Pingora; tenant resolution, JWT auth (the PAT path is specified here and built in Phase 2), routing from the registry, Cedar route check, security headers | kn-edge | `edge.tenant-resolution`, `edge.jwt-auth`, `edge.routing`, `edge.route-authz`, `edge.security-headers` | 01, 04, 05, 06, 09a · spikes b, h, i | [🔵 Building — `kn` wiring](10-edge.md) |
| 11 | Catalog v0 + shell: runtime router fed by seeded `ui-routes` (read-only), login pages, setup hub, collection + record pages, resource browser, end-user shell | kn-sdk-web, kn-shell | `sdk.components`, `shell.routing`, `shell.login-pages`, `shell.setup-hub`, `shell.record-pages`, `shell.resource-browser`, `shell.end-user-shell` | 03, 04, 06, 07, 08, 09a, 09b, 10 | [🔵 Building — kn-shell#3, #4](11-catalog-shell.md) |
| 12 | Gate run: Phase 1 suites on both topologies, twice; parity report v1 | kn-dev, kn-acceptance (images: kn-core, kn-identity, kn-edge) | — | all | [✅ Built](12-gate-run.md) |

Security slices (06, 09a, 09b, 10) are never auto-merged and get the reviewer bot on the spec.
Slice 08's access stage (the permission hook and access hooks, kn-core authz paths) follows the
same rule: those code PRs need Craig's review and never auto-merge (spec 08 §8).
