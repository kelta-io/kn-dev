# Phase 2 integration notes

Part of the kn-dev agent guide ([`CLAUDE.md`](../../CLAUDE.md)). If this file and the code disagree,
trust the code and fix this file in the same PR.

## Phase 2 Notify integration

`kn` also composes `kn_notify::service`, declared module variables, private schema migrations,
`provision-notify-stream` after Identity's migration step and the Notify outbox relay. The
`outbox dead` operator includes `notify.outbox_dead`. Every SDK dependency across the combined
Cargo graph must retain one exact source reference. Never publish a candidate from mixed SDK
or Core sources.

Notify's public routes and its module routes join the shared loopback listener in `kn`; the edge
receives that loopback as `Upstreams.notify`. Explicit `KN_NOTIFY_URL`, `KN_NATIVE_MODULE_URLS` and
`KN_NOTIFY_INTERNAL_PORT` are refused by the combined serve command, and `KN_NOTIFY_INTERNAL_URL`
is declared by no service from Phase 4. Since spec p4/07 kn-notify is a native module: core
reaches it at `KN_NATIVE_MODULE_URLS` (`kn serve`: `http://127.0.0.1:<loopback>/modules/kn-notify`;
split: `http://kn-notify:8081/modules/kn-notify`, on kn-notify's internal listener) with signed
native calls. Core's job engine runs `kn-notify.email-log.retention` as `POST /jobs/email-log.retention`
there (spec p4/07 C21), so it runs in `kn` with nothing to set
(`kn/tests/notify.rs › core_runs_notify_jobs_through_the_loopback_listener`). A flow's
`kn-notify.email` step is kn-notify's action `POST /actions/email` (C20)
(`kn/tests/notify.rs › a_flow_email_step_reaches_the_smtp_sink_through_the_loopback_listener`), and
kn-identity's mail goes through core's port broker to `POST /ports/kn-notify.send/send` (C9, C25;
`› identity_mail_goes_through_core_to_notify`). Before Phase 4 the same jobs ran on kn-notify's
`/internal/**` routes behind `KN_INTERNAL_TOKEN`, which kn-notify 2 no longer serves. Split Notify
has a distinct internal listener on 8081 for its module routes, and trusts the edge's assertion
key for its public routes; it presents the internal token only on its own reads from core (C26).

Released Phase 1 compose files retain their original images and service set. Phase 2 adds
`compose.p2.yaml` (Mailpit, both topologies), `compose.split.p2.yaml` (Notify and its migration,
plus the Edge URL) and `compose.p2.gate.yaml` (no Mailpit host port). Every overlay declares
`x-kn-phase: 2`; source-candidate discovery and gate selection must include all applicable
overlays. Dev Mailpit binds only `127.0.0.1:${KN_DEV_MAILPIT_PORT:-8025}`; neither gate topology
publishes it. `KN_PHASE=2` makes stack-origin/fixtures configure the disposable Mailpit SMTP
sink with an `example.com` sender. The Phase 1 default never writes Notify settings.

`compose.p2.yaml` also replaces `postgres` with the clock provider image (`clock-provider/`, spec
p2/18) and adds the one-shot `kn-rate-admission`, which runs `kn rate-admission install` after
`kn-bootstrap`, so finite budgets answer on both topologies. A later-phase overlay's literal image
overrides the base file's in `distribution.py`. A candidate must pin the provider image as its
`postgres` infrastructure. The dev stack stays stock PostgreSQL, where a finite budget answers `503`.

The new Dev build credential is additive `KN_NOTIFY_DEPLOY_KEY`, appended in memory to the
existing opaque deploy-key pack. Preserve existing keys/secrets and never log their values.
Producer green checks and trusted main source evidence precede final pins. Mailpit acceptance
passed in both topologies with the full Phase 2 gate on 2026-11-11 (run 42879191033); the
coordinated Phase 2 tags and releases follow that gate (spec p2/39 R19), and a released
distribution with other digests needs its own validation.

## Field security (P2/24)

kn-core enforces field grants from the tenant's Cedar bundle on every read and write path (specs
`p2/24-*`). `acceptance/authz/tests/field-security.spec.ts` holds A1–A26 and the native fixtures
N1–N20 are in kn-core. `Actor::Platform` takes a `PlatformWriter`, so a repo moving its kn-core pin
past this slice uses a named writer: kn-identity's bootstrap uses `PlatformWriter::BOOTSTRAP`.

## Field protection (P2/21)

kn-core seals `encrypted` fields with the ring `FieldKeys`, read from `KELTA_ENCRYPTION_KEY` and
the optional `KELTA_ENCRYPTION_KEY_PREVIOUS` (runbook kn-core `docs/runbooks/field-keys.md`). A
repo moving its kn-core pin past this slice passes the ring to `kn_core::service`. `kn` builds it
in `config_from`, so a bad previous key exits `78`, and embeds `ProtectionCommand` as
`kn protection key-id|status|rewrap|clear`, through `kn_core::protection::protection_with`
(`kn::tests::protection_commands_are_declared`).

## Record history (P2/30)

kn-core writes a `data_record_version` row per write of a tracked collection, keyed by field identity,
and reads it through the record's authorization: gate, scoped record lookup, page, projection. A guest
is refused on every history route. Timeline sources are `activity-sources` rows, and a module adds one
through its package (kn-notify's email row). `kn.record-detail` holds the History tab and the timeline
as built-in parts; `BlocksNavigation.query` feeds them.

## View-runtime contracts (P2/29)

`acceptance/ui-runtime/` holds the view admission, validation and browser cases. The slice is
implemented in kn-core, kn-sdk-web and kn-shell. CI only typechecks and lists these cases; they
passed on local all-in-one and split stacks, and no gate run is implied. They are not in the closed implemented-platform cohort or its
frozen identity. `specs/p2/29-view-runtime.md` §8 records the build's departures from the
annex and what the proof does not yet cover.
