# kn-identity's outbox

Spec: kn-dev `specs/p1/09b-identity-sessions.md` → kn-identity's outbox (finding 4), Storage,
Settings, Logs and metrics; C18. Spec p1/05 → Outbox contract, relay. Code:
`migrations/0002_identity_outbox.sql`, `store::{outbox_schema, outbox}`,
`wiring::{outbox_partitions, revocations_check, outbox_relay}`, `settings::Values::relay`. The
only writer is the revoke procedure (`store/revoke.rs`, `revocation.md`).

## Tables

Spec 05's queue tables, from kn-outbox's DDL, in schema `identity`:

- `identity.outbox` and `identity.outbox_dead`: the tenant queue and its dead rows;
- `identity.platform_outbox` and `identity.platform_outbox_dead`: the platform queue (unused);
- `identity.outbox_partition`: 16 rows, 0 to 15. Changing the count is a migration that runs
  only with both queues empty and every writer stopped.

Only the tenant queue is used: every marker is enqueued in the revoking `TenantTx`. The tables
are `check_catalog` exceptions (`kn_outbox::testing::catalog_exceptions_in`), as core's are.
kn-identity writes no core table and has no access to core's outbox.

The audit queue is a second set of these tables in schema `identity_audit_queue` (`audit.md`), so
a full `KN_AUDIT` stream cannot hold a revocation marker back.

`store::outbox()` is `Outbox::in_schema(outbox_schema())`, with `outbox_schema()` =
`QueueSchema::named("identity")`. Every kn-outbox statement on it (enqueue, commit, the relay,
`dead`, `testing`) reads and writes `identity.*` (kn-outbox X3). Core's outbox is
`QueueSchema::core()`: unqualified names on the search path (`public`).

## The relay

- **Startup tasks:** `outbox partitions` loads the partition count (`Outbox::load`).
  `revocations bucket check` (`kn_nats::buckets::check`) keeps serve not ready until
  `KN_REVOCATIONS` exists with its declared values, and names the migrate command.
- **Background task:** `identity outbox relay`, critical: a drain loop that ends stops the process
  (spec 01 C18). It is kn-outbox's `Relay` over schema `identity`. It publishes on kn-identity's
  own NATS connection (`impl Publisher for Nats`), with kn-identity's permissions. Its settings
  are read at each use from `identity.outbox.*` (`Live::from_fn` over `Values::relay`), so a
  change applies within one poll interval.
- Every `serve` process and the all-in-one `kn` run one. Replicas share the partitions as in
  spec 05. `Outbox::commit` wakes this process's relay; other replicas find rows by the poll.
- **Failures:** only `MaxPayloadExceeded` moves a row to `identity.outbox_dead`. Anything else is
  transient: no stream or bucket, no responders, a permission error, a timeout, a disconnect. The
  partition is retried with a backoff from 50 ms, doubling to 2 s, and its rows wait in order. A
  marker is a few hundred bytes, so a dead row does not happen in practice.
- **Isolation:** a missing or full `KN_REVOCATIONS`, or a permission error, stalls only this
  relay. Core's relay keeps draining core's tables, and markers never wait behind core's events
  (`it::outbox::bucket_failure_stalls_only_the_identity_relay`).

## Settings

Platform scope only; definitions in `package/platform/setting-definitions.json`. They mirror
spec 05's `events.outbox.*` in kn-identity's namespace.

| Key | Default | Range | `RelaySettings` field |
|---|---|---|---|
| `identity.outbox.relay.tasks` | 1 | 1–64 | `tasks` (drain tasks in this process) |
| `identity.outbox.relay.batch-size` | 500 | 1–10 000 | `batch_size` |
| `identity.outbox.relay.poll-ms` | 100 | 10–60 000 | `poll` |
| `identity.outbox.relay.ack-timeout-ms` | 5000 | 100–60 000 | `ack_timeout` (each publish and each ack) |
| `identity.outbox.relay.idle-in-transaction-timeout-ms` | 15 000 | 1000–600 000 | `idle_in_transaction_timeout` |
| `identity.outbox.stats-interval-ms` | 15 000 | 1000–600 000 | `stats_interval` (the gauges) |

## Operations

- **Metrics:** kn-outbox's instruments with the attribute `outbox="identity"`:
  `kn.outbox.depth{queue}`, `kn.outbox.oldest_age_seconds{queue}`, `kn.outbox.dead_rows{queue}`,
  `kn.outbox.lag_seconds` (a marker's age at publish), `kn.outbox.published`,
  `kn.outbox.duplicates`, `kn.outbox.transient_errors`, `kn.outbox.dead_letters`. Also
  kn-identity's `identity_revocation_markers_total`.
- **Alerts:** spec 05's two alerts, on this outbox too: any dead row, and an oldest row older than
  60 s.
- **Depth by hand** (a platform session): `SELECT count(*), min(created_at) FROM identity.outbox`.
  A growing depth with `transient_errors` rising means NATS, the bucket or the permissions.
- **Bucket gone at run time:** the startup check runs only at start, so the markers wait. Run
  `kn-identity migrate` (or `kn migrate`) to provision `KN_REVOCATIONS` again; the rows drain
  within the 2 s backoff.
- **Dead rows:** `kn_outbox::dead::{list_in, replay_in, discard_in}` with
  `store::outbox_schema()`, in a `PlatformTx`. The operator command is kn-dev's
  `kn outbox dead` naming the schema `identity`, next to core's (spec 09b → kn-identity's outbox →
  Operations). It is built in `kn` (the kn-dev root's `kn/`), not in kn-identity's crates. Replaying a marker after its
  `expiresAtMs` is harmless: the edge drops it at `expiresAtMs`.

## Tests

| Spec name | Here |
|---|---|
| (finding 4) `check_queue_tables` for schema `identity` | `it::outbox::queue_tables_have_kn_outboxs_shape` (`check_queue_tables_in`, 16 partition rows, `dead::list_in` reads the schema) |
| (Storage) the schema's conventions | `it::outbox::identity_schema_follows_the_conventions` (`check_catalog` on `identity`, with `catalog_exceptions_in`) |
| C18 `identity_outbox::it::bucket_failure_stalls_only_the_identity_relay` | `it::outbox::bucket_failure_stalls_only_the_identity_relay`: NATS 2.11 with core's streams and no `KN_REVOCATIONS`; kn-identity's relay and a second kn-outbox `Relay` over core's tables (`public`, as kn-core runs it) on the same database and NATS. Core's three events reach `KN_INVAL` while the marker stays in `identity.outbox` with no dead row; once the bucket exists the marker drains and `j.<jti>` holds spec 10's value |
| C18 `identity_revocation::it::markers_are_enqueued_in_the_revoking_tx` | `it::revoke::markers_are_enqueued_in_the_revoking_tx` |
| C18 `kn::tests::identity_markers_are_relayed` | `kn/` (not kn-identity's crates) |
