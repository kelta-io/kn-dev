# Runbook: flow runs

Flow runs (kn-dev spec p3/03, [`../flows.md`](../flows.md) → Runs) run in the `job workers` task
on `public.job_queue`, one queue job of kind `core.flow-step` per state. A run's row
(`flow_run`) holds its state between steps; `flow_run_step` is its step log. Run the queries
below as `kn_platform` (or a superuser) on the primary; the app role sees nothing outside a
transaction that binds it.

## A run's statuses

| Status | Means |
|---|---|
| `QUEUED` | written with its first step job; no step has run |
| `RUNNING` | a step ran; `current_state` is where it is, `awaiting` set while it waits on child runs |
| `WAITING` | at a `wait` state (spec p3/08); `waiting` says on what: `until` (a due time or a signal timeout), `signal` (`{name, key}`) |
| `SUCCEEDED` | ended; `output` is the run's output |
| `FAILED` | `error` is `{name, cause}`; run-level names: `States.RunTimeout`, `Flow.StepLimitExceeded`, `States.Abandoned`; an event run created failed (spec p3/09): `Flow.RunAsInactive` (its `runAs` was not active), `Flow.ChainDepthExceeded` (past `flows.trigger.max-chain-depth`), both with `input` `{}` |
| `CANCELLED` | a user cancelled it or its parent, or a sibling's failure cancelled it |

A run's tree shares `root_run_id`; children carry `parent_run_id` and `depth`. A run started by a
scheduled job has `job_run_id`, and that `job_run` stays `RUNNING` until the flow run ends. A run
an event started has `trigger_event` (the event id, unique per flow) and `chain_depth`; the
consumer that starts them is in [`outbox.md`](outbox.md#flow-event-triggers).

## Stuck runs

A run that has not ended within its timeout is failed by its deadline job (`{"runId", "deadline":
true}`), so a run past its deadline with no deadline job left is the thing to look at:

```sql
SELECT r.tenant_id, r.id, r.flow_name, r.status, r.current_state, r.attempt, r.deadline_at,
       r.awaiting IS NOT NULL AS waiting
FROM flow_run r
WHERE r.status IN ('QUEUED', 'RUNNING') AND r.deadline_at < now() - interval '5 minutes'
ORDER BY r.deadline_at LIMIT 50;
```

Its queue jobs (`payload->>'runId'` is the run; `token` a step, `wait` a child's wake, `wait` with
`resume` a time wait's end, `wait` with `signal` a delivered signal, `wait` with `timeout` a signal
wait's timeout, `deadline` the run timeout):

```sql
SELECT id, kind, payload, attempts, run_at, lease IS NOT NULL AS leased, leased_until
FROM job_queue WHERE tenant_id = $1 AND payload->>'runId' = $2;
```

- **No job and not waiting**: the step job was lost (a dead job, below). Cancel the run through
  the API (`PATCH /{slug}/api/flow-runs/{id}` with `status: CANCELLED`), then retry it.
- **Waiting** (`awaiting` set): look at its children
  (`SELECT id, status FROM flow_run WHERE parent_run_id = $1`). A child's end enqueues the
  parent's wake; a parent whose children all ended but which is still waiting lost that job.
  Cancel and retry as above.
- **A leased job past `leased_until`**: its process died; any process reclaims it. The state in
  flight runs again with the same step id, at most `maxAttempts` (3) times, then the run fails
  with `States.Abandoned`.

## A waiting run

A `WAITING` run holds no thread and no lease: its resume is a queue job, and its deadline job
still ends it at the run's timeout. List them with `filter[status]=WAITING` on
`GET /{slug}/api/flow-runs`, or:

```sql
SELECT tenant_id, id, flow_name, waiting, deadline_at FROM flow_run
WHERE status = 'WAITING' ORDER BY step_started_at LIMIT 50;
```

- **A time wait** (`waiting.until`, no `signal`): it resumes at `until`. A resume job runs at most
  100 ms late plus the queue's poll; an earlier one enqueues itself again.
- **A signal wait** (`waiting.signal`): send the signal it waits for, as an admin with
  `MANAGE_WORKFLOWS`, to the **root** run (`root_run_id`), with the same `key`:

  ```http
  POST /{slug}/api/flow-signals
  {"data": {"type": "flow-signals", "attributes": {"name": "<name>", "key": "<key or null>",
    "payload": {}}, "relationships": {"run": {"data": {"type": "flow-runs", "id": "<root>"}}}}}
  ```

  `DELIVERED` resumed a wait; `PENDING` means no wait of that name and key waits yet (check the
  key). `GET /{slug}/api/flow-runs/{id}/signals` lists what the run was sent.
- **Or cancel it** (`PATCH` with `status: CANCELLED`): its wait step is `CANCELLED`, its pending
  signals `DISCARDED`, and its resume job does nothing.

`409 FLOW_SIGNAL_BUFFER_FULL` means the run holds `flows.signal.max-pending-per-run` signals no
wait took: look for a wrong `name` or `key` at the sender before raising the limit.

## A member whose launch is refused

A member's launch (kn-dev spec p8/19, `docs/flows.md` → Member launches) answers one `403
FORBIDDEN` with no `meta` for an unknown, inactive or record-triggered flow and for a flow whose
`trigger.config.launchers.profiles` does not name their profile: check the flow is active and
`manual` and that the list holds the profile's exact name. `403` with `meta.reason`
`recordAccess` means the flow's `recordAccess` is `edit` and the member may not update that
record. `429 FLOW_LAUNCH_LIMIT` means they have `flows.launch.max-active-per-user` runs that are
not final (`meta.limit`): look for runs stuck `WAITING` before raising the limit.

## Dead step jobs

A step job the queue could not record goes to `job_queue_dead` and the engine fails the run with
`States.Abandoned`:

```sql
SELECT id, tenant_id, payload, attempts, reason, last_error, dead_at FROM job_queue_dead
WHERE kind = 'core.flow-step' ORDER BY dead_at DESC LIMIT 50;
```

Do not replay a dead step job by hand: its run already ended. Retry the run through the API.

## Limits that end runs

`flows.run.max-steps` counts every step of a run tree; `flows.run.max-state-bytes` caps the run
state after each state; `flows.run.max-depth` caps subflow nesting. Raise them per tenant as
settings (`/{slug}/api/admin/settings`); they apply to the next step, not to a step in flight.

## Deleting a flow

A flow with a run that has not ended is `409 FLOW_HAS_ACTIVE_RUNS`, `meta.activeRuns` listing up
to 50 run ids. Cancel them first. Ended runs stay, with `flow_id` cleared and `flow_name` kept.

## Webhook deliveries (spec p3/14)

A sender's deliveries reach `POST /{slug}/hooks/{flow}` ([`../flows.md`](../flows.md) → Webhook
flows). The receiver logs no body, header value, signature or key; it counts each delivery in
`kn_flow_webhook_deliveries_total{outcome}`:

| Outcome | Answer | Look at |
|---|---|---|
| `accepted`, `replayed` | `202` | nothing: `replayed` is a sender's retry of an id that already started a run |
| `unauthenticated` | `401` | the flow's name and activation, the sender's secret and its clock (`flows.webhook.tolerance-seconds`). Also a replica whose registry is behind a change of the flow's secret: it verified with the old credential, and the flow's row names another |
| `secret_unavailable` | `401` | the flow's credential: inactive, no secret, or bound to another flow. Also one `warn` line a minute per flow, "an active webhook flow's secret cannot verify deliveries", naming the flow |
| `invalid` | `400` | the sender's body against the flow's `inputSchema` |
| `too_large`, `unsupported_type` | `413`, `415` | the sender's body size and `Content-Type`/`Content-Encoding` |
| `run_as_inactive` | `503` | the flow's `runAs` user: reactivate them or change `runAs` (and re-set the secret, C4) |
| `queue_full` | `503` | the flow's `QUEUED` runs against `flows.webhook.max-queued-runs`: a looping sender, or stopped workers |
| `busy` | `503` | `flows.webhook.max-concurrent-verifications`, per replica and counted while the body uploads: a flood of deliveries to the tenant, or slow senders |

A flow's verified deliveries are its credential's reads: `lastUsedAt`, and the audit entries
`vault-credential.read` (capability `flows.webhook`, consumer `kn-core`), one per
`vault.read-audit-window-seconds` window with the window's `repeats`. A window (principal `system`) is
closed by the next read past its deadline or by the background task `vault tenant read windows`. A webhook run's
`trigger_delivery` is the sender's `webhook-id`:

```sql
SELECT id, status, trigger_delivery, queued_at FROM flow_run
WHERE tenant_id = $1 AND flow_name = $2 AND trigger_delivery IS NOT NULL
ORDER BY queued_at DESC LIMIT 50;
```
