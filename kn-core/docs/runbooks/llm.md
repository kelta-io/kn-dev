# Runbook: the LLM step

Spec: kn-dev `specs/p10/12-llm-step.md`. The flow tool `llm.complete` calls a model an
`llm-models` item names, through `kn-egress`, with the model's own credential.

## A call is refused before it goes

| Error | Look at |
|---|---|
| `Llm.Disabled` | `llm.platform-enabled` (platform) and `llm.enabled` (tenant, default off). |
| `Llm.PromptRetired` | The prompt version is `RETIRED`; publish a new version or name another. |
| `Llm.DestinationBlocked` | The model's host is not in `egress-hosts` for the tenant any more, or the platform policy (`net.egress.allowed-ports`, `net.egress.denied-cidrs`, `apis.call.private-hosts`) blocks it. |
| `Llm.CredentialUnavailable` | `cause` is the vault reason: `missing`, `inactive`, `no-secret`, `wrong-type` (only `api-key` and `bearer-token`), `binding-mismatch` (the credential's `baseUrl` is not the model's). |
| `Llm.LimitExceeded` | `cause` `input` (`llm.max-input-bytes` or the model's `limits.maxInputBytes`), `calls` (`llm.max-calls-per-run`, counted over the run tree) or `tokens` (`quota.llm-tokens-per-month`). |
| `Llm.BudgetExceeded` | The tenant's per-minute window (`llm.max-calls-per-minute`) is spent; the error carries `retryAfter`. |

## A flow loops or spends too much

Every attempt, repair and repeat after a crash is its own `llm-calls` row (`status` `STARTED`,
`SUCCEEDED`, `FAILED`); filter by `run` and read `cost`, `inputTokens`, `outputTokens`. A `STARTED` row
that never settled is a call whose answer was lost to a crash: the provider may have billed it.
Lower `llm.max-calls-per-run` or turn `llm.enabled` off for the tenant to stop all calls at once.

## Replaying a failed run on recordings

Set `llm.replay.mode` to `record` for the failing run, then `replay`: a call whose request hash has an
`llm-recordings` row is answered from it without any outbound call (`replayed: true`); a miss is
`Llm.ReplayMiss`. A recording holds model answers: it has the retention and field security of
`llm-calls`. `llm.recordings.max-per-tenant` bounds the count.

## Content kept

`llm.calls.record-content` is `none`, `output` (default) or `full`; `full` stores the rendered
messages and is for debugging only.
