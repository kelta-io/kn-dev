# Acceptance drafts — P1.01 workspace skeleton

Spec: [`../../specs/p1/01-workspace-skeleton.md`](../../specs/p1/01-workspace-skeleton.md).
Destination: kn-acceptance `platform/` (Phase 0 step 5). **None of these has run yet.** A draft
enters kn-acceptance only after it passes on today's Kelta, started from published images by
kn-acceptance's own compose file.

| File | Kind | Covers |
|---|---|---|
| `health.spec.ts` | Playwright `request` spec | R1, R2, R4–R9, C12–C15 |
| `shutdown-drain.sh` | bash + curl + compose | R11, R12, R13, C7, C8 |
| `bootstrap-refusal.sh` | bash + compose | R15, C1, C2 |
| `readiness-startup.sh` | bash + curl + compose | R11, C9, C10 (new-stack only) |

Every script prints one `PASS`, `FAIL`, `WARN` or `SKIP` line per case and exits non-zero if
any case failed. `STACK=kn` turns on the cases that check a deliberate change; with the default
`STACK=today` those cases are skipped.

## Running on today's stack

Run from a container on the kn-acceptance compose network, so service names resolve. Use the
compose project of that stack for `COMPOSE` (for example `docker compose -p kn-acc-today`).

`health.spec.ts`:

```bash
HEALTH_TARGETS="worker=http://kelta-worker:8080,auth=http://kelta-auth:8081,gateway=http://kelta-gateway:8080" \
HEALTH_DETAILS_EXEMPT=gateway \
ACTUATOR_OPEN_EXEMPT=worker \
INFO_PRIVATE_EXEMPT=auth \
HEALTH_BEARER_TOKEN="<access token from the suite's auth setup>" \
npx playwright test health.spec.ts
```

The three `*_EXEMPT` lists name today's known deviations, each a deliberate change in the spec:
the gateway shows component details (`show-details: always`, C12), the worker serves
`/actuator/metrics` to anyone (C13), and kelta-auth keeps `/actuator/info` behind a session
(C15). Add `ai=http://kelta-ai:8080` when the stack runs the `ai` profile. The stack must be
fully healthy: the aggregate case expects `200`.

`shutdown-drain.sh` (stops and restarts one service; run it last or alone):

```bash
SERVICE=kelta-worker BASE_URL=http://kelta-worker:8080 DEADLINE_SECONDS=30 ./shutdown-drain.sh
SERVICE=kelta-gateway BASE_URL=http://kelta-gateway:8080 DEADLINE_SECONDS=30 ./shutdown-drain.sh
```

For a stronger in-flight check, point `LOAD_PATH` at a slower authenticated read, for example
`LOAD_PATH=/default/api/collections` with `LOAD_AUTH="Bearer <token>"` against the gateway.
Today a connection reset at listener close is a warning, not a failure (see the script header).

`bootstrap-refusal.sh` (starts throwaway containers; the running stack is untouched):

```bash
SERVICE=kelta-worker ./bootstrap-refusal.sh
```

`readiness-startup.sh` skips on today's stack: today's worker crashes when Postgres is down at
boot, or becomes ready with an empty registry (spec C9, C10).

## Running on the new stack

Same commands with `STACK=kn`, the new service names and no exemptions:

```bash
STACK=kn HEALTH_TARGETS="core=http://kn-core:8080" npx playwright test health.spec.ts
STACK=kn SERVICE=kn-core BASE_URL=http://kn-core:8080 ./shutdown-drain.sh
STACK=kn SERVICE=kn-core ./bootstrap-refusal.sh
STACK=kn SERVICE=kn-core BASE_URL=http://kn-core:8080 DB_SERVICE=postgres ./readiness-startup.sh
```

Run each once per topology: split (`kn-core`, later `kn-identity`, `kn-edge`) and all-in-one
(`kn`). With `STACK=kn` the `*_EXEMPT` lists are ignored.
