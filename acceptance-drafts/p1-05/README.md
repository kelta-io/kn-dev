# Acceptance drafts — P1.05 outbox, config broadcast and record-change events

Spec: [`../../specs/p1/05-outbox-events.md`](../../specs/p1/05-outbox-events.md). Destination:
kn-acceptance `platform/` (Phase 0 step 5). **None of these has run yet.** A draft enters
kn-acceptance only after it passes on today's Kelta, started from published images by
kn-acceptance's own compose file. The new-stack-only cases enter with the slice that makes them
pass.

The drafts write over HTTP and read the resulting messages straight from NATS JetStream with
ordered consumers, the way an external consumer of the public streams does. They never publish
to NATS and leave no durable consumer behind. On kn the HTTP parts need slices 06, 07, 08, 09a
and 10, so they first run at the Phase 1 gate; `streams.spec.ts` can run as soon as
`kn-core migrate` provisions the streams.

| File | Kind | Covers | Today's stack |
|---|---|---|---|
| `support.ts` | shared environment, HTTP, NATS and fault-command helpers | — | — |
| `record-events.spec.ts` | Playwright `request` spec + NATS reader | R1–R11, R27, R28; C4, C7, C8, C9, C10 (slim half) | R rows should pass; the oversized case needs `LARGE_EVENT=1`, the cross-tenant case tenant B; C4, C7, C8, C9 are new-stack only |
| `lost-event.spec.ts` | Playwright `request` spec + NATS reader + fault commands | R26; C1, C2, C3, C5; the search part of the lost-event check | the steady-state case should pass; the writer-kill and NATS-outage cases are new-stack only (`SHOW_TODAY=1` shows today); the search case needs `SEARCH_CHECK=1` and should pass |
| `streams.spec.ts` | NATS stream reads only | R13, R14; C15, C16, C21 | R rows should pass; the `KN_CONFIG` case is new-stack only |
| `config-events.spec.ts` | Playwright `request` spec + NATS reader | C16 (with C2, C9 for config events) | new-stack only (today has no `KN_CONFIG`) |

Every Playwright case reports pass, fail or skip. `STACK=kn` turns on the cases that check a
deliberate change; with the default `STACK=today` they are skipped. `SHOW_TODAY=1` runs them on
today's stack too, to show the behavior each change replaces (expect failures; never in CI).
The load cases record their outcome counts as Playwright annotations.

Every case makes its own fixture collection with a random name (`acc_p105_…`) and deletes it at
the end. Because the fixture's subject is unique, the record-event reads see only the case's own
writes. Two config-event checks cannot filter by id (a refused create has none), so **tenant A
must have no other writer while the suite runs**.

## Dependencies

kn-acceptance's `package.json` needs `@playwright/test` and `nats` (nats.js 2.x; the drafts use
`js.consumers.get(stream, { filterSubjects, deliver_policy, opt_start_seq })`, available from
2.17). The test container must reach the stack's NATS port.

## Accounts

| Variable | Who | Why |
|---|---|---|
| `API_TOKEN` | a tenant A admin | every write; tenant A must not be the system tenant |
| `SECOND_TOKEN` | a second tenant A admin, a different user | C7: the event of an update names the editor, not the creator |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | a tenant B admin | R27: tenant B's subject filter sees none of tenant A's events |
| `NATS_URL` (+ `NATS_USER`/`NATS_PASS` or `NATS_TOKEN`) | the stack's NATS server | reading streams; today's compose NATS needs no credentials on its network |

Optional callers that are missing make their cases skip. Point `NATS_URL` only at the stack
under test, never at a shared server.

## Running on today's stack

Run from a container on the kn-acceptance compose network, so service names resolve.

```bash
export API_BASE_URL=http://kelta-gateway:8080/<tenant A slug> API_TOKEN=<tenant A admin token>
export NATS_URL=nats://nats:4222
export SECOND_TOKEN=<second tenant A admin token>                                              # optional
export TENANT_B_BASE_URL=http://kelta-gateway:8080/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>  # optional
npx playwright test streams.spec.ts record-events.spec.ts lost-event.spec.ts
LARGE_EVENT=1 SEARCH_CHECK=1 npx playwright test record-events.spec.ts lost-event.spec.ts
SHOW_TODAY=1 npx playwright test record-events.spec.ts config-events.spec.ts   # optional: expected failures
```

### Fault cases (throwaway stack only)

The writer-kill and NATS-outage cases run shell commands from the environment. They change the
stack: use them only on a stack nothing else is using.

```bash
# Writer kill: kill one writer process mid-load, then bring it back.
export KILL_CMD='docker kill <worker container>' RECOVER_CMD='docker start <worker container>'
# NATS outage: stop NATS without deleting its JetStream store, then start it again.
export NATS_KILL_CMD='docker stop <nats container>' NATS_RECOVER_CMD='docker start <nats container>'
SHOW_TODAY=1 npx playwright test lost-event.spec.ts
```

Never use `docker compose down -v` or anything else that deletes the NATS store as
`NATS_KILL_CMD`: the case would then see every stream emptied. On today's stack the writer-kill
case is expected to find lost events when the kill lands between a commit and its publish (spec
C1); a run with no loss proves nothing, so repeat it (`--repeat-each=5`). The NATS-outage case
may pass on today's stack for a short outage, because the NATS client buffers publishes while it
reconnects; a longer outage (`sleep` in `NATS_KILL_CMD`) or a heavier load shows the loss.

## Running on the new stack

Same variables, the new service names, `STACK=kn`:

```bash
export STACK=kn API_BASE_URL=http://kn-edge:8080/<tenant A slug>   # split topology; all-in-one: http://kn:8080/<slug>
export NATS_URL=nats://nats:4222
npx playwright test streams.spec.ts record-events.spec.ts config-events.spec.ts lost-event.spec.ts
KILL_CMD='docker kill <kn-core container>' RECOVER_CMD='docker start <kn-core container>' \
NATS_KILL_CMD='docker stop <nats container>' NATS_RECOVER_CMD='docker start <nats container>' \
  npx playwright test lost-event.spec.ts
KN_PHASE=2 SEARCH_CHECK=1 npx playwright test lost-event.spec.ts   # from Phase 2
```

Run each once per topology: split (`kn-core` replicas behind `kn-edge`) and all-in-one (`kn`).
In the split topology, run the writer-kill case once per kn-core replica. The flow part of the
lost-event check ("a flow still sees the change") is added to `lost-event.spec.ts` by the
Phase 3 flow slice.

## First-run notes

- The fixture uses field types `string` and `text` and a `required` flag, as the p1-03 drafts
  do. If today's stack wants another shape, fix the fixture, not the expectation.
- Updates are sent without a version. If optimistic locking on today's stack requires one, add
  it to `updateRecord` in `support.ts`.
- The acting-user case reads `createdBy` and `updatedBy` from the API's record attributes. If
  they are named differently, adjust the case.
- A new user collection is expected to have `ownerScoped: false` and no masked field.
- The oversized case sends a body just over the server's `max_payload` minus 64 KiB (about
  1 MB by default). If the gateway or worker refuses that request size, raise its limit on the
  test stack or set `LARGE_EVENT_BYTES`; the slim threshold, not the HTTP limit, is under test.
- If today's search index covers only collections or fields marked searchable, set that flag
  in `createFixture`.
- Header names are compared without regard to case.
