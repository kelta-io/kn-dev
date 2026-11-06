# Acceptance drafts — P8.01 (tenant database)

Spec: [`../../specs/p8/01-tenant-database.md`](../../specs/p8/01-tenant-database.md) §6.

None has run, and none can until the slice is built: there is no route, no overlay and no stub yet.
They live here so they stay out of the frozen Phase 2 case counts. With the build they move to
`acceptance/tenant-database/`, tagged `forSlice('p8/01')`.

The suite needs a compose overlay with:

- `tenant-pg`: Postgres 15 with TLS from a test CA, set up by `scripts/tenant-database-init.sql`.
- `tenant-pg-2`: a second such server, for a healthy external tenant.
- `tenant-pg-old`: Postgres 14, the same way.
- `hostile-pg`: a stub that speaks just enough of the protocol to ask for a cleartext password,
  stall, flood, or serve a certificate for another name.
- `nats.ts`, which reads a message from the stream through the published NATS port.
- `db.external.allowed-cidrs` naming the overlay's network only.

Env: `API_BASE`, `PLATFORM_SLUG`, `PLATFORM_TOKEN` (a platform admin), `ADMIN_TOKEN` (the admin of a
tenant created on `tenant-pg`), `SECOND_TENANT_ADMIN_TOKEN` (a tenant with no database),
`THIRD_TENANT_ADMIN_TOKEN` (a tenant on `tenant-pg-2`), `NO_GRANT_TOKEN` (no read grant on `widgets`),
`TENANT_ID`, `SECOND_TENANT_ID`, `TENANT_PG_HOST`, `HOSTILE_PG_HOST`, `HOSTILE_PG_ADMIN` and
`CREDENTIAL_PASSWORD`. `support.ts` wraps
JSON:API calls and the stack's `docker compose` control.

| File | Spec rules |
|---|---|
| `tenant-database.spec.ts` | R1–R6, R8–R11, R39 |
| `egress.spec.ts` | R20–R22, R36 |
| `failure.spec.ts` | R15, R27–R29, R31, R45 |
| `relay.spec.ts` | R33–R35 |
