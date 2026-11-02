# P2.02 — Realtime (security): the first `ws` route, record-change events as invalidations, authorized per subscriber

> **Status:** Spec ✍️ — ready to build
> Security slice (rule 10): the edge's `ws` route and credential handling, core's subscribe and
> per-event authorization, and the shell's token handling on reconnect are security paths. Under
> rule 10's Phase 2 exception the code PRs auto-merge once green; each PR body names the paths.
> **Repos:** kn-edge (the `ws` route, the handshake, the credential from the query, `tenantFrom`,
> the assertion's `cexp`/`cjti`); the Pingora fork `kelta-io/pingora` (M2); kn-sdk-rust
> (`kn-routes`: `ws` allowed, `tenantFrom`; `kn-service`: the verifier accepts `cexp`/`cjti`);
> kn-core (the socket, the protocol, subscribe and per-event authorization, fan-out, the
> `realtime.*` settings, the route `realtime.socket`); kn-protocol (kelta-io/kn-protocol#21,
> merged); kn-shell (the realtime provider); kn-dev `acceptance/` (tests first written in kelta-io/kn-acceptance#43) ·
> **Extractor session:** subagent of the kn-dev orchestrator session, 2026-11-02 ·
> **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Abbreviations:
`GWS/` = `kelta-gateway/src/main/java/io/kelta/gateway/websocket/`,
`GL/` = `kelta-gateway/src/main/java/io/kelta/gateway/listener/`,
`UR/` = `kelta-ui/app/src/realtime/`,
`DOC` = `kelta-marketing/src/content/docs/api/realtime.md` (today's public realtime docs),
`KA/` = the `kn-acceptance` repository at `main`.
"Spec p1/NN" is a Phase 1 spec in `../p1/`; its terms (`TenantTx`, `ConfigChanged`, broadcast
consumer, `reloaded`, principal, assertion, routable, startup task, drain delay, shutdown
deadline, access stage, permission hook, access hook, slim event) are used as defined there.
"Slice NN" is a Phase 2 slice of [`README.md`](README.md).

## 1. Scope

Inventory rows: `edge.realtime`

Today a browser keeps one WebSocket to the gateway, `wss://<api>/ws/realtime?token=<JWT>`, and
subscribes to collections; every record write in the tenant reaches each subscriber as a
`record.changed` event, and the UI refetches what it shows (`DOC`; `GWS/RealtimeWebSocketHandler.java`;
`GL/RealtimeBridge.java`). External clients use the same socket; the events are external
contract (agent guide rule 2; **compat dropped (Craig 2026-11-02): revisit before build**). This slice delivers that job on Kelta Next:

- **The edge's part (kn-edge)**: the first `ws` route, `realtime.socket` at `/ws/realtime`; the
  WebSocket handshake checked like any request (credential, tenant, route permission) and
  refused before the upgrade; the credential from the `token` query parameter (browsers cannot
  set headers on a WebSocket) or `Authorization`; the tenant from the verified token; the
  tunnel to kn-core; the Pingora upgrade fix (spec p1/10 M2).
- **Core's part (kn-core)**: the socket itself, behind the edge. The message protocol (today's
  messages kept; **compat dropped (Craig 2026-11-02): revisit before build**); a subscribe answered exactly as a list read of the collection is; every event
  checked against the subscriber's read access to that record when it is delivered; events
  without record data; fan-out from JetStream on every core replica; limits as settings; the
  socket closed when its credential expires or is revoked, or the user or tenant loses access.
- **The contract (kn-protocol, kelta-io/kn-protocol#21, merged)**: `asyncapi/realtime.v1.yaml`,
  the client and server message schemas, `tenantFrom` in `edge-route.v1`, `cexp`/`cjti` in
  `kn-assertion.v1`, the TypeScript types.
- **The shell's part (kn-shell)**: the realtime provider spec p1/11 §4 deferred: one socket per
  tab, subscriptions held by the pages that show a collection, refetch on each event, resync
  after a gap, a fresh token after 4001.

Gate suites it moves: the realtime `@contract` cases of `platform/tests/presence.spec.ts` (five
from this slice: the existing case and four new ones, all green on today's Kelta), and the Kelta
Next cases `acceptance/edge/tests/realtime.spec.ts`, `acceptance/platform/tests/realtime.spec.ts`,
`acceptance/ui/tests/end-user/realtime.spec.ts` (kelta-io/kn-acceptance#43).

**Built on**: spec p1/05 (record events through the outbox to `KELTA_RECORDS`, broadcast
consumers), p1/06 (principals, `kn.inval.principal.<userId>`), p1/08 (the access stage, the
permission and access hooks, the list path's errors), p1/09b (revocation markers `j.<jti>`),
p1/10 (the edge, the route registry, the revocation view, M2), p1/11 (the shell's auth and
React Query cache). **Used by**: slice 33 (route changes reach an open shell as `ui-routes`
events, §4 → Cut), slices 14, 24, 25 (their rules apply to the per-event check: → Every read
path), slice 39 (the gate's fixtures for these cases: → Test map). **Seam left**: presence
(`edge.presence`, `later`) attaches to this socket when it is built.

### Where the socket lives: kn-core, behind the edge (D1)

Two homes were weighed. (a) **The edge terminates the socket** and asks core for decisions:
core would need a decision API for "may user U read record R" per event and subscriber, and a
way to ship row predicates to the edge for local evaluation; field security (slice 24) and
owner scope (slice 25) would each have to reach the edge too. (b) **Core serves the socket and
the edge tunnels it**: every authorization input (the access stage, the record images in the
event, the database for a re-read, the policy set slice 14 compiles) is already in core, so the
per-event check is the read path's own code, and every later authorization slice covers
realtime by covering core's read paths. The edge stays the transport and security boundary it
is for every other route: credential, tenant, route permission, limits.

*Decision:* (b). The edge's part is the handshake and the tunnel; everything that needs data
is core's. The plan row's "the edge's `/ws/realtime` socket" means the public URL the edge
serves.

### Terms

| Term | Meaning |
|---|---|
| socket | One accepted WebSocket on a core replica, bound to one tenant, one user and one credential (its `cexp` and `cjti`). |
| subscription | (socket, collection). A socket holds at most `realtime.socket.max-subscriptions`. |
| read scope | The result of the list path's read decision for (caller, collection): `All` (every record), `Rows(p)` (records matching the row predicate `p`; spec p1/08's narrowing access hooks now, slice 14's compiled predicates later) or `None` (refused, with the list path's status and detail). |
| delivery | Sending one `record.changed` to one socket after the per-event check passed. |
| resync | The client refetching every collection it subscribes to, because events may have been missed: after a reconnect, or on a `resync` message. |
| tunnel | The edge's byte pipe between the client and core after a `101`. |

### The flow

1. The client opens `wss://<api origin>/ws/realtime?token=<access token>`.
2. The edge matches `realtime.socket`, verifies the token (spec p1/10 checks 1–11), takes the
   tenant from it (E6), checks the principal and `API_ACCESS` (route check), validates the
   upgrade (E7), strips the token from the target, signs a `Kn-Assertion` with `cexp`/`cjti`,
   and forwards `GET /{slug}/ws/realtime` to kn-core. Any failure answers an HTTP error; no
   upgrade happens.
3. kn-core verifies the assertion like any request, binds the tenant from the path, applies the
   connection limits, answers `101`, and registers the socket.
4. The client sends `subscribe`; core runs the list read decision for the caller and the
   collection; `None` answers an `error` with the list path's code and detail; otherwise core
   registers the subscription with its read scope, then answers `subscribed`.
5. A record write commits; its outbox row reaches `KELTA_RECORDS`; every core replica's realtime
   consumer receives it; the replica holding the socket checks the event against the
   subscription's read scope and sends `record.changed` (no record data).
6. The client refetches through the record API, which applies the full read authorization.

## Edge (kn-edge)

Everything below is kn-edge-core logic (tested without a socket, spec p1/10 M10) unless it names
the Pingora adapter.

| # | Rule |
|---|---|
| E1 | **`ws` routes are allowed.** kn-routes' validator stops refusing `kind` `ws` (spec p1/10 Phase 1 rule). A `ws` route's `methods` must be exactly `["GET"]`, its `target` a `service`, its `auth` `required`, and its `cors` `edge`; anything else fails the table. Core's package declares the one Phase 2 `ws` route: `{"id": "realtime.socket", "base": "root", "tenant": false, "tenantFrom": "credential", "path": "/ws/realtime", "methods": ["GET"], "target": {"service": "kn-core"}, "auth": "required", "permission": "API_ACCESS", "kind": "ws"}` (kn-core `metadata/system/platform/routes.json`, owner `core`). |
| E2 | **The credential on a `ws` route** is an access token from exactly one source: the query parameter `token`, or `Authorization: Bearer`. Both, two `token` parameters, or an empty one answer `401` `UNAUTHORIZED` `Invalid or expired JWT token`. Neither answers `401` `Missing Authorization header` (spec p1/10 R3's text). The value is the token as given, percent-decoded once. |
| E3 | **Access tokens only.** A `klt_` token on a `ws` route answers `401` `Invalid or expired JWT token` before any PAT lookup: a PAT is a long-lived secret and would sit in a URL. |
| E4 | **The `token` parameter is read only on `ws` routes.** On every other route it is an ordinary query parameter: never a credential, forwarded as given (spec p1/10 Path). |
| E5 | **The route check applies** as on every route (spec p1/10 → Principal, Route check): a missing or inactive principal answers `401`; a principal without `API_ACCESS` answers `403` `FORBIDDEN`. |
| E6 | **The tenant comes from the verified token** (`tenantFrom: credential`). Only a route with `tenant` false, base `root`, kind `ws` and auth `required` may say so (kn-protocol `edge-route.v1`, if/then). The edge reads `tenant_id` from the token's claims, looks the tenant up in its tenant registry (unknown or not routable: `401` `Invalid or expired JWT token`, so a token cannot probe tenants), then runs every check of spec p1/10 → Access tokens against that tenant, `iss` = `{issuer base}/{slug}` and `aud` ∋ `{issuer base}/{slug}/api` included. It forwards the request under `/{slug}` (`/{slug}/ws/realtime`), so kn-core binds the tenant from the path and checks the assertion's `tid` as on every other route. This is the one exception to spec p1/10's "a credential never selects a tenant": the URL names no tenant, and the token is valid for exactly one. |
| E7 | **The upgrade is validated** before anything is forwarded: method `GET` (else `405` with `Allow: GET`), HTTP/1.1, `Upgrade: websocket` and `Connection` containing `upgrade` (case-insensitive), `Sec-WebSocket-Version: 13`, a `Sec-WebSocket-Key` of 16 base64 bytes. Anything else answers `400` `BAD_REQUEST` (`WebSocket upgrade required`; a version mismatch also carries `Sec-WebSocket-Version: 13`). A plain GET on `/ws/realtime` is a `400`, never forwarded. |
| E8 | **The tunnel.** On core's `101` the adapter tunnels bytes both ways (`HttpUpstreamRequestPolicy` allowing the upgrade on this route only; every other route keeps `deny_upgrades()`, spec p1/10 Upgrades). Any other status from core passes through as a normal response. The upstream is always h1 (spec p1/10 M7). The tunnel counts toward `edge.downstream.max-connections`; it ends at the route's idle timeout (`edge.upstream.ws-idle-timeout-ms`, 1 h; core's pings keep a live socket busy) and at the edge's shutdown deadline (the client sees `1006` and reconnects). **M2**: the fork carries the upgrade-race fix (`proxy_h1.rs:331`, `:611`: after an upgrade, end the loop only on `UpgradedBody(_, true)`), the upstream issue is filed, and kn-edge's integration suite opens 2,000 sockets in a burst through the real server with zero resets. If the patched burst still shows resets, spec p1/10's fallback trigger applies (axum + hyper adapter). |
| E9 | **No extension, no subprotocol.** The edge removes `Sec-WebSocket-Extensions` and `Sec-WebSocket-Protocol` from the forwarded request, so core negotiates neither: no `permessage-deflate` (messages are under 200 bytes; compression costs memory per socket and invites compression side channels). |
| E10 | **The credential never leaves the edge.** The forwarded target drops the `token` parameter (and keeps every other parameter byte for byte); `htu` is that target. The assertion carries two more claims on a `ws` route with `amr` `oidc`: `cexp` (the token's `exp`) and `cjti` (its `jti`), so core can end the socket at expiry and on revocation without seeing the token. The access log, the span's `url.query` and every error log write the query with `token` replaced by `[redacted]`. A `Referer` is never logged. |

**Not done at the edge, on purpose.** No `Origin` check: the socket's credential is never
ambient (no cookie), so a cross-site page cannot open a socket as the user without already
holding the user's token (cross-site WebSocket hijacking needs an ambient credential). CORS does
not apply to WebSockets. No per-tunnel limit beyond the connection cap: core owns the
per-tenant, per-user and per-process socket limits, because it knows the user and the tenant
for the socket's whole life.

## Core (kn-core)

A `realtime` module in kn-core: an axum WebSocket route `GET /ws/realtime` (after the slug strip;
spec p1/08 Request contract), the socket registry, the record-event consumer, the per-event
check, and the shutdown hook. It runs in `serve` (all-in-one and split) on every core replica.

### Handshake

- The request carries a verified assertion (kn-service), `amr` `oidc`, `cexp` and `cjti`; a
  request without `cexp` answers `401` (only the edge's `ws` route sets it).
- The principal is loaded through the principal cache (spec p1/06); not `ACTIVE` answers `401`.
- **Limits**, counted on this replica: the tenant's sockets
  (`realtime.socket.max-per-tenant`), the user's (`realtime.socket.max-per-user`), the
  process's (`realtime.socket.max-per-process`). Over a limit, core still answers `101`, then
  closes with `1013` and reason `connection limit`: a browser's WebSocket cannot read an HTTP
  status, and 1013 ("try again later") tells the client to back off. A limit lowered at runtime
  applies to new sockets; open ones stay.
- Core never negotiates an extension or subprotocol, and caps an incoming frame at
  `realtime.socket.max-message-bytes`.

### Messages (kn-protocol `asyncapi/realtime.v1.yaml`)

Client → server, JSON objects in text frames:

| Message | Answer |
|---|---|
| `{"action":"subscribe","collection":"<name>"}` | `{"action":"subscribed","collection":"<name>"}` once the subscription is registered, or an `error` (below). A second subscribe of the same collection is answered again and changes nothing. |
| `{"action":"unsubscribe","collection":"<name>"}` | `{"action":"unsubscribed","collection":"<name>"}`, always, also when not subscribed. |

Server → client: `subscribed`, `unsubscribed`, `error`, `record.changed`, `resync`:

```json
{"action":"error","code":"FORBIDDEN","message":"Insufficient permissions for read on users","collection":"users"}
{"event":"record.changed","collection":"orders","changeType":"UPDATED","recordId":"<uuid>","timestamp":"2026-11-02T10:15:30.123Z"}
{"event":"resync"}
```

Errors keep today's `message` texts (`GWS/RealtimeWebSocketHandler.java:144-196`) and add a
`code` (**compat dropped (Craig 2026-11-02): revisit before build**):

| Case | `code` | `message` |
|---|---|---|
| not a JSON object, or a member of the wrong type | `INVALID_MESSAGE` | `Invalid message format` |
| no `action` | `INVALID_MESSAGE` | `Missing action` |
| `subscribe` / `unsubscribe` without `collection` | `INVALID_MESSAGE` | `Missing action or collection` |
| any other `action` (`presence.*` and `chat.*` included, C16) | `UNKNOWN_ACTION` | `Unknown action: <action>` |
| a list read would answer `404` | `NOT_FOUND` | the list path's detail: `Collection '<name>' not found` |
| a list read would answer `403` | `FORBIDDEN` | the list path's detail: `Insufficient permissions for read on <name>` |
| over `realtime.socket.max-subscriptions` | `SUBSCRIPTION_LIMIT` | `Subscription limit reached` |

The socket stays open after an `error`. Unknown members of a client message are ignored.

### The subscribe decision

A subscribe runs **the list path's read decision**, the same function, for the socket's caller
(the `Actor` from the assertion's `sub` and the principal) and the collection: the collection
lookup (unknown or inactive: `NOT_FOUND`), the access stage (the anonymous rule cannot apply:
the socket is always signed in; the permission hook with the collection's `readPermission`; the
collection's access hooks in order: allow, refuse, or narrow). A refusal answers the list path's
code and detail. A pass yields the subscription's **read scope**: `All`, or `Rows(p)` when an
access hook narrowed. From slice 14 the decision is the compiled policy set's, and `Rows(p)` is
its residual predicate; from slice 25 owner scope is one more predicate. Nothing here is
realtime-specific: a test runs one corpus of callers and collections through the list path and
through the subscribe decision and requires the same outcome (§6, C5).

The subscription is registered (in the replica's routing index: tenant → collection →
subscriptions) **before** `subscribed` is sent, so a change committed after the reply cannot be
missed.

### The per-event check

The realtime consumer (below) hands each record event to the subscriptions of its (tenant,
collection). For each subscription:

| Scope | `CREATED` | `UPDATED` | `DELETED` |
|---|---|---|---|
| `All` | deliver | deliver | deliver |
| `Rows(p)` | deliver if `p(data)` | deliver if `p(previousData)` or `p(data)` (a record leaving the subscriber's view is a change it must see) | deliver if `p(data)` (the record before the delete) |

- `p` is evaluated **in memory** on the event's images, with the same semantics as its SQL form
  (collation `C` byte order, `NULL` handling, numeric and date comparisons). kn-core's query
  crate holds both evaluators next to each other; a corpus test runs every operator of the list
  grammar's filter matrix over a fixture set in SQL and in memory and requires the same rows.
- **Undecidable** — a slim event (`payloadOmitted`, spec p1/05), or `p` names a field absent from
  the image (a server-only field, slice 21): for `CREATED` and `UPDATED` core re-reads the record
  by id as the subscriber (one `TenantTx`, the list path's predicate) and delivers if it is
  readable; for `DELETED` it does not deliver (the record is gone; delivering would disclose the
  id and the delete of a record the subscriber may never have seen). Counted as
  `filtered{reason="undecidable"}`. The client's list then shows a deleted row until its next
  refetch, where the row disappears; acceptable for an event the subscriber may not see anyway.
- One decision per (event, user): sockets of one user share it. Re-reads run with at most
  `realtime.delivery.max-concurrent-reads` in flight per replica; a re-read that fails or times
  out (`db.tenant-tx.statement-timeout-ms`) does not deliver and counts `filtered{reason="error"}`.
- **No record data is sent** (C2): field-level security (slice 24) therefore has nothing to hide
  in the event, only whether to send it (→ Every read path).

### Scope changes while subscribed

A subscription's read scope is cached on the socket and changes only in a handler fed by NATS
(rule 3):

- **Any tenant `ConfigChanged`** (`kn.config.*.changed.<tenantId>`): after the replica's
  registries applied it (the same delivery's handler chain, never on a timer or a request),
  core recomputes the scope of every subscription of that tenant. Config writes are rare; the
  recompute is in memory (≤ 100 sockets × 50 subscriptions per tenant per replica by default).
  This needs no list of "authorization-relevant" collections: profiles, grants, collection
  definitions, and slice 14's policy sets are all config.
- **`kn.inval.principal.<userId>`** (spec p1/06 C16): recompute that user's subscriptions; a
  principal no longer `ACTIVE` or without `API_ACCESS` closes the user's sockets with `4001`.
- **A tenant no longer routable** (`kn.config.tenants.>`): its sockets close with `4001`.
- A recompute that yields `None` sends `{"action":"error","code":"FORBIDDEN","message":"Insufficient permissions for read on <name>","collection":"<name>"}`
  and removes the subscription (C15); `NOT_FOUND` (the collection was deleted or deactivated)
  does the same with `NOT_FOUND`.
- `reloaded` on either subscription (spec p1/05 C17) recomputes every scope of the replica.

Between a policy commit and the recompute, a socket may receive an event under the old scope;
the window is the config broadcast's (p99 under 1 s, spec p1/05) and the event carries no data.

### Fan-out across replicas

- Each core replica runs **one** ephemeral, ordered broadcast consumer (kn-nats, spec p1/05) on
  `KELTA_RECORDS`, subject `kelta.record.changed.>`, delivering new messages from the moment it
  starts; it is a startup task (readiness waits for it). Sockets are spread over replicas by
  the edge's load balancing; each socket is on exactly one replica, so each delivery happens
  once.
- The consumer reads the tenant and the collection from the subject and drops a message with
  no subscriber before decoding its payload. It applies spec p1/05's tenant check
  (`X-Tenant-Id` equals the envelope's `tenantId`).
- A consumer recreated after a NATS outage resumes at the last sequence + 1 (spec p1/05 C17):
  nothing is lost. When its start sequence is gone from the stream (retention passed during a
  long outage), it hands `reloaded` to the realtime handler, which sends `resync` to every
  socket of the replica.
- Duplicates (a redelivery) are possible and harmless: events are invalidations. Order per
  record is the stream's (commit order, spec p1/05).
- A kn-core integration test runs two core instances on one NATS and one database, opens sockets
  on each, and checks every socket gets every change exactly as its scope allows (§6).

### Backpressure and liveness

- Each socket has a send queue of `realtime.socket.send-queue-messages`. When it is full, core
  clears it, queues one `{"event":"resync"}`, and counts the dropped events
  (`dropped{reason="queue-full"}`): a slow client refetches instead of being disconnected.
- Core pings every `realtime.socket.ping-interval-ms`; a socket with no pong (or any frame) for
  two intervals is closed (TCP abort; counted `closes{code="timeout"}`). This also keeps the
  edge's idle timeout and any ingress idle timeout from cutting a live socket. Core warns at
  startup and on a settings change when the interval is not below half of
  `edge.upstream.ws-idle-timeout-ms`.
- More than `realtime.socket.client-messages-per-minute` client messages in a minute close the
  socket with `1008`. A binary frame closes it with `1003`; a frame over
  `realtime.socket.max-message-bytes` with `1009`.

### Credential expiry and revocation

- At `cexp` core closes the socket with `4001` (today's `Token expired`, `GWS/RealtimeWebSocketHandler.java:111`).
- Core runs its own `kn_revocation::RevocationView` (spec p1/10 → Revocation view; one per
  replica, a startup task) and closes the socket with `4001` when `j.<cjti>` appears, within the
  revocation bound (spec p1/09b: 1 s).
- `4001` means "get a fresh access token, then reconnect": the client refreshes before it
  reconnects (S4).

### Shutdown and readiness

- Readiness waits for the consumer, the config and invalidation subscriptions, and the
  revocation view (startup tasks).
- On shutdown (kn-service's drain delay, then the deadline): readiness goes false, the edge stops
  sending new handshakes to the replica, then core closes every socket with `1012` ("service
  restart") within the deadline. Clients reconnect at once with 0–5 s of jitter (S3), landing on
  another replica.

### Close codes

| Code | Sent when |
|---|---|
| `1000` | the client closed |
| `1003` | a binary frame |
| `1008` | over `realtime.socket.client-messages-per-minute` |
| `1009` | a frame over `realtime.socket.max-message-bytes` |
| `1011` | an internal error |
| `1012` | the replica is shutting down |
| `1013` | a connection limit (per tenant, per user, per process) |
| `4001` | re-authenticate: the token expired or was revoked; the user is not `ACTIVE` or lost `API_ACCESS`; the tenant is not routable |

### Observability

Metrics (OTLP, no tenant or user label: cardinality): `kn.realtime.sockets` (gauge),
`kn.realtime.subscriptions` (gauge), `kn.realtime.events.delivered`,
`kn.realtime.events.filtered{reason=no-access|undecidable|error}`,
`kn.realtime.events.dropped{reason=queue-full}`, `kn.realtime.resyncs{reason=queue-full|reloaded}`,
`kn.realtime.closes{code}` (counters), `kn.realtime.delivery.latency` (histogram: event
`timestamp` to send). Logs: socket open and close at `debug` with tenant id, user id, socket id
and close code; never a token. Spans: one per handshake (the HTTP span), none per event.

## Settings (core package, spec p1/04 definitions)

Core's package declares the namespace `realtime` (`settingNamespaces` in its `package.json`) and
these definitions in `platform/setting-definitions.json`, owner `core`, category `realtime`:

| Key | Schema | Default | Scopes | Exposure | Protected | Was |
|---|---|---|---|---|---|---|
| `realtime.socket.max-per-tenant` | integer 1–100000 | 100 | platform, tier, tenant | admin | yes | `MAX_CONNECTIONS_PER_TENANT` (`GWS/SubscriptionManager.java:28`) |
| `realtime.socket.max-per-user` | integer 1–1000 | 20 | platform, tier, tenant | admin | yes | new: one stolen token cannot take a tenant's whole budget |
| `realtime.socket.max-per-process` | integer 1–1000000 | 10000 | platform | platform | — | new: a replica's memory bound |
| `realtime.socket.max-subscriptions` | integer 1–1000 | 50 | platform, tier, tenant | admin | yes | `MAX_SUBSCRIPTIONS_PER_SESSION` (`:27`) |
| `realtime.socket.max-message-bytes` | integer 256–65536 | 4096 | platform | platform | — | new (today: the container's default) |
| `realtime.socket.client-messages-per-minute` | integer 10–100000 | 300 | platform | platform | — | new |
| `realtime.socket.send-queue-messages` | integer 16–65536 | 256 | platform | platform | — | new |
| `realtime.socket.ping-interval-ms` | integer 5000–300000 | 30000 | platform | platform | — | new (today: the container's default) |
| `realtime.delivery.max-concurrent-reads` | integer 1–1024 | 32 | platform | platform | — | new: the undecidable re-reads |

Each counts per core replica, as today's limits counted per gateway pod; an install with N
replicas admits up to N × `max-per-tenant` sockets per tenant. A cluster-wide count would need
shared state on every connect and is not worth it for a limit whose job is to bound a replica's
memory and one tenant's share of it. The values are read from the settings registry's snapshot
(rule 3); a change applies to the next socket or subscribe.

**Config as code (round trip).** No new config type: the tenant values are `setting-values`
rows, which the tenant config tree already holds (Q2 of the plan), so they export, plan and
apply with every other setting value (slices 08, 20, 31). The route `realtime.socket` and the
setting definitions are core's platform content (package data), not tenant config. A
subscription is runtime state, never config.

## Shell (kn-shell)

The realtime provider of spec p1/11 §4, in `src/realtime/` (security path: it handles the access
token), built on `@kn/protocol`'s `RealtimeClientMessage` and `RealtimeServerMessage`:

| # | Rule |
|---|---|
| S1 | **One socket per tab**, opened after boot when the user is signed in and holds `API_ACCESS`, closed on sign-out. Subscriptions are reference-counted: `useRealtimeCollection(name)` subscribes on mount and unsubscribes when the last user of that collection unmounts. The shell's chrome subscribes to `ui-routes` and `ui-setup-categories` (slice 33 rebuilds the router on their events). |
| S2 | **Invalidate on each event.** A `record.changed` invalidates the React Query keys of the collection's lists and of that record (`refetchType: 'active'`: only what is on screen refetches; the rest is marked stale). The provider coalesces events per collection within 100 ms. Event data is never written into the cache (there is none, C2). |
| S3 | **Reconnect and resync.** On a close other than `1000`, `4001` and sign-out, reconnect with exponential backoff, 1 s doubling to 30 s, full jitter (today's 1 s → 30 s, `UR/RealtimeClient.ts:249`); on `1012` reconnect at once with 0–5 s of jitter. After a reconnect, the provider resubscribes every held collection and invalidates each one when its `subscribed` arrives. A `resync` message invalidates every held collection. |
| S4 | **Re-authenticate on 4001.** The provider asks the auth module for a fresh access token (a refresh, spec p1/09b), then reconnects. When the auth module refreshes the token on its own schedule, the provider opens a second socket with the new token, subscribes it, and closes the old one once every `subscribed` arrived (make before break): no gap, so no resync. The token is passed only in the socket URL, never logged, never stored outside the auth module. |
| S5 | **Errors.** A `FORBIDDEN` or `NOT_FOUND` error for a held collection drops it from the provider's set (no retry loop); the page shows what its own reads answer. |
| S6 | **No socket without a reason.** The provider opens no socket while no collection is held, and none for a user without `API_ACCESS` (`/api/me/permissions`), so the minimum-access user produces no 403 loop (spec p1/11 pitfall: no authenticated call in boot that can loop). |

## Every read path (definition of done)

Realtime delivery is a read path from this slice on. The rules built after it apply to it:

| Slice | What it adds to realtime |
|---|---|
| 14 (Cedar) | The subscribe decision and `Rows(p)` come from the compiled policy set; its residual predicates must be evaluable in memory (the dual-evaluator corpus grows with its operators); a policy set change is a `ConfigChanged`, so scopes recompute. 14's `acceptance/authz/` cases add one realtime case: a profile without read on a collection gets `FORBIDDEN` on subscribe and no events. |
| 24 (FLS) | No data is sent, so nothing is masked. One decision is 24's: an `UPDATED` whose `changedFields` are all hidden from the subscriber is **not delivered** (else its timing discloses a hidden field's change). The per-event check takes `changedFields` for this. A `acceptance/authz/` FLS case covers it. |
| 25 (owner scope, caller types, guests) | Owner scope is one more predicate in `Rows(p)`; portal users get sockets like internal users (the route needs `API_ACCESS`; a portal profile without it gets `403`); a guest (anonymous) never gets a socket (the route is `auth: required`). A `acceptance/authz/` portal case covers it. |
| 21 (server-only fields) | Events already omit server-only fields; a predicate on one is undecidable in memory and re-reads (above). |

Read paths built before this slice: none deliver realtime events, so nothing is retrofitted.

## Staging

The WebSocket route goes through the staging ingress to the edge (spec ops/homelab-staging §2):
Traefik passes upgrades without configuration; its idle timeout must stay above the ping
interval (30 s). The release check is V8 in `../ops/homelab-staging.md` §6 (added by this spec's
PR): with V6's token, open the socket through the ingress, subscribe, create a record, receive
`record.changed`, and stay open for 90 s.

## 2. Behavior to keep

**compat dropped (Craig 2026-11-02): revisit before build**: R1 (the root path and `?token=`), R2–R4 (the message shapes) and R7–R8 (the
error texts) are today's shapes, kept as external contract.

| # | Rule | Reference |
|---|---|---|
| R1 | The socket is `wss://<api origin>/ws/realtime?token=<access token>`, on the API origin's root (no slug); messages are JSON objects in text frames. | `kelta-gateway/src/main/java/io/kelta/gateway/config/WebSocketConfig.java:22`; `GWS/RealtimeWebSocketHandler.java:56-59`; `DOC` |
| R2 | `{"action":"subscribe","collection":"<name>"}` answers `{"action":"subscribed","collection":"<name>"}`; that collection's changes follow. | `GWS/RealtimeWebSocketHandler.java:170-173`; `KA/platform/tests/presence.spec.ts` |
| R3 | `{"action":"unsubscribe","collection":"<name>"}` answers `{"action":"unsubscribed","collection":"<name>"}`, and that collection's changes stop; other subscriptions stay. | `GWS/RealtimeWebSocketHandler.java:178-181` |
| R4 | A change is `{"event":"record.changed","collection","changeType":"CREATED"\|"UPDATED"\|"DELETED","recordId","timestamp"}`, after commit. | `GL/RealtimeBridge.java:88-104`; `DOC` |
| R5 | A socket receives the changes of the collections it subscribed to only. | `GWS/SubscriptionManager.java:36` (routing by tenant and collection) |
| R6 | A socket receives its own tenant's changes only; the tenant is the token's. | `GWS/RealtimeWebSocketHandler.java:71`; `GWS/SubscriptionManager.java` (routing key `tenantId:collection`) |
| R7 | An unknown action answers `{"action":"error","message":"Unknown action: <action>"}`; the socket stays open. | `GWS/RealtimeWebSocketHandler.java:192` |
| R8 | A malformed message answers `Invalid message format`; no action `Missing action`; a subscribe or unsubscribe without collection `Missing action or collection`; the socket stays open. | `GWS/RealtimeWebSocketHandler.java:144`, `:149`, `:196` |
| R9 | At most 50 subscriptions per socket; the 51st answers `Subscription limit reached`. | `GWS/SubscriptionManager.java:27`; `GWS/RealtimeWebSocketHandler.java:175`; `DOC` |
| R10 | At most 100 sockets per tenant per process; more are refused. | `GWS/SubscriptionManager.java:28`, `:54-56`; `DOC` |
| R11 | A socket is closed with `4001` when its token expires; an expired token cannot open one. | `GWS/RealtimeWebSocketHandler.java:35`, `:73`, `:111-112` |
| R12 | Invalidation only: the client refetches through the read API; it never caches pushed data. | `.claude/docs/conventions.md` (realtime rule); `UR/RealtimeProvider.tsx:80`, `:96`; `DOC` |
| R13 | The client reconnects with backoff from 1 s to 30 s, with a fresh token, and resubscribes. | `UR/RealtimeClient.ts:53`, `:222-223`, `:249-250` |
| R14 | A second subscribe of the same collection is answered again and changes nothing. | `GWS/SubscriptionManager.java:33` (a set per session) |
| R15 | A closed socket's subscriptions end. | `GWS/SubscriptionManager.java` (`removeSession`) |
| R16 | No event for a write that did not commit. | spec p1/05 (outbox); today: after-commit publish |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **kn-core serves the socket behind the edge** (D1); the gateway served it itself. | no | Every authorization input is in core; later authorization slices cover realtime by covering core's read paths. |
| C2 | **No record data.** `data` and `payloadOmitted` are gone from `record.changed`; today the bridge sends `data` unless the collection has masked fields, is owner-scoped, or the event was slim (`GL/RealtimeBridge.java:51-104`). Decided by the Phase 2 plan (row 02: "invalidations (never data)"; inventory `edge.realtime`). | yes: a client that read `data` must refetch | One authorization path for data, the read API's; no field security or masking logic in a push path; today's own UI already refetches (R12). |
| C3 | **Each event is checked against the subscriber's read access to that record** when it is delivered (scope `All`/`Rows`; the per-event check). Today any subscriber gets every change of any collection of the tenant (only the data is held back). | yes: a restricted user gets fewer events | Record-level authorization on every read path (Phase 2 DoD); an event's id and timing are data too. |
| C4 | **The handshake is refused with an HTTP status** before the upgrade: `401` for no, an invalid, expired or revoked token, a PAT, or two credentials; `403` without `API_ACCESS`; `400`/`405` for a bad upgrade. Today the gateway upgrades, then closes with `1008` (`GWS/RealtimeWebSocketHandler.java:56-81`). | yes: a browser sees close `1006` instead of `1008` | The edge checks every request before it reaches a service; nothing is tunnelled for an unauthenticated caller. |
| C5 | **A subscribe is answered as a list read of the collection is**: `NOT_FOUND` for an unknown or inactive collection, `FORBIDDEN` without read access, with the list path's detail. Today any name subscribes, even a collection that does not exist or the caller cannot read. | yes: a new `error` for those cases | The same decision as the list path, one function. |
| C6 | **Errors carry `code`** (`INVALID_MESSAGE`, `UNKNOWN_ACTION`, `NOT_FOUND`, `FORBIDDEN`, `SUBSCRIPTION_LIMIT`) and the `collection` they concern, beside today's `message`. | additive | A client can branch without matching text. |
| C7 | **`API_ACCESS` is required** to open a socket (the route's permission); today any valid token opens one. | yes: `403` for a user without it | The socket reads data; every data route needs `API_ACCESS` (spec p1/10 R8). |
| C8 | **The tenant comes from the verified token at the edge** (`tenantFrom: credential`, E6), checked against `iss` and `aud` as on slug routes; today the handler reads the unverified-for-tenant `tenant_id` claim after decoding. | no | One verification code path; a token is valid for one tenant only. |
| C9 | **More close codes**: `4001` also on revocation, an inactive user, lost `API_ACCESS` or an unroutable tenant (today: expiry only); `1012` on shutdown; `1013` for connection limits (today `1008`); `1009`, `1003`, `1008` for frame and rate limits. | yes | A client can tell "re-authenticate" from "back off" from "fix the client". |
| C10 | **Limits are settings** (§ Settings): today's two constants plus per-user, per-process, frame size, message rate, send queue and ping interval. | only when changed | Rule 1. |
| C11 | **Fan-out from JetStream on every core replica** (one ordered consumer on `kelta.record.changed.>` per replica); today each gateway pod subscribes to NATS core subjects. | no | Survives a NATS reconnect without loss (resume at last sequence + 1); the record events are already in `KELTA_RECORDS`. |
| C12 | **Backpressure**: a bounded send queue per socket; on overflow the queue is replaced by one `resync`; pings detect dead peers. Today the session's send is unbounded. | yes: the new `resync` message | A slow client cannot grow a replica's memory, and is not disconnected for it. |
| C13 | **Resync on reconnect**: after a reconnect the client refetches each collection when its `subscribed` arrives (and on `resync`). Today's client resubscribes but refetches nothing, so changes during the gap are lost on screen (`UR/RealtimeClient.ts`). | shell only | Nothing is replayed server-side (D5); a refetch is the one correct answer to a gap. |
| C14 | **Credential sources**: also `Authorization: Bearer` (for clients that can set headers); never both; the `token` parameter only on `ws` routes; stripped before core and redacted in logs. Today: the query only, and the gateway logs the URL. | additive | Non-browser clients should not put tokens in URLs; a token in a URL must not reach logs. |
| C15 | **Losing read access while subscribed** sends `FORBIDDEN` with the collection and ends the subscription; losing the user's access closes the socket with `4001`. Today a subscription outlives any permission change. | yes | Rule 3: authorization changes broadcast; a socket is a long-lived read. |
| C16 | **Presence and chat actions are unknown** (`UNKNOWN_ACTION`). Today the socket also serves `presence.join`/`leave`/`heartbeat` and `chat.join`/`leave`. | yes | Presence is `later` (no usage signal); chat belongs to the telehealth module (Phase 4). §4. |
| C17 | **No config channel**: config collections' changes reach the shell as `record.changed` of those collections (`ui-routes`, `ui-setup-categories`, …), which the shell subscribes to like any collection. | no (new in Kelta Next either way) | The plan row named a config channel for slice 33; the record events already carry every API write to a config collection (§4 → Cut). |
| C18 | **Stated delivery guarantees**: at least once after commit, per-record order, p99 under 1 s from commit, nothing replayed across a reconnect. Today: best effort, no stated bound. | no | A contract a client can rely on (`asyncapi/realtime.v1.yaml`). |
| C19 | **No `/{slug}/ws/realtime` alias.** Today's slug-stripping `WebFilter` also routes the slug-prefixed path to the socket by accident; Kelta Next serves the documented root path only (the shell's `/{slug}/**` pages own the other). | rarely: no documented client uses it | One URL; spec p1/11's page routes. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Presence (`presence.join`, `presence.leave`, `presence.heartbeat`, `presence.changed`, `PresenceService`, `kelta.presence`, `KELTA_PRESENCE`) | `later` (reviewed: no usage signal). Its seam: a presence feature adds actions to this socket's protocol and a NATS KV of viewers; nothing here blocks it. | inventory `edge.presence`; `GWS/PresenceService.java` |
| Chat channels (`chat.join`, `chat.leave`, conversation routing, `MAX_CONVERSATIONS_PER_SESSION`, the bridge's `chat-` skip) | Chat is the telehealth module's (Phase 4, module channels through protocol v2). The `chat-` skip existed because any subscriber received every collection's changes; the per-event check (C3) replaces it generically. | `GWS/RealtimeWebSocketHandler.java:160-168`, `:207`; `GWS/SubscriptionManager.java:30`; `GL/RealtimeBridge.java:58` |
| `data` and `payloadOmitted` in events; the `containsMaskedFields` and `ownerScoped` data suppression | C2: no data is sent, so there is nothing to suppress. | `GL/RealtimeBridge.java:51-104` |
| PATs on the socket | E3; today's handler accepts JWTs only as well. Integrations that need changes use webhooks and flows (Phase 3). Q1. | `GWS/RealtimeWebSocketHandler.java:59-66`; `DOC` |
| The slug-prefixed socket path | C19. | `kelta-gateway/.../filter/TenantSlugExtractionFilter.java` (`WebFilter`) |

**Cut, covered by an existing feature:**

| Item | Done by | Why the job is still done |
|---|---|---|
| A config channel for slice 33's route changes (plan row 02) | `record.changed` on `ui-routes` and `ui-setup-categories`, subscribed by the shell's chrome (S1) | Every API write to a config collection already emits its record event (spec p1/05 C5), with the same authorization. A package install (`migrate`) emits only `ConfigChanged` (spec p1/03 §9, note 3), but in Phase 2 it runs only before a rollout, whose `1012` reconnects every socket and resyncs it (S3). Phase 4's runtime module install adds the loader's tenant `ConfigChanged` to the consumer when it needs it. |
| Server-side replay on reconnect (resume tokens, `since` sequence) | resync (C13) | Events are invalidations: refetching the subscribed collections is the complete answer to any gap, needs no per-socket JetStream consumer, and costs a few list reads per reconnect. Make-before-break on token refresh (S4) avoids the gap entirely in the common case. |

## 5. Open questions

### Product decisions for Craig

- **Q1. PATs on the socket.** Should integrations (server-side clients with a PAT) be able to
  open the realtime socket? Today they cannot (JWT only), and the public docs say so.
  *Recommendation:* no, not in Phase 2. A PAT is long-lived and would sit in a URL for browser
  clients; server-side integrations get changes through outbound webhooks and flows (Phase 3).
  If wanted later, it is one line in E3 plus `Authorization`-only PATs (never the query).
  **Decided (Craig, 2026-11-02): JWT only.** The socket refuses PATs in Phase 2 (E3).

### Design calls (recommended; the reviewer may overturn)

- **D1. The socket lives in kn-core behind the edge** (§1). Rejected: the edge terminating the
  socket and asking core per event.
- **D2. The root path only, with the tenant from the token** (E6, C19). Rejected: a
  `/{slug}/ws/realtime` route (the URL as the tenant's source) beside the root one: two routes
  for one socket, and the root one is the contract anyway (**compat dropped (Craig 2026-11-02): revisit before build**).
- **D3. The token in the query is accepted, stripped and redacted** (E2, E10). Rejected: a
  one-time ticket (`POST` for a ticket, then `?ticket=`): one more endpoint and store for the
  same exposure window, and today's clients send `?token=` (**compat dropped (Craig 2026-11-02): revisit before build**). Rejected: the token in
  `Sec-WebSocket-Protocol`: a header proxies log and a misuse of the field.
- **D4. Core learns expiry and revocation from two assertion claims** (`cexp`, `cjti`) instead
  of re-verifying the token: core never sees a credential (spec p1/06 caller identity).
- **D5. Resync, not replay** (§4 → Cut).
- **D6. A full send queue becomes one `resync`**, not a close (C12): the client recovers without
  a reconnect storm.
- **D7. Limits count per replica** (§ Settings).
- **D8. Any tenant `ConfigChanged` recomputes that tenant's scopes** (§ Scope changes): no list of
  authorization-relevant collections to keep in sync with the authorization code.
- **D9. An undecidable `DELETED` is not delivered** (§ Per-event check).
- **D10. Connection limits answer `101` then `1013`**, not `429` before the upgrade: a browser
  cannot read a handshake's status, and 1013 means "back off".
- **D11. No `Origin` check** (§ Edge, "Not done").
- **D12. One socket per tab**, no `SharedWorker` or `BroadcastChannel` sharing across tabs: the
  per-user limit (20) covers normal use, and a shared worker complicates token handling.

### Contradictions with other specs

- **X1. Spec p1/10 → Tenant resolution**: "A credential never selects a tenant: it must match the
  URL's." E6 adds the one exception, for a tenantless `ws` route with `tenantFrom: credential`.
  kn-edge `docs/` and spec p1/10's Tenant resolution get a sentence pointing here.
- **X2. Spec p1/10 → Forwarding → Path**: "The request target is forwarded byte for byte." A
  `ws` route with `tenantFrom: credential` forwards under `/{slug}` and drops the `token`
  parameter (E6, E10); every other route is unchanged.
- **X3. Spec p1/06 → Caller identity contract**: the assertion gains the optional claims `cexp`
  and `cjti` (kn-protocol `kn-assertion.v1`, merged). kn-sdk-rust's verifier must accept them
  (it must not refuse unknown claims) before kn-edge sends them: kn-sdk-rust's release comes
  first, then kn-core and kn-edge pin it.
- **X4. kn-protocol `record-changed.v1` description** says "kn-edge's realtime bridge forwards
  these events": kn-core does (C1). Fix the sentence with the next kn-protocol change.
- **X5. Plan row 02** names "a config channel that slice 33 pushes route changes on": cut (C17).
  Row 33 "live updates pushed over the realtime socket" holds: the shell subscribes to
  `ui-routes`.

## 6. Test map

Black-box tests are in kn-acceptance (kelta-io/kn-acceptance#43). `@contract` cases run on
today's Kelta and Kelta Next (**compat dropped (Craig 2026-11-02): revisit before build**); the `kn/` cases on Kelta Next only, and skip until this slice is
built (`KN_PHASE=2` with `KN_SLICES` unset or naming `p2/02`, or `KN_PHASE>=3`). Internal tests
are named as the implementer should write them (`<crate>::<module>::<test>`).

**`@contract` results on today's Kelta** (reference `main-73425a2`, 2026-11-02, two runs on fresh
stacks): `platform/tests/presence.spec.ts` five realtime cases, 5/5 and (with the plain stack's
`make contract`) 9/9 with tenant isolation.

| Rule | Test | Where |
|---|---|---|
| R1 | `platform/tests/presence.spec.ts › Realtime and presence › a collection subscriber receives a record's change @contract`; `acceptance/edge/tests/realtime.spec.ts › Realtime handshake › a token in the query opens the socket` | `@contract`; Kelta Next |
| R2 | `presence.spec.ts › … › a collection subscriber receives a record's change @contract`; `acceptance/platform/tests/realtime.spec.ts › Realtime (kn-core) › a subscribe is answered as a list read of the collection is` | `@contract`; Kelta Next |
| R3 | `presence.spec.ts › … › an unsubscribed collection's changes no longer reach the socket @contract`; `acceptance/platform/…/realtime.spec.ts › an unsubscribe of a collection not subscribed is answered` | `@contract`; Kelta Next |
| R4 | `presence.spec.ts › … › a collection subscriber receives a record's update and delete @contract`; `acceptance/platform/…/realtime.spec.ts › an event carries the change and no record data` | `@contract`; Kelta Next |
| R5 | `presence.spec.ts › … › a subscriber receives changes of the collections it subscribed to only @contract` | `@contract` |
| R6 | `presence.spec.ts › Realtime tenant isolation › a subscriber receives its own tenant's changes only @contract`; `acceptance/edge/…/realtime.spec.ts › another tenant's token opens that tenant's socket`; `realtime::it::events_never_cross_tenants` | `@contract`; Kelta Next; kn-core integration |
| R7 | `presence.spec.ts › … › an unknown action is answered with an error` (both stacks, untagged); `acceptance/platform/…/realtime.spec.ts › presence and chat actions are unknown` | reference + Kelta Next; Kelta Next |
| R8 | `acceptance/platform/…/realtime.spec.ts › a malformed message is answered with an error and the socket stays open`; `realtime::protocol::tests::parse_errors_keep_todays_texts` | Kelta Next; kn-core unit |
| R9 | `acceptance/platform/…/realtime.spec.ts › the subscription limit is a setting`; `realtime::registry::tests::fifty_first_subscription_is_refused` | Kelta Next; kn-core unit |
| R10 | `acceptance/platform/…/realtime.spec.ts › the connection limit per tenant is a setting`; `realtime::registry::tests::tenant_user_and_process_limits_close_1013` | Kelta Next; kn-core unit |
| R11 | `acceptance/platform/…/realtime.spec.ts › a socket is closed with 4001 when its token expires`; `acceptance/edge/…/realtime.spec.ts › an expired token answers 401`; `realtime::it::closes_4001_at_cexp` | Kelta Next; kn-core integration |
| R12 | `acceptance/ui/tests/end-user/realtime.spec.ts › Realtime updates › an open list shows a record created elsewhere`, `› an open record page shows a change made elsewhere`; `src/realtime/provider.test.ts › invalidates the collection's list and record keys` | Kelta Next; kn-shell unit |
| R13 | `acceptance/ui/…/realtime.spec.ts › after a gap the list shows a record created while the socket was down`; `src/realtime/client.test.ts › backoff doubles from 1 s to 30 s with full jitter` | Kelta Next; kn-shell unit |
| R14 | `acceptance/platform/…/realtime.spec.ts › a subscribe is idempotent` | Kelta Next |
| R15 | `realtime::registry::tests::close_removes_every_subscription` | kn-core unit |
| R16 | `realtime::it::rolled_back_write_sends_nothing` | kn-core integration |
| C1 | `kn/tests/edge.rs › a_socket_through_the_edge_reaches_core_as_the_user` (kn-dev `kn`); every `kn/platform` realtime case runs through the edge | kn integration; Kelta Next |
| C2 | `acceptance/platform/…/realtime.spec.ts › an event carries the change and no record data`; `realtime::protocol::tests::record_changed_has_exactly_five_members` | Kelta Next; kn-core unit |
| C3 | `realtime::check::tests::rows_scope_matrix` (the table in § Per-event check, every cell), `realtime::check::tests::undecidable_create_rereads_as_subscriber`, `::undecidable_delete_is_not_delivered`, `realtime::it::narrowing_hook_filters_events` (a test access hook that narrows by owner), `query::eval::tests::sql_and_memory_agree` (the corpus); slice 14 adds `acceptance/authz/` › realtime | kn-core unit and integration |
| C4 | `acceptance/edge/…/realtime.spec.ts › a handshake without a token answers 401`, `› an invalid token answers 401`, `› an expired token answers 401`; `presence.spec.ts › … › a socket without a valid token is closed with 1008` (today's Kelta only) | Kelta Next; reference |
| C5 | `acceptance/platform/…/realtime.spec.ts › a subscribe is answered as a list read of the collection is`; `realtime::it::subscribe_decision_equals_list_decision` (one corpus through both) | Kelta Next; kn-core integration |
| C6 | `acceptance/platform/…/realtime.spec.ts › a malformed message …`, `› presence and chat actions are unknown`, `› the subscription limit is a setting` | Kelta Next |
| C7 | `acceptance/edge/…/realtime.spec.ts › a user without API_ACCESS is refused 403` | Kelta Next |
| C8 | `acceptance/edge/…/realtime.spec.ts › another tenant's token opens that tenant's socket`; kn-edge-core `tenant::tests::credential_tenant_checks_iss_aud_and_routable`, `::unknown_or_suspended_tenant_in_token_is_401` | Kelta Next; kn-edge unit |
| C9 | `acceptance/platform/…/realtime.spec.ts › a binary frame closes the socket with 1003`, `› a message over the size limit closes the socket with 1009`, `› a revoked token's socket is closed with 4001`; `realtime::it::inactive_user_closes_4001`, `::lost_api_access_closes_4001`, `::suspended_tenant_closes_4001`, `::shutdown_closes_1012`, `::rate_limit_closes_1008` | Kelta Next; kn-core integration |
| C10 | `acceptance/platform/…/realtime.spec.ts › the subscription limit is a setting`, `› the connection limit per tenant is a setting`; kn-core package check: every `realtime.*` definition loads (`metadata::package::tests`) | Kelta Next; kn-core unit |
| C11 | `acceptance/platform/…/realtime.spec.ts › every socket receives the change, whichever replica serves it` (two core replicas on split and on the gate's all-in-one ×2); `realtime::it::two_instances_fan_out` | Kelta Next; kn-core integration |
| C12 | `realtime::socket::tests::full_queue_becomes_one_resync`, `::no_pong_for_two_intervals_closes`; `realtime::it::reloaded_sends_resync` | kn-core unit and integration |
| C13 | `acceptance/ui/…/realtime.spec.ts › after a gap the list shows a record created while the socket was down`; `src/realtime/provider.test.ts › resubscribes and invalidates on subscribed after a reconnect`, `› resync invalidates every held collection` | Kelta Next; kn-shell unit |
| C14 | `acceptance/edge/…/realtime.spec.ts › a token in the Authorization header opens the socket`, `› a token in both the header and the query answers 401`, `› two token parameters answer 401`, `› a token in the query of an http route is not read`; kn-edge-core `forward::tests::ws_target_drops_token_param`, `log::tests::token_param_is_redacted` | Kelta Next; kn-edge unit |
| C15 | `realtime::it::lost_read_access_sends_forbidden_and_unsubscribes` (a profile change through the API, the `ConfigChanged` handler), `::deleted_collection_sends_not_found` | kn-core integration |
| C16 | `acceptance/platform/…/realtime.spec.ts › presence and chat actions are unknown` | Kelta Next |
| C17 | slice 33's `ui-runtime/` case (an open shell rebuilds its router on a `ui-routes` change); here `acceptance/ui/…/realtime.spec.ts › one socket serves the tab across pages` | Kelta Next |
| C18 | `realtime::it::per_record_order_is_commit_order`; the latency histogram in `realtime::it::two_instances_fan_out` (p99 < 1 s on the test stack, reported, not asserted) | kn-core integration |
| C19 | kn-core package check `metadata::package::tests::realtime_socket_is_the_only_ws_route` (root base, no slug route for `/ws/realtime`) | kn-core unit |
| E1 | kn-routes `validate::tests::ws_route_rules` (GET only, service target, auth required, cors edge); kn-edge `registry::tests::ws_is_refused_in_phase_1` becomes `::ws_route_is_accepted` | kn-sdk-rust and kn-edge unit |
| E2 | `acceptance/edge/…/realtime.spec.ts › a token in both the header and the query answers 401`, `› two token parameters answer 401` | Kelta Next |
| E3 | `acceptance/edge/…/realtime.spec.ts › a personal access token answers 401` (needs `PAT_TOKEN`, slice 01) | Kelta Next |
| E4 | `acceptance/edge/…/realtime.spec.ts › a token in the query of an http route is not read` | Kelta Next |
| E5 | `acceptance/edge/…/realtime.spec.ts › a user without API_ACCESS is refused 403` | Kelta Next |
| E6 | `acceptance/edge/…/realtime.spec.ts › another tenant's token opens that tenant's socket`; kn-edge-core `tenant::tests::credential_tenant_*`; kn-routes `validate::tests::tenant_from_credential_only_on_tenantless_ws` | Kelta Next; unit |
| E7 | `acceptance/edge/…/realtime.spec.ts › a request without an upgrade answers 400`, `› an unsupported WebSocket version answers 400`, `› a method other than GET answers 405` | Kelta Next |
| E8 | `acceptance/edge/…/realtime.spec.ts › an upgrade on an http route is not tunnelled`; kn-edge `proxy_it::ws_burst_2000_no_resets` (M2), `proxy_it::ws_tunnel_ends_at_idle_timeout`, `::non_101_from_core_passes_through` | Kelta Next; kn-edge integration |
| E9 | `acceptance/edge/…/realtime.spec.ts › no extension and no subprotocol is negotiated` | Kelta Next |
| E10 | kn-edge-core `assertion::tests::ws_route_adds_cexp_and_cjti`, `forward::tests::ws_target_drops_token_param`, `log::tests::token_param_is_redacted`; kn-sdk-rust `kn_service::assertion::tests::accepts_cexp_and_cjti` | unit |
| S1 | `acceptance/ui/…/realtime.spec.ts › one socket serves the tab across pages`; `src/realtime/provider.test.ts › subscriptions are reference-counted` | Kelta Next; kn-shell unit |
| S2 | `acceptance/ui/…/realtime.spec.ts › an open list shows a record created elsewhere`; `src/realtime/provider.test.ts › coalesces events per collection` | Kelta Next; kn-shell unit |
| S3 | `acceptance/ui/…/realtime.spec.ts › after a gap …`; `src/realtime/client.test.ts › 1012 reconnects at once with jitter` | Kelta Next; kn-shell unit |
| S4 | `acceptance/ui/…/realtime.spec.ts › after a 4001 close the provider reconnects with a fresh token`; `src/realtime/client.test.ts › token refresh opens the new socket before closing the old` | Kelta Next; kn-shell unit |
| S5 | `src/realtime/provider.test.ts › forbidden drops the collection without retry` | kn-shell unit |
| S6 | `src/realtime/provider.test.ts › no socket without API_ACCESS or a held collection` | kn-shell unit |

**Fixtures the Phase 2 gate needs** (slice 39's `acceptance/gate/env.sh`): kn/edge `PAT_TOKEN` (a tenant A
PAT, slice 01), `NO_API_ACCESS_TOKEN` and `EXPIRED_TOKEN` (already mapped); kn/platform
`SOCKET_REVOCABLE_TOKEN` (an access token from its own sign-in, as `REVOCABLE_TOKEN`) and
`SHORT_LIVED_TOKEN` (an access token from a client whose `accessTokenTtlSeconds` is 120, minted
just before the suite), `MEMBER_TOKEN`, `PLATFORM_TOKEN` and `ALLOW_MUTATION=1` (already mapped).
`acceptance/gate/p1.yaml` excludes the three new `kn/` files as later-phase work (status `proposed`,
kelta-io/kn-acceptance#43); `p2.yaml` lists them.

## 7. Contracts touched

- **kn-protocol** (kelta-io/kn-protocol#21, merged): `asyncapi/realtime.v1.yaml` (new; external
  contract for today's parts; **compat dropped (Craig 2026-11-02): revisit before build**), `schemas/realtime/realtime-client-message.v1.schema.json` and
  `realtime-server-message.v1.schema.json` (new), `schemas/internal/edge-route.v1.schema.json`
  (`tenantFrom`, `kind` `ws` described), `schemas/internal/kn-assertion.v1.schema.json` (`cexp`,
  `cjti`), `packages/protocol/src/index.ts` (`RealtimeClientMessage`, `RealtimeServerMessage`),
  `asyncapi/internal.v1.yaml` (header comment). X4's sentence fix is pending.
- **kn-core package data**: `routes.json` (`realtime.socket`), `package.json`
  (`settingNamespaces` + `realtime`), `platform/setting-definitions.json` (the nine `realtime.*`
  definitions).
- **kn-sdk-rust**: `kn-routes` (the `ws` rules, `tenantFrom`), `kn-service` (the verifier accepts
  `cexp` and `cjti`).
- **The Pingora fork**: patch (f), the M2 fix, with its upstream issue.

## 8. Docs to update

- kn-core `CLAUDE.md` and `.claude/docs/`: the `realtime` module (socket registry, consumer,
  per-event check, settings, metrics); the rule "a new read path's authorization also covers the
  realtime check".
- kn-edge `docs/`: `ws` routes, `tenantFrom`, the credential in the query and its redaction, the
  tunnel's limits; `docs/pingora.md`: the M2 patch and the burst test's result.
- kn-shell `CLAUDE.md`: `src/realtime/` (the provider, `useRealtimeCollection`), a security path.
- kn-dev `CLAUDE.md` → `kn serve`: the loopback listener also serves core's socket (the edge
  tunnels to it); rule 10's security path list gains kn-shell `src/realtime/**` (done 2026-11-02,
  Craig's decision; kn-shell `.github/CODEOWNERS` lists it, kelta-io/kn-shell#10).
- [`../ops/homelab-staging.md`](../ops/homelab-staging.md) §6: V8 (done in this spec's PR);
  homelab-argo `kelta-next-staging/README.md` → Verify: V8.
- [`README.md`](README.md) row 02: this spec (done in this spec's PR), then the build's PRs.
- `inventory/features.yaml` `edge.realtime`: the `planned:` note (done here); the kn-acceptance
  test ids once `extract_acceptance.py` reads kelta-io/kn-acceptance#43 (`--sync-features`);
  `status` when built.
- `acceptance/gate/p1.yaml`: the three exclusions' status once Craig accepts them.
- This status line.
