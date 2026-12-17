# Runbook: vendor connectors (kn-dev spec p10/16)

## What runs where

- A call enters through one function (`core_connectors::call::call`) from the doors: `POST /{slug}/api/connector-calls` (a module install), `POST /internal/connector-calls` (a system module with a signed system call) and flow tools `connector.<c>.<op>` (a flow run's call needs the run-as identity to hold `CALL_CONNECTORS`; otherwise `Connector.Forbidden`).
- Every call is a `connector_request` row. An async call (`mode: async`) enqueues a `connector.attempt` job in the same transaction (spec R15); the job sends, retries with backoff, polls (`poll`) and expires a `PENDING` request at `callbackTimeoutSeconds`.
- A vendor's result arrives at `POST /{slug}/connector-events/{connector}`, authenticated by the connector's signature scheme; the receiver answers one `401` for every failure and writes nothing before the signature verifies.
- An OAuth 2.0 token is minted by `connectors::oauth2::Minter` under a per-credential advisory lock (`connector-token:<tenant>:<credential>`): one pod refreshes, the others read the stored token. The lock is held across the bounded egress call (the token endpoint's timeout is the bound).

## Symptoms

| Symptom | Look at |
|---|---|
| Calls answer `Connector.Unavailable` / `Connector.AuthFailed` | the connector's credential test (`POST /api/connector-tests`); `kn.connector.token.refreshes{outcome}`; the credential's `lastUsedAt` |
| Inbound deliveries all `401` | `kn.connector.inbound{outcome}`; the connector's `inbound.scheme`, tolerance and the `webhook-secret` credential; clock skew |
| Requests stuck `QUEUED` | the job queue (`connector.attempt` jobs), `kn.jobs.*` metrics; an unarmed worker pool |
| Requests stuck `PENDING` | the connector's `poll` config and `callbackTimeoutSeconds`; orphaned events (`connector_event.matched = false`) |
| Table growth | `core.connectors.retention` runs as a dry run until its scheduled job's `armed` parameter is `true`; `connectors.requests.retention-days` |

## Operations

- **Arm retention:** set the `connectors-retention` scheduled job's parameter `armed` to `true` after reading one dry run's output (`matched`, `cutoff`).
- **Rotate an inbound secret:** write the new `webhook-secret` credential value; both the old and the new key verify during the credential's overlap window (spec R24). The stored OAuth 2.0 token is dropped when the client secret changes.
- **Emergency stop:** disable the connector (`enabled: false`); calls fail `Connector.Disabled` and are recorded, the receiver answers `401`.
- Never copy a request's `request`/`response` into a ticket without checking them: they are allowlisted and redacted, but `allowPii` members are stored.

## Testing against the stand-in

`compose/overlays/connectors.yaml` adds the vendor stand-in (`vendor.stand-in.test`); its admin API (`/_admin/state`, `/_admin/reset`) shows the calls, minted tokens and callbacks it saw. `KN_CONNECTORS=1` in `scripts/stack-origin.sh` approves its host. The system callers allowed to use `/internal/connector-calls` are the setting `connectors.system-callers` (default `["kn-notify"]`).
