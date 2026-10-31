# Acceptance drafts — P1.04 settings service

Spec: [`../../specs/p1/04-settings.md`](../../specs/p1/04-settings.md). Destination: kn-acceptance
`platform/` (Phase 0 step 5). **None of these has run yet.** A draft enters kn-acceptance only
after it passes on today's Kelta, started from published images by kn-acceptance's own compose
file. The new-stack-only cases enter with the slice that makes them pass.

| File | Kind | Covers | Today's stack |
|---|---|---|---|
| `support.ts` | shared environment and helpers | — | — |
| `tenant-settings.spec.ts` | Playwright `request` spec | R1, R2, R3, R4, C7 | should pass; the R1 case needs `ALLOW_MUTATION=1` and a platform admin; C7 is new-stack only |
| `tier-precedence.spec.ts` | Playwright `request` spec | R2, R5, R6, R7, R9, R11 | should pass; the R7 case needs `ALLOW_MUTATION=1`. On the new stack it runs from Phase 2 (`KN_PHASE=2`) |
| `settings-api.spec.ts` | Playwright `request` spec | R1–R4, R6, R7, R9, R10, R12, R13, C2–C8, C13, C14, C18–C20 | new-stack only; `SHOW_TODAY=1` shows the expected failures |
| `settings-propagation.sh` | bash + curl + jq | R8, R9, C10, C16 | should pass with `ALLOW_MUTATION=1` and two worker replicas |

Every Playwright case reports pass, fail or skip; every script line is one `PASS`, `FAIL`, `WARN`
or `SKIP`, and the script exits non-zero only on `FAIL`. `STACK=kn` turns on the cases that check
a deliberate change; with the default `STACK=today` those cases are skipped.

## Accounts

The drafts need these callers. Today's stack seeds the profiles; the suite's auth setup signs
each one in and passes its access token.

| Variable | Who | Why |
|---|---|---|
| `ADMIN_TOKEN` | a tenant A user with the System Administrator profile | `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_USERS`; not `MANAGE_TENANTS` (spec Terms, platform admin) |
| `MEMBER_TOKEN` (+ `MEMBER_USER_ID`, `MEMBER_PROFILE_ID`) | a tenant A user with the Standard User profile | the "caller without the permission" of R2, and the user and profile scopes |
| `PLATFORM_BASE_URL`, `PLATFORM_TOKEN` | a system-tenant user whose profile grants `MANAGE_TENANTS` | tier writes today; platform and tier values on the new stack |
| `PORTAL_TOKEN` | a tenant A portal user | R13 |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | a tenant B admin | the cross-tenant cases of R4 |

Tenant A must not be the system tenant. Optional callers that are missing make their cases skip.

## Running on today's stack

Run from a container on the kn-acceptance compose network, so service names resolve.

```bash
export API_BASE_URL=http://kelta-gateway:8080/<tenant A slug>
export ADMIN_TOKEN=<tenant A admin token> MEMBER_TOKEN=<tenant A standard user token>
export PLATFORM_BASE_URL=http://kelta-gateway:8080/<system tenant slug> PLATFORM_TOKEN=<platform admin token>
export TENANT_B_BASE_URL=http://kelta-gateway:8080/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>  # optional
export PORTAL_TOKEN=<tenant A portal user token>                                                       # optional
npx playwright test tenant-settings.spec.ts tier-precedence.spec.ts
ALLOW_MUTATION=1 npx playwright test tenant-settings.spec.ts tier-precedence.spec.ts   # throwaway stack only
SHOW_TODAY=1 npx playwright test settings-api.spec.ts                                   # optional: expected failures
```

`ALLOW_MUTATION=1` changes the system tenant's settings bag and governor limits, then restores
them. Other suites that run at the same time can see the change, so use it only on a stack that
nothing else is using.

`settings-propagation.sh` needs two worker replicas (`docker compose up --scale kelta-worker=2`)
and talks to each one directly. The worker trusts the gateway's forwarded identity headers, and
the governor-limits permission check reads the profile from `X-User-Profile-Id`
(`kelta-worker/src/main/java/io/kelta/worker/service/CerbosPermissionResolver.java:24-26`), so
put the platform admin's headers in the file:

```bash
cat > /tmp/p104-headers <<'EOF'
X-Tenant-ID: <system tenant id>
X-Tenant-Slug: <system tenant slug>
X-Forwarded-User: <platform admin email>
X-User-Id: <platform admin user id>
X-User-Type: INTERNAL
X-User-Profile-Id: <platform admin profile id>
EOF
ALLOW_MUTATION=1 TENANT_ID=<system tenant id> \
POD_URLS=http://<worker replica 1>:8080,http://<worker replica 2>:8080 \
POD_HEADERS_FILE=/tmp/p104-headers ./settings-propagation.sh
```

If the worker wants more headers for the same request, copy what the gateway sends for the
platform admin's token. Today a governor-limits write evicts the writing pod's cache and
broadcasts `kelta.config.feature.changed.<tenantId>`, which every worker consumes; the case
checks that the other replica's cached limits change within `BUDGET_MS` (default 1000).

## Running on the new stack

Same variables, the new service names, `STACK=kn`:

```bash
export STACK=kn API_BASE_URL=http://kn-edge:8080/<tenant A slug>   # split topology; all-in-one: http://kn:8080/<slug>
export MEMBER_USER_ID=<id> MEMBER_PROFILE_ID=<id>
npx playwright test tenant-settings.spec.ts settings-api.spec.ts
ALLOW_MUTATION=1 npx playwright test settings-api.spec.ts           # adds the platform and tier cases
KN_PHASE=2 npx playwright test tier-precedence.spec.ts settings-api.spec.ts   # from Phase 2

cat > /tmp/p104-kn-headers <<'EOF'
Authorization: Bearer <tenant A admin token>
EOF
STACK=kn POD_URLS=http://<kn-core replica 1>:8080/<tenant A slug>,http://<kn-core replica 2>:8080/<tenant A slug> \
POD_HEADERS_FILE=/tmp/p104-kn-headers ./settings-propagation.sh
```

Run each once per topology: split (`kn-core` replicas behind `kn-edge`) and all-in-one (`kn`).
How a replica is addressed directly with a tenant prefix is the slice 10 edge contract; adjust
`POD_URLS` to it. On the new stack the propagation case also checks the delete, and the slowest
of `ROUNDS` rounds must stay within the spec's 1 s budget (spec §1 Latency budget, C16).
