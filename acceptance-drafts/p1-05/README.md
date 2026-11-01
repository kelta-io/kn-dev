# Acceptance drafts — P1.05 outbox, config broadcast and record-change events

Spec: [`../../specs/p1/05-outbox-events.md`](../../specs/p1/05-outbox-events.md) (reviewed
2026-11-01). Destination: a **Kelta Next suite** in kn-acceptance `kn/platform/`. These run on
Kelta Next only: none of this slice's inventory rows is `contract: true`, so no case is
`@contract` and none runs on today's Kelta (spec Q32). **None has run yet.**

The drafts write over HTTP and read the resulting messages straight from NATS JetStream with
ordered consumers. The streams, subjects and the `Kelta-Outbox-Seq` header they read are
internal (spec Q32); the drafts read them because they are what this slice delivers. The
realtime record-change events clients receive are `edge.realtime`'s `@contract` tests, not
these. The drafts never publish to NATS and leave no durable consumer behind.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support.ts` | shared environment, slice gating, HTTP, NATS, envelope checks and fault commands | — |
| `record-events.spec.ts` | Playwright `request` spec + NATS reader | R1–R11, R27, R28; C4, C7, C8, C9, C10 (slim half) |
| `lost-event.spec.ts` | Playwright `request` spec + NATS reader + fault commands | R26; C1, C2, C3, C5; the search part of the lost-event check (Q18) |
| `streams.spec.ts` | NATS stream reads only | R13, R14; C15, C21 |
| `config-events.spec.ts` | Playwright `request` spec + NATS reader | C16 |

Cases, by name (the name is what Playwright reports as passed, failed or skipped):

| Spec › case | Rows | Runs when |
|---|---|---|
| `record-events.spec.ts › create publishes one record.created event` | R1, R3, R4, R5, R9, R11 | 08 lands |
| `record-events.spec.ts › update publishes one record.updated event` | R1, R6 | 08 lands |
| `record-events.spec.ts › delete publishes one record.deleted event` | R1, R7 | 08 lands |
| `record-events.spec.ts › refused writes publish nothing` | R2, R8 | 08 lands |
| `record-events.spec.ts › sequential updates arrive in order` | R28 | 08 lands |
| `record-events.spec.ts › an oversized record publishes a slim event` | R10, C10 (slim half) | 08 lands; `LARGE_EVENT=1` |
| `record-events.spec.ts › another tenant's filter sees none of these events` | R27 | 08 lands; tenant B |
| `record-events.spec.ts › userId is the acting user` | C7 | 08 lands; `SECOND_TOKEN` |
| `record-events.spec.ts › correlationId is set` | C8 | 08 lands |
| `record-events.spec.ts › eventId is a UUIDv7` | C9 | 08 lands |
| `record-events.spec.ts › Kelta-Outbox-Seq increases per record` | C4 | 08 lands |
| `lost-event.spec.ts › every committed write publishes exactly one event` | R26, C2, C5 | 08 lands |
| `lost-event.spec.ts › no event is lost or invented when a writer is killed` | C1 | 08 lands; `KILL_CMD`, `RECOVER_CMD` |
| `lost-event.spec.ts › writes during a NATS outage keep their events` | C3 | 08 lands; `NATS_KILL_CMD`, `NATS_RECOVER_CMD` |
| `lost-event.spec.ts › the search index sees every committed create` | none (Q18) | `KN_PHASE=2`; `SEARCH_CHECK=1` |
| `streams.spec.ts › KELTA_RECORDS keeps its subjects, retention and duplicate window` | R13 | 05 (migrate provisions the stream) |
| `streams.spec.ts › the other public streams keep their names, subjects and retention` | R14 | `KN_PHASE` 3 (triggers, events) and 6 (availability, video session) |
| `streams.spec.ts › KN_CONFIG and KN_INVAL replace KELTA_CONFIG` | C15, C21 | 05 |
| `config-events.spec.ts › creating a collection publishes one kn.config event with ids only` | C16 | 03 / 07 land |
| `config-events.spec.ts › adding a field publishes one kn.config event naming its collection` | C16 | 03 / 07 land |
| `config-events.spec.ts › a refused config write publishes nothing` | C16 | 03 / 07 land |

Two §6 rows name black-box drafts in other folders: R22 is
[`../p1-03/config-broadcast.sh`](../p1-03/config-broadcast.sh) and
[`../p1-04/settings-propagation.sh`](../p1-04/settings-propagation.sh) (runs when 03 / 04
land), and R24 is the Phase 3 flow slice's `flows/publish-event.spec.ts`. Every other row of §6
is a kn-sdk-rust or kn-core test and is not repeated here: R12, R15–R21, R23, R25, C6, C11–C14,
C17–C20, C22–C27, and the internal halves of the rows above.

## How the drafts read events

- **One subject per case.** Every record case makes its writes on a fixture collection with a
  random name (`acc_p105_…`), so the collection's subject carries only the case's own events. A
  case notes the stream's next sequence before its first write and reads its subject from there.
- **Setup writes settle first.** The outbox publishes after the commit (spec C1, C13), so a
  write's event can reach the stream after its HTTP response. A case that writes a setup record
  (or collection) before the writes under test waits for that event (`seqAfter` in `support.ts`)
  and starts its reads after it.
- **Tenant A has no other writer.** The refused-config-write case cannot filter by id (a refused
  create has none), so it reads every `kn.config.collections.changed.<tenant A>` event after its
  setup. Nothing else may write tenant A's collections while the suite runs.
- **Only tenant events.** Every write here is a tenant admin's write, so every event checked is
  a tenant event: `tenantId` and `X-Tenant-Id` name tenant A. Platform events
  (`kn.config.<resource>.changed`, `tenantId` `null`, no `X-Tenant-Id`; spec C27) have no HTTP
  writer and are checked by `kn_outbox::it::platform_event_has_no_tenant` and
  `core_events::it::platform_config_change_reaches_second_process`.

Output: Playwright reports each case as passed, failed or skipped, with the skip reason (for
example `runs when 08 lands`, `needs SECOND_TOKEN`). A skip means the stack has not built what
the case needs, or an optional input is missing; it is never a pass. The load cases record their
outcome counts as Playwright annotations.

## Waiting for other slices

Spec §6 keeps the rows that need slice 03, 07 or 08 in this folder, marked "runs when … lands".
`KN_SLICES` lists the Phase 1 slices the stack under test has built (`01,02,05`); a file whose
slices are not all listed skips every case with that reason. Unset, or with `KN_PHASE` 2 or
later, it means every Phase 1 slice: the gate run, where nothing skips for this reason and a
missing slice fails. Every record case waits for 08, since it writes through the write pipeline
on a collection slice 07 serves; the config cases wait for 03 (`ConfigChanged` emission) and 07
(collection and field writes). `streams.spec.ts` needs only this slice.

The HTTP cases also need a tenant admin's token and the edge in front of kn-core (slices 06,
09a and 10), so in practice they first run at the Phase 1 gate.

## Prerequisites

1. A Kelta Next stack started from kn-dev's pinned `distribution.yaml`, with the `kn-migrate`
   one-shot service completed: its `provision-streams` step creates the streams (spec C15), and
   `serve` is not ready until they exist.
2. The stack's NATS reachable from the runner, with credentials that may read stream info and
   create ordered consumers on `KELTA_RECORDS`, `KN_CONFIG` and `KN_INVAL` (the JetStream API
   and an inbox). Under the deploy template's per-service permissions (spec Q12, C23), give the
   runner a read-only user; it needs no publish right on any event subject.
3. kn-acceptance's `package.json` with `@playwright/test` and `nats` (nats.js 2.x, 2.17 or
   later for `js.consumers.get(stream, { filterSubjects, deliver_policy, opt_start_seq })`).

## Environment

| Variable | What | Why |
|---|---|---|
| `NATS_URL` | the stack's NATS server, e.g. `nats://nats:4222` | every case |
| `NATS_CREDS_FILE`, or `NATS_USER` / `NATS_PASS`, or `NATS_TOKEN` | NATS credentials, when the stack's NATS needs them | reading the streams |
| `API_BASE_URL`, `API_TOKEN` | tenant A's base URL through the edge (`<edge>/<tenant A slug>`) and a tenant A admin's token | every HTTP case |
| `SECOND_TOKEN` | a second tenant A admin, a different user | C7: an update's event names the editor, not the creator |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | a tenant B admin | R27: tenant B's subject filter sees none of tenant A's events |
| `KN_PHASE` | the highest phase the stack has built (default 1) | R14's later streams; the search check |
| `KN_SLICES` | the Phase 1 slices the stack has built (default: all) | "runs when … lands" |

Optional inputs that are missing make their cases skip. Point `NATS_URL` only at the stack
under test, never at a shared server. Timeouts and load sizes are in `support.ts`.

## Running

Run from a container on the stack's compose network, so service names resolve.

```bash
export NATS_URL=nats://nats:4222
npx playwright test streams.spec.ts                       # from slice 05: needs only NATS

export API_BASE_URL=http://kn-edge:8080/<tenant A slug>    # split; all-in-one: http://kn:8080/<tenant A slug>
export API_TOKEN=<tenant A admin token>
export SECOND_TOKEN=<second tenant A admin token>                                                   # optional
export TENANT_B_BASE_URL=http://kn-edge:8080/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>  # optional
npx playwright test record-events.spec.ts config-events.spec.ts lost-event.spec.ts
LARGE_EVENT=1 npx playwright test record-events.spec.ts
KN_PHASE=2 SEARCH_CHECK=1 npx playwright test lost-event.spec.ts   # from Phase 2

KN_SLICES=01,02,05 npx playwright test                    # before the gate: the rest skip
```

Run each once per topology: split (`kn-core` replicas behind `kn-edge`) and all-in-one (`kn`).
The flow part of the lost-event check ("a flow still sees the change") is added to
`lost-event.spec.ts` by the Phase 3 flow slice.

### Fault cases (throwaway stack only)

The writer-kill and NATS-outage cases run shell commands from the environment. They change the
stack: use them only on a stack nothing else is using.

```bash
# Writer kill: kill one kn-core process mid-load (all-in-one: the kn process), then bring it back.
export KILL_CMD='docker kill <kn-core container>' RECOVER_CMD='docker start <kn-core container>'
# NATS outage: stop NATS without deleting its JetStream store, then start it again.
export NATS_KILL_CMD='docker stop <nats container>' NATS_RECOVER_CMD='docker start <nats container>'
npx playwright test lost-event.spec.ts --repeat-each=5
```

Never use `docker compose down -v` or anything else that deletes the NATS store as
`NATS_KILL_CMD`: the case would then see every stream emptied. One passing run says little about
the writer kill, since the kill lands at one point of the write path; repeat it
(`--repeat-each=5`) so it lands at different points, and in the split topology run it once per
kn-core replica. A longer outage (`sleep` in `NATS_KILL_CMD`) or a heavier load (`LOAD_RECORDS`)
makes the NATS-outage case harder.

## What the drafts do not do

- They do not read the database: outbox depth, dead rows and the partition table are kn-sdk-rust
  and kn-core tests (C12, C14, C24, C27), as are the relay's wake-up, poll and timeouts (C13,
  C14).
- They do not test consumers: the broadcast and work consumers, the tenant check, the stale
  filter and the `reloaded` delivery are kn-sdk-rust tests (R12, R15–R19, C17–C20).
- They do not check metrics (R21, C22) or platform events (C27; see above).
- They do not check that an operator's change to `events.stream.<slug>.*` reaches a stream
  (`kn-core streams sync`, C15 and Q33): that is a kn-core test. `streams.spec.ts` expects the
  seeded defaults, so run it on a stack where no operator changed them.

## First-run notes

- The fixture uses field types `string` and `text` and a `required` flag, as the p1-03 drafts
  do. If slice 07 wants another shape, fix the fixture, not the expectation.
- Updates are sent without a version. If slice 08's optimistic locking requires one, add it to
  `updateRecord` in `support.ts`.
- The acting-user case reads `createdBy` and `updatedBy` from the record's attributes. If slice 08
  names them differently, adjust the case.
- A new user collection is expected to have `ownerScoped: false` and no masked field.
- `ownTenantId` reads `GET /api/tenants`, narrowed to the caller's own row, as today. If slice 06
  serves a tenant admin's tenant id elsewhere, change `ownTenantId`.
- The oversized case sends a body just over the slim limit: with `events.max-payload-bytes` at
  its default `0`, the server's `max_payload` minus 65 536 bytes (about 1 MB by default). If the
  edge refuses that request size, raise its limit on the test stack or set `LARGE_EVENT_BYTES`;
  the slim threshold, not the HTTP limit, is under test.
- The search check uses today's `/api/_search?q=`. The Phase 2 search slice adjusts it.
- Header names are compared without regard to case.

## Open points in spec 05

- **More rows wait for slice 08 than §6 marks.** §6 marks only the R1 and C5 rows "runs when 08
  lands", but every case in `record-events.spec.ts` and `lost-event.spec.ts` writes records
  through slice 08's pipeline on a collection from slice 07. The drafts gate both files on 08.
  §6 should mark the R2–R11, R26–R28, C1–C4 and C7–C10 rows the same way, and the "13 rows wait"
  total changes with them.
- **`SHOW_TODAY=1`.** §6 and Q32 still say the drafts that check kept behavior run on today's
  stack with `SHOW_TODAY=1`, for comparison. The drafts no longer have a today's-stack mode;
  the spec's sentence should go.
- **R14's test name.** "the other public streams …" is §6's name, kept so the two match. Since
  Q32 those streams are internal, except `KELTA_AVAILABILITY`'s ingest subject; rename the row
  and the case together, for example "the other kept streams …".
- **C8 is checked only as a non-empty string.** The spec makes `correlationId` the writing
  request's id, the one error bodies carry as `meta.requestId`. A successful write shows no
  request id the case could compare with. If kn returns it on every response (a header), the
  case can assert equality.
- **C3 through the edge.** The NATS-outage case writes through kn-edge. If the edge or
  kn-identity needs NATS to authenticate a request (spike h keeps sessions and revocation in
  NATS KV), the writes fail during the outage for a reason outside this slice. The spec should
  say whether authenticated writes through the edge keep working while NATS is down; if not, the
  case needs a path that does not depend on it.
- **`KELTA_PRESENCE`.** §4 leaves presence to the edge slice (recommended: core NATS) while
  Appendix A row 31 says "dropped". The C15/C21 case asserts the stream is absent; if the edge
  slice keeps one, that check goes.
