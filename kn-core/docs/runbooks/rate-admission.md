# Rate admission

Spec: kn-dev `specs/p2/18-rate-limits.md`. Every budget is unlimited until an operator sets one, and
an unlimited deployment needs nothing here.

## Before the first limit

A finite budget needs the database clock `kn_infra.rate_clock_sample_v1()` and an installed
authority. Without them a finite path answers `503 RATE_LIMIT_UNAVAILABLE`; readiness, liveness and
unlimited paths are not affected.

1. A cluster operator installs the provider (kn-dev `clock-provider/README.md`).
2. Run `kn rate-admission install`. It needs only `DATABASE_*`, verifies the ABI and grants, records
   the authority and sets `edge.rate-limit.authority-installed`. A rerun changes nothing.
3. Run `kn rate-admission check`. It writes nothing. It lists finite values, stored nulls, a share
   with no budget, and a tenant with one guest budget.

Exit codes for all three commands: `0` success, `1` a check failed, `2` a refused argument.

`install` refuses when the install marker exists but the authority row is gone: that is lost
history, and recreating the row would forget debt. Restore the database.

## The URL-client authorize budget (optional)

A URL client (kn-dev spec p8/07: an MCP client such as Claude, whose `client_id` is the `https` URL
of its client metadata document) makes kn-identity fetch that document on its authorize request,
before anyone signs in. kn-identity's own caps bound the fetches (`identity.client-metadata-documents.*`:
per host, concurrent, per minute, a cache). An operator who wants a per-address bound as well, and
has installed the authority above, adds one rule to the platform value of
`edge.rate-limit.ip-path-budgets`:

```json
{"surface": "issuer", "pathPrefix": "/oauth2/authorize", "urlClient": true, "requestsPerMinute": 30, "burst": 30}
```

It counts only a URL client's authorize requests per client address (a `GET` whose `client_id`
starts with `https://`, and every `POST`); a registered client's authorize and the sign-in page
spend nothing. 30 a minute with a burst of 30 is well above one person signing in, including
retries. Keep the list's other rules when adding it. Nothing seeds it: without the authority it
would answer `503 RATE_LIMIT_UNAVAILABLE` to every URL client, and `kn rate-admission clear
edge.rate-limit.ip-path-budgets` takes it out again (with every other path rule).

## Closing a limit in an outage

`kn rate-admission clear <key> [--tenant <id> | --tier <code>]` writes `null` (`[]` for the rule list) with only the database and broadcasts it,
so it works when the API is unavailable. It exits `1` after committing when a narrower value still
wins: clear that one too. For a guest budget, `null` closes guests.

## After a clock fault

A reboot, a failover or a clock that moves back turns the authority to `RECOVERING`. Finite paths
answer `503` while it proves that the worst debt has drained, measured by the new clock and reduced
by the declared drift. Members reopen first. Guests reopen when their own debt has drained.
A second fault restarts the wait and keeps the largest debt. Nothing here needs an operator.

## Sizing the PAT budget

`edge.rate-limit.pat-lookup-per-minute` spends only on a cold lookup that reaches core; a cached
token spends nothing. Set it above the rate at which legitimate clients behind one address start new
tokens. A denied address gets `429` with no lookup.

## Flow record tools

A flow's record tool call spends the tenant's budget too, one unit a call as the run's actor (kn-dev
spec p3/06 D5), since one admitted request can start a run of many calls. Where the authority
cannot answer, or the budget is spent, the call is `Record.Busy` and its retry waits for the
budget's retry time; a run whose retries run out fails with `Record.Busy`. Size `quota.api-calls-per-day`
for the tenant's flows as well as its clients.

## Tombstones

A context leaves a tombstone, which keeps a replayed sequence from debiting again. The table is
capped at 2^20 rows, and a full table answers `503 capacity` on finite paths. The spec reclaims rows
through a credential-generation fence, which is not built yet: today a full table stays closed until
an operator removes tombstones of expired contexts by hand, after rotating the internal credential.
