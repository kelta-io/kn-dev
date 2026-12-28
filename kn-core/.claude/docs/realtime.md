# The realtime socket (spec p2/02)

kn-dev `specs/p2/02-realtime.md` is the contract; kn-protocol `asyncapi/realtime.v1.yaml` holds
the messages. This page is how kn-core builds it.

## Where things are

| Piece | Code |
|---|---|
| Route, handshake, socket task | `core_realtime::hub` (`Realtime::add`, `handshake`, `serve`, `run`) |
| Messages, codes, texts, close codes | `core_realtime::protocol` |
| Sockets, limits, routing index | `core_realtime::registry` (`Registry`: `admit`, `subscribe`, `targets`, `held`) |
| Per-event check | `core_realtime::check` (the spec's table) over `core_query::eval` |
| Send queue, liveness, rate | `core_realtime::socket` |
| Settings | `core_realtime::settings`; definitions in `metadata/system/platform/setting-definitions.json` |
| Wiring in `serve` | `kn_core::realtime` (`service`, `follow`), `service_on`, `routes::CoreState` |
| Integration tests | `kn_core::realtime::it` |

## A socket's life

1. **Handshake** (`handshake`): the gate identifies the caller (the assertion against the URL's
   slug), requires `Assertion::credential` (`cexp`, `cjti`, set only on the edge's `ws` route)
   and a subject, then `read_decisions(&[], "API_ACCESS")`: `401` when the user is not `ACTIVE`,
   `403` without `API_ACCESS`. Then `kn.realtime.v1` must be offered (`400 BAD_REQUEST`,
   `Subprotocol kn.realtime.v1 required`) and the request must be an upgrade (`400`). Core
   selects `kn.realtime.v1` alone; it never reads the `kn.bearer.*` entry (the edge did).
2. **Admission** (inside `on_upgrade`): the connection limits (`max-per-tenant`,
   `max-per-user` from the tenant's view, `max-per-process`); over one, close `1013` right after
   the `101`, so a browser can see why.
3. **Messages**: `subscribe` runs `read_decisions` for that collection (the list path's decision)
   and registers `{collection, scope}` before `subscribed` is queued; `unsubscribe` always
   answers `unsubscribed`.
4. **Close**: `4001` at `cexp` (a per-socket timer) or when the revocation sweep (every 250 ms,
   `RevocationView` on `KN_REVOCATIONS`) finds `j.<cjti>`; `4001` when the recompute finds the
   user not `ACTIVE`, without `API_ACCESS`, or the tenant no longer routable; `1008` over the
   message rate, `1009` over the size, `1003` on a binary frame; `1012` at shutdown; a socket
   silent for two ping intervals is dropped.

## A binding below the root (kn-dev spec p9/05 R17–R22)

- The handshake is tagged `reach`: a socket bound below the root opens as a root one does (the
  hub no longer refuses it). A subscribe is the list path's decision at that binding, so a `root`
  system collection gets the `FORBIDDEN` frame; a view watch is admitted as the render is at that
  binding (a `setup` view is not found below the root).
- A subscription stores its scope **without** the reach (`Subscription::of`, which refuses a
  reach nested below the top level) and a `reach` flag. The reach is never held by the hub: it is
  read from the tree per event.
- Delivery groups the targets by `(user, assignment)` (`Gate::bound`): one user's root and node
  sockets are decided apart.
- **The probe** (R19): one statement per tenant of a delivery batch,
  `core_org_tree::reach_pairs` over the union of the batch's event images' `orgNode`s (data and
  previous) and the union of their reach-holding bindings' nodes, in a read `TenantTx` bound
  `NodeBinding::root("realtime-reach")` (listed in `scans::root_bindings`) under the delivery
  reads' permit, its timeouts the transaction's (acquire and `statement_timeout`), traced as the
  root span `PROBE_SPAN` (`kn.realtime.events`: the events it answers). A failed or timed-out
  probe delivers nothing below the root for the events it covers (`Filtered::Error`). No probe
  runs for an event no target of which holds a reach (root, `tenant`, `root-write`).
- **The batch** (R19 → Batching): `run_events` takes a record message, then the ones the
  consumer already holds (`Broadcast::next_held`, never waiting), up to
  `realtime.delivery.max-batch-events` (platform, default 100; `1` turns it off). `deliver`
  plans each event (`plan`: its reach bindings' nodes and its image nodes), runs the batch's
  probes (`probe_batch`), then decides and queues each event in order (`decide`, re-reads
  included), so a socket's events stay in commit order. `decide` reads the event's targets
  again, so their scope and its epoch are current (a recompute during the batch does not turn
  the batch's events into `resync`s); a reach binding the batch's probe did not cover (one
  subscribed since the plan) gets a probe of its own (`reach_answers`). A `Reloaded` met while draining ends the
  batch; its `resync` follows the batch's deliveries.
- **The check** (`check::check` with `InReach`): per image a three-valued AND of the reach
  (`Some(true|false)`) and the rest of the scope (`eval::matches_in_reach`). Its table (R21):

  | Change | before in reach | after in reach | delivered |
  |---|---|---|---|
  | `CREATED` | – | yes | `CREATED` |
  | `UPDATED` | yes | yes | `UPDATED` |
  | `UPDATED` | yes | no | `UPDATED` (the leave, as a scope change) |
  | `UPDATED` | no | yes | `UPDATED` |
  | `UPDATED` | no | no | nothing |
  | `DELETED` | yes | – | `DELETED` |

- An undecidable event (slim, an image with no `orgNode`, a field the images lack) is re-read by
  id at the subscriber's own binding (`gate.binding`); a reach subscription reads with a scope the
  access stage answers afresh in that transaction (R20), so the reach is the closure as it is then.
- `record.changed` carries no node (R22).

## Delivery

- One ordered broadcast consumer per replica on `KELTA_RECORDS` (`kelta.record.changed.>`) and
  one on `KN_INVAL` (`kn.inval.principal.>`), subscribed by the startup task `realtime
  consumers`, run by the background task `realtime events`.
- An event nobody on the replica subscribes to is dropped before its payload is decoded.
- The check runs once per (event, user, binding). `Deliver` queues the five-member `record.changed`;
  `NoAccess` drops it; `Undecidable` (a slim event, a field the images lack, a `JSON` condition)
  re-reads the record by id as the subscriber with the subscription's scope (`Engine::readable`,
  at most `realtime.delivery.max-concurrent-reads` at once) — except a `DELETED`, which is not
  delivered.
- Every event's deliveries finish before the next event's start: a socket sees one record's
  changes in commit order.
- A full send queue is cleared and replaced by one `resync`; the record consumer's `reloaded`
  sends `resync` to every socket.

## Scope changes (rule 3)

`Realtime::on_config` is registered by `kn_core::realtime::follow` **after** every other handler
on each config name (the package's config-kind collections, `tenants`, and the dispatcher's own
names), so it runs once the replica applied the change. A tenant delivery recomputes that
tenant's sockets, `reloaded` all of them; every delivery closes the sockets of tenants no longer
routable. Deliveries queue their recompute and return (spec p2/31 R35): one runner serves what
arrived meanwhile in one pass, so a burst does not recompute once per row. Reached sockets stay
suspended until that pass. A `kn.inval.principal.<user>` recomputes that user's sockets; a
`kn.inval.org-node.<node>` (kn-dev spec p9/02 R32) recomputes every socket of the node's tenant, and a
socket whose bound assignment is no longer live closes `4001`.

`kn.config.reload` (`kn config refresh`, spec p2/41 R13) arrives as a `reloaded` delivery on
that one collection's handler, with `requested_reload()` set. `on_config` then takes a narrower
path than a full reload (`on_reload`): it suspends and recomputes only the named tenant's sockets
(every socket for a platform reload), ends the view watches the type feeds
(`Watches::on_reload`: a `ui-*` type closes every app watch with `refresh`; a setup watch only on
its own inputs, R28; a platform settings type is G, so every watch re-reads), and for a `ui-*`
type or another manifest input sends one `manifest.changed` per tenant reached. The recompute is one
`read_decisions` per user and access token (a token's `jti` fixes its assignment): `FORBIDDEN` / `NOT_FOUND` for a collection sends that `error` and
ends the subscription.

The dedicated route-notice config consumer follows committed `ui-routes` changes independently
of the ordinary metadata dispatcher (p2/33 R26–R28). The manifest and setup view access read
committed SQL, so the consumer can immediately invalidate setup watches and coalesce the
payload-free manifest frame while unrelated registry handlers are busy. Its notices share the
ordinary follower and local echo's config event duplicate window. The ordinary follower still
owns scope suspension, recomputation, reloads and readiness.

A watch pending fresh admission records the strongest invalidation for each possible area.
A route change during admission returns `refresh` for an admitted app view and `access`
for a setup view; either retires the pending watch before acknowledgment. A principal or
other access change takes precedence over refresh and resync, even if admission is unavailable
(spec p2/29 annex §5, p2/33 R29, p2/46 R40).

## Adding to it

- A new authorization rule on reads belongs in the gate's access stage, as a `ReadScope`
  condition: the subscribe and the per-event check follow. A new condition operator joins
  `core_query::eval` and its corpus test.
- A new server message joins `protocol` and kn-protocol's AsyncAPI document first.
- A new setting joins `settings`, the definitions file and `core_settings::seed`'s table.
