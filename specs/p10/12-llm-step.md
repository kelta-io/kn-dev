# P10.12 — The LLM step: `llm.complete`, versioned models and prompts, validated output, cost records, budgets, review and replay

> **Status:** 🟡 Partly built (2026-12-18): the review gate is built (R27-R28). The dedicated provider fixture (R38), replay guard and flow tool schema (R30–R34) have follow-up coverage. See §9 for agent and org-tree coverage and remaining work. Originally ⚪ Draft (2026-12-15). Security slice: it opens a new outbound path that carries tenant data
> to a third party (`kn-egress` and a vault read capability, `core-vault/`), adds a platform writer
> (`core-metadata/src/actor.rs`) and a flow tool in `core-flow-runs`. Craig reviews the spec; the
> reviewer bot reviews it too. It also **reopens a product decision**: kn-ai was dropped on 2026-11-17 (ROADMAP,
> "no kn-ai, no kn-analytics"). This slice is **not** kn-ai: no chat, agents, tool calling, memory,
> embeddings or proposals, only one flow step with a bounded contract (§5 Q1).
> **Repos:** kn-protocol, kn-core (`core-flows`, `core-flow-runs`, `core-vault`, `core-metadata`, `core-settings`,
> a new crate `core-llm`), kn-sdk-rust (`kn-egress`, unchanged: used as is), kn-shell (seeded views), kn-dev
> (acceptance, the test stack's stand-in, inventory) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has no LLM step. Read at `origin/main` `2112f4cbd`: spec p6/10
> (the outbound API call: approved hosts, credential types, redaction, budgets, timeouts: this slice reuses every
> piece), p3/05 (the vault and `kn-egress`), p3/02 and p3/03 (flow tools and runs), p3/08 (waits), p3/11
> (approvals), p2/06 and `core-settings/src/quota.rs` (quotas, `QuotaMeter`), p8/04 (the agent parity guard),
> `core-flow-runs/src/tools.rs` (`ApiTool`, the precedent for a tool that calls out of the step's transaction).

"Spec pN/NN" names another slice and its terms are used as defined there: p6/10 (`apis`, `egress-hosts`,
`MANAGE_EGRESS`, the `api-key` and `bearer-token` credential types, `Api.*` errors, `api_call_budget`),
p3/05 (credential, binding, capability, `kn-egress`), p3/02 (`flow-tools`, `FLOW_*`), p3/03 (run, step, error
name, `callId`), p3/08 (wait), p3/11 (approval process, request), p2/06 (quota, `QuotaMeter`).

## 1. Scope

Inventory rows: new `core.flows.llm-step`, `core.flows.llm-models`, `core.flows.llm-prompts`.

**The jobs.** A tenant wants a flow to hand a piece of unstructured input (an email, a document's text, a
free-text note) to a language model and get back **structured data it can trust enough to act on**: fields
extracted from a letter, a category chosen from a fixed list, a summary of a case, a draft reply. It wants to
choose the model and change it without a deploy, to version the prompt and say which version a run used, to
see what every call cost, to cap spend and rate, to put a person between the model and the next step where the
stake is high, to switch the whole thing off in one place, and to run its tests with no model and no cost.
The model's answer is never an action: it is data that the flow validates, and that a person may approve.

**What this slice makes work.**

1. **`llm-models`** (config type): a named model endpoint, price and defaults, on an approved host with a vault
   credential.
2. **`llm-prompts`** (config type): a prompt as immutable numbered versions with a variable schema and an
   **output schema**.
3. **`llm.complete`** (a core flow tool): renders a prompt from the run state, calls the model through
   `kn-egress`, validates the answer against the output schema, records the call, and returns the data.
4. **`llm-calls`** (a system collection): one row per call with tokens, cost, latency, status, the prompt
   version and the model; the record a reviewer reads and an auditor counts.
5. **Controls**: a tenant switch and a platform kill switch, a monthly token quota, a calls-per-minute budget,
   a calls-per-run limit, an optional **human review gate** through approvals, and **record/replay** of
   responses for tests.

**Not in this slice** (§4): tool or function calling, agents, streaming, multiple providers in one call,
embeddings and retrieval, fine-tuning, a chat UI, confidence calibration, redaction of personal data before
the call.

**Gate suites moved:** none. Black-box cases in `acceptance/automation/tests/llm-step.spec.ts`
(`forSlice('p10/12')`) against a test-stack stand-in model (R38).

### Terms

| Term | Meaning |
|---|---|
| model | An `llm-models` item: protocol, base URL, provider model id, credential, price, defaults. |
| prompt | A named series of `llm-prompts` items, one per version. |
| call | One request to a model and its answer (or failure): one `llm-calls` row. A step may make more than one (R18). |
| rendered messages | The system and user text after variable substitution. |
| request hash | The SHA-256 of the canonical JSON of the call's protocol, provider model id, rendered messages, parameters and output schema. |
| review | A person's approval or rejection of a call's output before the flow continues (R27). |
| recording | A stored response keyed by request hash, used instead of a call in replay mode (R30). |

## 2. Behavior

There is nothing to keep from the reference. The rules are new.

### Models

| # | Rule |
|---|---|
| R1 | **`llm-models` is a tenant config type** (resource `/api/llm-models`, natural key `name`, `^[a-z][a-z0-9-]{0,39}$`): `displayName`, `description`, `protocol` (`x-kn-ref` to the read-only catalog `llm-protocols`, R3), `baseUrl` (an absolute `https` URL without userinfo, query or fragment, normalized as p3/05 C7; its `host:port` must be an approved host of p6/10 C2, else `400 egressHostNotApproved` at `/data/attributes/baseUrl`), `model` (the provider's model id, 1–200 characters), `credential` (`x-kn-ref` `{type: credentials, by: key, scope: tenant, onDelete: restrict}`, `credentialTypes: ["bearer-token", "api-key"]`, p3/05 C12; the secret must be **bound to this `baseUrl`**, p6/10 C6, else `400 credentialBindingMismatch`), `defaults` (`temperature?` 0–2, `maxOutputTokens`, `topP?`; with no temperature in the step, the prompt or the model, none is sent, recorded or hashed, since some models refuse the parameter), `limits` (`maxInputBytes`, `maxOutputTokens`), `pricing` (`inputPerMillionTokens`, `outputPerMillionTokens` as decimal strings, `currency` ISO 4217), `timeoutSeconds`, `active` (default `true`). A deleted credential or approved host a model uses is `409 IN_USE`. At most `quota.llm-models` items (default 20). |
| R2 | **Who writes a model.** Reading needs `VIEW_SETUP`, `MANAGE_LLM_MODELS` or `MANAGE_CREDENTIALS` (a credential's name write reads the models that bind it, as it reads `apis` and `oidc-providers`: a credential manager who could not read them could not create a credential); writing needs the new system permission **`MANAGE_LLM_MODELS`** ("Choose the outside language models this tenant's flows may send data to"; `setupGrade: true`, granted by core's package to `System Administrator` only). A model is a place tenant data can go, so it is an **access attribute** for config plans (p2/31 R21, R49): a PAT that creates, repoints (`baseUrl`, `credential`, `model`) or deletes one needs the session consent as p6/10 C15 does for `egress-hosts` (`403 DESTRUCTIVE_NEEDS_SESSION`). Three roles stay apart: `MANAGE_EGRESS` approves the host, `MANAGE_CREDENTIALS` binds the secret, `MANAGE_LLM_MODELS` names the model. |
| R3 | **`llm-protocols` is a catalog** (read-only to tenants, from core's package; each entry joins with its adapter in `core-llm`): `key`, `displayName`, `description`, `request` and `response` JSON Schemas of the **provider's wire shape as the adapter reads it**, `supportsOutputSchema` (the adapter passes the output schema as the provider's native structured-output parameter), `finishReasons` (the map from the provider's names to `stop`, `length`, `content-filter`, `other`), `usage` (where token counts are), `since`. Core ships the two common wire shapes as `messages` and `chat-completions`; a third is a package entry plus an adapter, not a tenant edit (rule 1: the choice of provider is data, the byte-level shape is code). |

### Prompts

| # | Rule |
|---|---|
| R4 | **`llm-prompts` is a tenant config type** with natural key `name:version` (`name` `^[a-z][a-z0-9-]{0,59}$`, `version` an integer ≥ 1; the composite follows `seal-rules`' `collectionId:name`, p2/47 R1). Attributes: `description`, `status` (`DRAFT`, `PUBLISHED`, `RETIRED`), `system` (text), `user` (a template), `variables` (a JSON Schema object: the variables the template may use, p1/04's subset), `outputSchema` (a JSON Schema of the answer, required to publish), `model` (default model, `x-kn-ref` `llm-models`), `parameters` (`temperature`, `maxOutputTokens` overrides), `changeNote`. A `POST` without `version` takes `max + 1` of the name under the name's advisory lock. |
| R5 | **A published version is immutable.** From `PUBLISHED`, any change but `status: RETIRED` is `400 immutable` at the attribute, and a delete is `409 IN_USE`; a `DRAFT` may be edited and deleted. A `RETIRED` version stays readable and is refused by new runs (`Llm.PromptRetired`, R16) but a run already past that point is unaffected. A new text is a new version, never an edit. In a git-managed tenant the PR that adds `…:4` is the review of the change (p2/37). |
| R6 | **The template is a substitution, not a program.** `user` may contain `{{name}}` and `{{name.path.to.value}}` over `variables`' properties; a string is inserted as text, a number as its canonical form, an object or array as canonical JSON (RFC 8785). There are no conditionals, loops, filters or includes (`400 templateInvalid` at the position, with `meta.line` and `meta.column`). A name that is not a declared variable is `400 templateUnknownVariable`; a variable the schema marks `required` that the template never uses is allowed. The rendered text is at most the model's `limits.maxInputBytes` and `llm.max-input-bytes` (`Llm.LimitExceeded`, R16). |
| R7 | **The system text is static.** `system` takes no variable (`400 systemNotTemplated` at `/data/attributes/system` for a `{{`): run data goes into the user message only, as data the model is told about. A model that is manipulated by text in an input document can at worst change its proposed answer, which is validated (R13) and may be reviewed (R27); it cannot call a tool, read another record or send anything, because no such capability is offered (§4). |
| R8 | **Publishing checks** (`DRAFT` → `PUBLISHED`): `outputSchema` compiles in the platform's JSON Schema subset (`core_catalogs::json_schema`) and has `type: object` at the root (`400` with the constraint's code at the pointer); the template parses and uses only declared variables; when `model` is set it exists and is `active`; the rendered size with every variable at its schema's maximum is estimated and refused above `llm.max-input-bytes` (`400 promptTooLarge`). |
| R9 | **Referring to a prompt.** A task names `{prompt: {name, version?}}`. A literal `version` pins it. Without one the task takes **the highest `PUBLISHED` version at the step's start**, and the call records the version it resolved (R20); a flow author who wants reproducibility pins it (the designer pins by default, spec p3/13's generic JSON Schema form). A `name` or `version` literal is checked on save (`400 reference`, `409 IN_USE` on delete of a version a saved flow names, via the dependency graph of p2/08). |

### The step

| # | Rule |
|---|---|
| R10 | **`llm.complete` is a `flow-tools` entry** (`kind: core`, `category: ai`, usable from every trigger type, `idempotent: false`). Parameters: `prompt` (R9), `model` (optional override, an `llm-models` name; else the prompt's), `variables` (an object of `.$` queries over the run state, p3/02 C2, checked against the prompt's `variables` schema: `States.ParametersInvalid` at run time, a literal mismatch `400` at save), `review` (R27), `maxOutputTokens`, `temperature` (each at most the model's limit), `replay` (`false` to force a live call, R30). Result: `{output, call, promptVersion, model, usage: {inputTokens, outputTokens, estimated}, cost: {amount, currency}, replayed}`. `timeoutSeconds` default `llm.call.default-timeout-seconds`, `maxTimeoutSeconds` `llm.call.max-timeout-seconds`; default retry none (a tenant adds Retry on `Llm.Unavailable`/`Llm.RateLimited`). |
| R11 | **The answer is data.** The step puts nothing in the run state except its result (the flow's `resultPath`/`resultSelector`, p3/02), writes no record, calls no tool, and sends nothing but the rendered messages and the parameters. |
| R12 | **Outbound path = the p6/10 path.** The call goes through `kn-egress` (p3/05 C18): `https` only, ports in `net.egress.allowed-ports`, every resolved address outside `net.egress.denied-cidrs`, one lookup, TLS verified, no proxy, **no redirect** (a `3xx` is `Llm.Unavailable` with `cause` `redirect`), a response cap `llm.call.max-response-bytes` (default 1 MiB), a request cap `llm.max-input-bytes` (default 256 KiB), a connect limit `llm.call.connect-timeout-ms` (5000). The host is re-checked against `egress-hosts` inside the step's `TenantTx` (a host un-approved since the model was saved: `Llm.DestinationBlocked`). The credential is opened only through a new vault read capability **`flows.llm`** (p3/05 C13: the credential is the model's own `credential`, never a value the flow supplies; accepted types `api-key` and `bearer-token`; the destination check is the model's `baseUrl`; audited `vault-credential.read`). The secret is applied by the type (header or query, p6/10 C6) and **redacted** from the answer, the error and every log by p6/10 C12's rules before the answer is used. |
| R13 | **Structured output is validated.** The answer's text is parsed as one JSON value (a fenced block is not unwrapped) and checked against the prompt's `outputSchema`. A provider that supports it (`supportsOutputSchema`) is given the schema natively; either way the platform validates. A failure raises `Llm.OutputInvalid` with `cause` naming the first pointer and constraint code, **never a value**. When `llm.max-repair-attempts` (0–3, default 1) allows, the adapter makes one more call that adds the invalid answer's constraint codes (no values) as a final user message; every attempt is its own `llm-calls` row (`attempt` 1, 2, …) and its own cost. A `finishReason` of `length` is `Llm.OutputTruncated` (not repaired); `content-filter` is `Llm.Blocked`. Amended by spec [p11/03](../p11/03-ai.md) R11: a report's answer is judged by the report checker as well, in the same count of attempts. |
| R14 | **Provider failures have names** (the derived error list of the tool, catchable, p3/03 C6): `Llm.Unavailable` (no address, no connection, TLS failure, `5xx`, a redirect), `Llm.RateLimited` (`429`, with `meta.retryAfterSeconds` when sent), `Llm.Refused` (any other `4xx`; `cause` names the status class only), `Llm.CredentialUnavailable` (the capability refused; `cause` names the reason as p6/10 C11), `Llm.DestinationBlocked`, `Llm.ResponseTooLarge`, `Llm.InvalidResponse` (not the protocol's shape), `Llm.OutputInvalid`, `Llm.OutputTruncated`, `Llm.Blocked`, `Llm.Disabled` (R22), `Llm.BudgetExceeded` (R24), `Llm.LimitExceeded` (R25), `Llm.PromptRetired`, `Llm.ReplayMiss` (R30), `Llm.Rejected` (R27). A deadline is the engine's `States.Timeout`. `cause` is text without a prompt, an answer or a secret. |
| R15 | **At-least-once, visibly.** The call runs outside the step's transaction (as `ApiTool`, `core-flow-runs/src/tools.rs`) and its record is committed with the step. A crash after the provider answered and before the step committed repeats the call on resume: the model answers again and the call costs twice. Each repeat is a new `llm-calls` row (so the cost is visible), and the step's `callId` is sent as the provider's idempotency header when the protocol defines one. The spec does not hide this: a provider call is not an idempotent effect. |
| R16 | **The run's identity and limits.** The tool runs as the run's actor (p3/03 C14) and needs `flowAccess` to nothing (it reads no record itself). It refuses before any call: the tenant is not enabled (R22), the prompt is `RETIRED` or missing, the model is inactive or missing, the rendered input exceeds a limit (`Llm.LimitExceeded`, `cause` `input`), the run has made `llm.max-calls-per-run` calls (R25), the budget is spent (R24). |

### The record of a call

| # | Rule |
|---|---|
| R17 | **`llm-calls` is a system collection**, written only as `PlatformWriter::LLM_CALLS` (new, `actor.rs`), read with `MANAGE_WORKFLOWS` (as run data, p3/03 C15; its content may hold what field security hides elsewhere). Attributes: `status` (`STARTED`, `SUCCEEDED`, `FAILED`, `INVALID_OUTPUT`, `BLOCKED`, `REPLAYED`, `PENDING_REVIEW`, `APPROVED`, `REJECTED`), `attempt`, `promptName`, `promptVersion`, `model` (name), `providerModel`, `protocol`, `requestHash`, `inputTokens`, `outputTokens`, `usageEstimated`, `cost` (a decimal string), `currency`, `latencyMs`, `finishReason`, `errorName`, `errorCode`, `providerRequestId` (header, when present, ≤ 200 characters), `replayed`, `queuedAt`, `finishedAt`, `input` and `output` (per R19); relationships `run`, `step`, `flow`, `actor`, `review` (the approval request). The row is written `STARTED` in its own short committed `TenantTx` **before** the provider is called (so a crash leaves a visible call), then updated in the step's transaction. |
| R18 | **Cost is computed, not trusted.** `cost = inputTokens × inputPerMillion ÷ 10⁶ + outputTokens × outputPerMillion ÷ 10⁶` in `rust_decimal`, rounded half-even to 6 places, from the **model's price at call time** (stored on the row, so a later price edit never changes a past row). Tokens are the provider's `usage`; when the answer lacks it, they are estimated as `ceil(bytes ÷ 4)` and `usageEstimated` is true. A replayed call has tokens from the recording and `cost` `0`. The attribute is a decimal string until the MONEY field type (p10/03) lands; that spec turns it into a MONEY value in the same change (nothing is in production). |
| R19 | **What is kept is a setting.** `llm.calls.record-content` (tenant scope, `none` \| `output` \| `full`, default `output`): `none` keeps only hashes, counts and codes; `output` also keeps the validated answer; `full` also keeps the rendered messages. A call with a `review` (R27) keeps at least `output` whatever the setting says (the reviewer reads it). `requestHash` and a `responseHash` are always kept. `input` and `output` are capped at `llm.calls.max-content-bytes` (default 65 536) and marked truncated, as step snapshots (p3/03 R6). They are read-only server fields, never an attribute a client can set. Amended by p11/03 R13: calls for reports keep no input, output or hash, whatever this setting says. |
| R20 | **Lineage on the step.** The step's result and the `llm-calls` row name the prompt **version** and model actually used (R9), so "which prompt wrote this value" is answerable from a record's history: the `flowRun` relation of a version row (p3/06) leads to the run, its step, the call. |
| R21 | **Audit.** A security event `llm.call` (category `ai`, spec p2/11, through the outbox in the step's transaction) per call: model name, protocol, prompt name and version, status, token counts, cost, actor, run id, **no content**. `llm-model.changed` is the config change event of R2. Reads of `llm-calls` are audited as any record read is (p9/06 R57 where it applies). |

### Controls

| # | Rule |
|---|---|
| R22 | **Switches.** Two settings, both consulted at every call (never cached by the engine, only by the settings client's `ConfigChanged` broadcast, rule 3): `llm.platform-enabled` (platform scope, default `true`, a guard setting, the operator's kill switch) and `llm.enabled` (tenant scope, **default `false`**, protected, admin-only, audited as any setting value). Either false is `Llm.Disabled` (`cause` `platform` or `tenant`) before anything is sent. Turning one off does not abort a call already sent; the next step is refused (a test flips it between two steps). |
| R23 | **A monthly token quota.** `quota.llm-tokens-per-month` (a `period` quota, month, default `null`: unlimited; platform, tier and tenant; p2/06). Before a live call the engine checks usage plus the call's reservation (`input estimate + maxOutputTokens`) against the limit (`QuotaMeter::consume` semantics: `QUOTA_EXCEEDED`-equivalent `Llm.BudgetExceeded` with `meta.quota`, `meta.limit`, `meta.used`, nothing sent); after the call it records the actual tokens (`QuotaMeter::record`). Replayed calls consume nothing. Concurrent calls may overshoot the limit by at most their reservations, which the spec accepts and documents. |
| R24 | **A calls-per-minute budget**, `llm.max-calls-per-minute` (tenant tier setting, 1–6000, default 60), counted in one row per tenant under its lock in a short `TenantTx` (the pattern of `api_call_budget`, p6/10 C13), so every pod shares it. A call past it does not fail: the step's job is re-queued for the next minute, holding no worker and spending neither a Retry attempt nor a job attempt; a step deferred `llm.max-deferrals` times (default 10) fails `Llm.BudgetExceeded` (`cause` `rate`). The time counts toward the run's timeout. A provider `429` is `Llm.RateLimited`, the flow's Retry decides. |
| R25 | **A calls-per-run limit.** `llm.max-calls-per-run` (platform, tier, tenant; at-most-inherited; default 50, 1–10 000) counts every call of the **run tree** (children, branches, map items, repair attempts), so a loop cannot spend without end; the call over it raises `Llm.LimitExceeded` (`cause` `calls`), catchable. A map's `maxConcurrency` (p3/03 C9) bounds parallelism. |
| R26 | **Other limits are settings** (core's package, namespace `llm`, rule 1): `llm.max-input-bytes` (1 KiB–4 MiB, 256 KiB), `llm.call.default-timeout-seconds` (1–300, 60), `llm.call.max-timeout-seconds` (1–300, 120), `llm.call.connect-timeout-ms` (100–30000, 5000), `llm.call.max-response-bytes` (1 KiB–8 MiB, 1 MiB), `llm.max-repair-attempts` (0–3, 1), `llm.max-deferrals` (1–100, 10), `llm.calls.max-content-bytes` (1 KiB–1 MiB, 65 536), `llm.calls.keep-days` (1–3650, default 365; the retention type `core.llm-calls.retention`, p3/04's shape, dry-run first), `llm.recordings.max-per-tenant` (R31); count quotas `quota.llm-models` (20) and `quota.llm-prompts` (500). The task timeout chain is task, model, `llm.call.default-timeout-seconds`, at most the max. |

### Review and replay

| # | Rule |
|---|---|
| R27 | **A human review gate.** `review: {process, timeoutSeconds?}` on the task (`process` an `approval-processes` name whose `collection` is `llm-calls`, checked on save, `400 reference`): once the output validates, the call row becomes `PENDING_REVIEW`, the step submits it (`approval.submit` as the run's actor, p3/11 C15; `llm-calls` is the one system collection an approval process may name, to confirm against p3/11 C1's collection check) and **waits for the request to be final as a subflow task waits for its child** (p3/08 D3), holding no worker; the run is `WAITING` and counts the time toward its timeout. `APPROVED` → the call row `APPROVED`, the step returns the output. `REJECTED` → the row `REJECTED`, the step raises `Llm.Rejected` (`cause` has no reviewer comment). The reviewer approves or rejects, and **cannot edit** the output in v1 (§5 Q3). The approver sees the row (`output`, `promptVersion`, `model`) through p3/11 C13's scope. The call is never re-made by a review. |
| R28 | **Reviews are optional per step and may be enforced per prompt.** A prompt may set `reviewRequired: true`: a step that names this prompt with no `review` is `422 FLOW_DEFINITION_INVALID` at the member (save-time) and, for a version published later than the flow, `Llm.ReviewRequired` at run time before any call. A tenant that wants every use reviewed sets it once, in data. |
| R29 | **A confidence-style gate is a flow, not a field.** The platform defines no "confidence". A prompt whose output schema has a numeric field and a flow whose `choice` state branches on it is how a tenant sends low-confidence answers to review; the spec adds nothing for it, and its test shows the pattern. |
| R30 | **Record and replay.** `llm.replay.mode` (tenant scope, `off` \| `record` \| `replay`, default `off`; protected, admin-only, **audited**, and a guard setting on the platform's side: a PAT cannot change it, p2/31 R49). In `record`, a live call that succeeds stores its recording (R31). In `replay`, the engine computes the request hash, looks up the recording and returns it **without any egress, credential read, budget or quota use**: the call row is `REPLAYED`, `replayed: true`, `cost` 0, tokens from the recording. A miss is `Llm.ReplayMiss` (`cause` has the request hash), **never a live call**, so a test environment cannot spend by accident. A task's `replay: false` forces a live call in `record` mode only; in `replay` mode it is ignored. Modes follow the tenant, so a sandbox (p6/03) can sit in `replay` while production is `off`. |
| R31 | **`llm-recordings` is a system collection** (read and written with `MANAGE_WORKFLOWS`; created by the engine in `record` mode as `PlatformWriter::LLM_CALLS`, and **creatable and deletable through the records API** so a team can import fixtures): `requestHash` (unique), `protocol`, `providerModel`, `promptName`, `promptVersion`, `response` (the protocol-normalized answer text), `usage`, `finishReason`, `source` (`RECORDED` \| `IMPORTED`), `recordedAt`. The request hash covers the rendered messages, so a changed prompt version or variable misses. At most `llm.recordings.max-per-tenant` rows (default 2000; `QUOTA_EXCEEDED`). A recording holds the model's answer, which may contain tenant data: the same retention window and field-security posture as `llm-calls`. |
| R32 | **A canonical request.** The request hash is the SHA-256 of the RFC 8785 canonical JSON of `{protocol, providerModel, messages: [{role, content}], parameters, outputSchemaHash}` with no credential, run, step or tenant value. A shared vector file `kn-protocol/schemas/llm/request-hash-vectors.json` is run by the Rust unit test, so a recording made on one pod replays on all. |

### Where it is not

| # | Rule |
|---|---|
| R33 | **No direct endpoint in v1.** The tool exists in flows only (p4/04 C8's reasoning). A person reaches it by starting a flow (the UI, or kn-mcp's `run_flow`, spec p5/16 C12: kn-mcp gains no LLM tool). A flow is already the place for permissions, run data, retries, review and audit. Amended by p11/03: a report's question and summary call the model outside a flow, for a signed-in person, with prompts the platform ships. |
| R34 | **Agent parity (spec p8/04).** `llm-calls` and `llm-recordings` state `agent: read` with `write: never` and `refused` (the engine and an admin import are the writers); `llm-models` and `llm-prompts` are config types, so the config tools' rules apply (spec p5/15). Every new `/api` operation carries `x-kn-agent`. |
| R35 | **Tenant isolation.** Models, prompts, calls, recordings, the budget row and the quota are tenant-scoped; one tenant never reads, replays or counts another's. A recording of one tenant is never served to another, however equal the hash. |
| R36 | **Org tree.** The tool runs at the run's node (p9/06 R18); `llm-calls` rows are placed at the run's node and read by that node's reach (p9/03); `llm-models` and `llm-prompts` are config, written at the root, readable at every node. A node's own model choice is `later` (§5 Q5). |
| R37 | **Field protection.** The run state holds what the flow's tools read **as the actor** (field security applied, p3/06); a value of a `protected` or encrypted field (p2/21) is never in a state the flow did not put it in, and no step in this slice reads one. The platform does not scan variables for personal data (§4); an author who maps a person's record into `variables` has chosen to send it, and the audit event and the host approval are the controls (§5 Q2). |

### Test stack

| # | Rule |
|---|---|
| R38 | **A stand-in model for tests.** The test stacks' stand-in (p6/10 C20) gains a host name `llm.stand-in.test` (a SAN of its test leaf certificate) that speaks both protocols: it answers a scripted JSON by the `X-Acc-Tag` header or the prompt's marker text, with `status`, `delayMs`, `finishReason`, `usage` and `failTimes=n` controls, records each request on its admin API (query and headers, never logged outside the test), and can echo the Authorization value back in a body to exercise redaction. `llm.stand-in.test:443` joins `net.egress.allowed-hosts` for the test stack only (p6/10 C20's pattern). The dev stacks have no stand-in. |
| R39 | **Pages are seeded views**, not shell code (admin UI is metadata): `core.llm-models`, `core.llm-prompts` and `core.llm-calls` (§7). |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A tool, not a service.** There is no `kn-ai`. `core-llm` is a small crate of core with two adapters; the call is a flow step like `api.*`. | no | ROADMAP 2026-11-17: kn-ai is not planned; this keeps the job (a step) without the product. |
| C2 | **Prompts are immutable versions (R4, R5).** A published prompt is never edited. | yes | "Which prompt produced this value" must have one answer, forever. |
| C3 | **Models are config on an approved host with a bound credential (R1, R2).** No provider name is special in code. | yes | Rule 1: which model and where is the tenant's choice, behind three permissions. |
| C4 | **Disabled by default (R22).** `llm.enabled` is `false` for every tenant until an admin sets it. | yes | Sending data to a third party is opt-in. |
| C5 | **`PlatformWriter::LLM_CALLS`** and the `ai` audit category; `llm.call` event type. | no | Calls are rows nobody else may write. |
| C6 | **New refusal codes/constraints**: `templateInvalid`, `templateUnknownVariable`, `systemNotTemplated`, `promptTooLarge`, `credentialBindingMismatch` (reused from p6/10 if present); error names of R14. No new HTTP error code is needed: refusals of the tool are flow errors. | yes | `errors.yaml` stays the one catalog. |
| C7 | **New settings and quotas** (R23–R26, R30), seeded by core's package; none is a code constant. | yes | Rule 1. |
| C8 | **A new vault read capability `flows.llm`**, beside `flows.api-operation`. | no (security path) | The credential is opened only by an audited, code-reviewed capability (p3/05 C13). |

## 4. Not ported

Nothing. Today's Kelta has no LLM step. **Out of scope** (and where it goes):

| What | Where |
|---|---|
| Tool or function calling, agents, multi-step reasoning, memory | Not planned. A flow with several `llm.complete` and `choice` states is the supported shape; every action is a flow state with its own permission. |
| Streaming | `later`. A flow step waits for a whole answer; streaming has no consumer. |
| Embeddings, retrieval, a vector store | `later` (the `VECTOR` field type exists, ROADMAP); not a prompt feature. |
| Redaction or tokenization of personal data before the call | `later`; a per-prompt allow-list of fields is §5 Q2. |
| Actor kind on every audit row, a confirmation request for an agent's high-risk write at a later time | The review gate (R27) is the confirmation for **this** step. A generic agent confirmation on kn-mcp's write tools is spec p8/04's and p5/14's to extend, not this slice's. |
| A UI to compare prompt versions or chat with a model | The generic config editor and the seeded views of R39 only. |

## 5. Open questions

For Craig. Each has my recommendation.

1. **Reopen the AI decision for this one step?** ROADMAP (2026-11-17) dropped `kn-ai` and `kn-analytics`.
   This spec is a flow step only (C1). *Recommend yes, narrowly*: the job (extract, classify, summarize
   inside a flow, with review) recurs across tenants and is expensive to rebuild per tenant in a module,
   and every control is data. If the answer is no, a module owns it on top of p6/10's `apis` with none of
   the cost records, the quota or replay.
2. **Is host approval plus the tenant switch plus the audit event enough control over data leaving for a
   model provider?** The alternative is a per-prompt allow-list of the fields (or collections) a prompt may
   send, checked at flow save. *Recommend: enough for v1*, with `llm.call` audit events carrying no content
   and R37 documented; add the allow-list when a tenant needs to prove what can leave.
3. **May a reviewer edit the proposed value?** R27 is approve or reject. An edit ("proposed vs final") needs
   a writable `finalOutput` on the call row through an approval step's field update (p3/11 C9) and the
   step returning it. *Recommend deferring*: v1 reject-and-rerun is a flow loop; add `finalOutput` when the
   first reviewer workflow asks for it.
4. **Token quota only, or a spend cap too?** R23 caps tokens, which is exact; money needs a currency
   conversion per model and drifts with price edits. *Recommend tokens* and cost reporting (R18), with a
   spend cap `later` on the MONEY type (p10/03).
5. **Per-node model choice.** A node (a customer of a provider) may want its own model and credential.
   *Recommend no for now*: models are root-written config (R36); a node's setting `llm.default-model`
   could choose among them later.
6. **Default for `llm.calls.record-content`.** `output` (R19) keeps the answers needed for review and audit,
   not the rendered inputs. *Recommend `output`*: the run's step snapshots already hold the inputs, subject
   to p3/03's cap and retention.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `llm-step.spec.ts › a model on an unapproved host or with an unbound credential is refused; a member cannot write one; a PAT cannot create one` | black-box |
| R3 | `llm-step.spec.ts › the protocol catalog lists the two shapes`; `core_llm::protocols::tests::request_and_response_shapes` (fixtures) | black-box; kn-core unit |
| R1, R10 (temperature) | `core_llm::protocols::tests::no_temperature_unless_set`; DB `authz_it::llm::a_temperature_is_sent_only_when_set` | kn-core unit; DB |
| R4, R5 | `llm-step.spec.ts › a new version is max+1; a published version is immutable and cannot be deleted, a draft can` | black-box |
| R6, R7 | `llm-step.spec.ts › the template substitutes declared variables only; a variable in the system text is refused`; `core_llm::template::tests::grammar_vectors`, `…::objects_are_canonical_json` | black-box; kn-core unit |
| R8 | `llm-step.spec.ts › publishing checks the output schema, the template and the model` | black-box |
| R9, R20 | `llm-step.spec.ts › an unpinned task uses the highest published version and the call records it; a retired version is refused` | black-box |
| R10, R11 | `llm-step.spec.ts › a flow extracts fields into its state and writes nothing else` | black-box |
| R12 | `llm-step.spec.ts › the call goes to the approved host with the bound credential; a redirect, an http URL and a private address are refused; an echoed secret is redacted`; `core_llm::egress::tests::uses_the_platform_policy` | black-box; kn-core unit |
| R13 | `llm-step.spec.ts › an answer outside the output schema raises Llm.OutputInvalid with a pointer and no value; one repair attempt is made and costs`; `core_llm::output::tests::schema_vectors` | black-box; kn-core unit |
| R14 | `llm-step.spec.ts › each provider failure has its error name and Catch takes it`; `core_llm::errors::tests::status_to_name` | black-box; kn-core unit |
| R15 | `records_it::llm::crash_after_answer_repeats_the_call_and_records_both` | kn-core DB |
| R16 | `llm-step.spec.ts › a disabled tenant, a missing prompt, an oversized input and a spent budget are refused before any call` | black-box |
| R17, R18 | `llm-step.spec.ts › a call row has tokens, cost, latency and status; the cost uses the price at call time`; `core_llm::cost::tests::half_even_and_estimated_tokens` | black-box; kn-core unit |
| R19 | `llm-step.spec.ts › record-content none keeps hashes only; output keeps the answer; a reviewed call keeps the output regardless` | black-box |
| R21 | `llm-step.spec.ts › a call emits llm.call with no content` | black-box |
| R22 | `llm-step.spec.ts › the tenant switch is off by default; the platform kill switch stops the next step in every tenant` | black-box |
| R23 | `llm-step.spec.ts › a call past quota.llm-tokens-per-month is refused unsent; actual tokens are recorded` | black-box |
| R24 | `authz_it::llm::the_call_budget_defers_without_an_attempt` | kn-core DB, job workers and HTTPS model |
| R25 | `llm-step.spec.ts › a loop stops at llm.max-calls-per-run across child runs` | black-box |
| R26 | `core_settings::seed::tests::llm_settings_and_quotas` | kn-core unit |
| R27, R28 | `authz_it::llm::{a_reviewed_answer_waits_for_the_approver, a_prompt_can_require_review_before_a_model_is_called}` | live PostgreSQL, NATS, flow workers and HTTPS model |
| R29 | `llm-step.spec.ts › a low-confidence answer is routed to review by a choice state` | black-box |
| R30, R31, R32 | `llm-step.spec.ts › R10, R17, R30 and R38 both protocols make an HTTPS call, then replay without egress`; `core_llm::replay::tests::request_hash_vectors` (shared file) | black-box; kn-core unit |
| R33, R34 | `jsonapi-lint` and the generic collection agent check (p8/04); the `llm.complete` contract test in `flow-contract.test.mjs`; `llm-step.spec.ts` exercises MCP `run_flow` in replay mode | kn-protocol check; black-box |
| R35 | `llm-step.spec.ts › another tenant's calls, recordings and prompts are invisible; a recording is not served across tenants` | black-box (`TENANT_B_*`) |
| R36 | `authz_it::llm::a_child_node_owns_its_call_and_siblings_cannot_read_it` | live core, PostgreSQL, NATS and HTTPS |
| R37 | `core_llm::tests::the_tool_reads_no_record` (scan: the tool crate imports no record gate) | kn-core unit |
| R39 | `acceptance/metadata-contract` seeded-view check picks the three views up by rule | black-box |
| R38 | `phase_ten_llm_and_replica_fixtures_are_test_only` and `compose/llm-stand-in/test/stand-in.test.mjs`, plus the live provider acceptance case | kn-dev; black-box |
| C2–C5, C8 | `errors.yaml` check; `core_authz::capabilities::tests::flows_llm_opens_only_the_models_credential`; `core_metadata::actor::tests::llm_writer_is_scan_pinned` | kn-protocol, kn-core |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/config/types/llm-models.v1.schema.json`, `llm-prompts.v1.schema.json` (new);
`flow-tools` package entry `llm.complete` with `schemas/flows/llm-tool-io.v1.schema.json`; the catalog
`llm-protocols` (`schemas/llm/llm-protocol.v1.schema.json`) with `request-hash-vectors.json`; system
collection definitions `llm-calls`, `llm-recordings`; OpenAPI for the new config resources and
`GET /api/llm-calls[/{id}]`, `GET|POST|DELETE /api/llm-recordings[/{id}]` (each `x-kn-caller` and
`x-kn-agent`); `errors.yaml` (C6); `event-types` (`llm.call`, `llm-model.changed`, with `examples/audit.*.json`);
settings (`llm.*`), quotas (`quota.llm-tokens-per-month`, `quota.llm-models`, `quota.llm-prompts`),
permission `MANAGE_LLM_MODELS`, the vault capability `flows.llm` (`schemas/vault/capabilities.v1`). kn-core:
migration for `llm_call_budget` and the two collections; `PlatformWriter::LLM_CALLS`;
`security-paths.yaml` gains `kn-core/crates/core-llm/`. kn-dev: `compose/overlays/p10.test.yaml` and the
stand-in's second SAN and listener. **R39 (views):** seeded views `core.llm-models`, `core.llm-prompts` (a
generic config editor with a variable and output-schema form) and `core.llm-calls` (a list with run, prompt
version, model, tokens, cost and status; a review shows the approvals UI, p3/12), under the setup category
`automation` (README design call 8: admin UI is metadata, no kn-shell code).

## 8. Docs to update

`kn-core/CLAUDE.md` (the `core-llm` crate row; the security-paths note), `kn-core/docs/config-types.md`,
`system-collections.md`, `errors.md`, `docs/runbooks/llm.md` (a refused or looping flow, replaying a failed run
on recordings), `.claude/docs/stacks.md` (the stand-in's second host), `.github/security-paths.yaml` (a new
entry for `core-llm/` with its spec and reason; `CODEOWNERS` regenerated, never edited by hand),
`inventory/features.yaml` (three rows), `specs/p10/README.md` index, this status line. A **security PR**: it
adds a vault capability, a platform writer and an outbound path, so it waits for Craig's review.

## 9. Implementation outcomes (2026-12-17)

**Built.** `core-llm` (templates R6-R7, cost R18, request hash R32 with the shared vectors, wire shapes R3, output check R13, error names R14); collections `llm-models`, `llm-prompts`, `llm-calls`, `llm-recordings` and the catalog `llm-protocols` with their migration `0380_llm.sql` (RLS, node reach on calls); the permission `MANAGE_LLM_MODELS` and the settings and quotas of R22-R25; core-metadata `llm` (R1, R2 host and credential checks, R4-R5 numbered immutable versions, R8 publish checks including `promptTooLarge`, R9's flow-save check of a literal prompt, R21's `llm-model.changed`); `PlatformWriter::LLM_CALLS` (scan-pinned); core-vault `flows_llm` and `Reader::open_llm` (`flows.llm`, R12); kn-core `llm` (`llm.complete`: R9-R14, R15 `STARTED` row committed before the call, R16 refusals, R17-R19, R21's `llm.call` in the settling transaction, R23 the call's worst case reserved before it goes and settled after, R24 per-minute window and durable deferral without a job or flow attempt, R25 run-tree call count, R30-R32 record and replay, R35 settings read as the run's node sees them); core-authz `LlmModelConsent` and core-config `opens_egress` (R15: a PAT creates or repoints a model only with the tenant's consent, a plan step that does so is destructive); the config graph's edge from a model's `baseUrl` to its approved host (a host or credential a model uses is `409 IN_USE`); the retention job `core.llm-calls.retention` (R26); the seeded pages `core.llm-models` (models, prompts, calls), `.new`, `.edit` and `core.llm-prompts.new`, `.edit` (R39).

**Review (R27-R28).** A successful checked answer with `review` submits the configured approval for the call in the same transaction as `PENDING_REVIEW`. The flow waits durably. Approval returns the proposed value, rejection raises `Llm.Rejected`, and expiry raises `States.Timeout`. The flow validator and runtime enforce `reviewRequired` for the applicable prompt version. Pending reviewers can read the proposal, prompt version and model.

**Follow-up.** The test-only overlay `compose/overlays/llm.yaml` runs a dedicated HTTPS provider at
`llm.stand-in.test` with its own name-constrained test CA. This preserves the existing stand-in's trust
chain. The platform explicitly approves the host for the fixture through both the general egress
and API private-host settings, and tenants still approve the host individually. The replay mode
guard takes precedence over the task flag, uses neither live budget nor quota, records the
`REPLAYED` status and returns zero cost. The input/output schema is published in
`schemas/flows/llm-tool-io.v1.schema.json`. The generic collection routes retain their existing agent
contract. Models and prompts use root-write scope so child assignments can read configuration while writes stay at the root (R36). Migration 0425 installs the restrictive root-write policies for both tables, including existing tenants; the catalog, policy and child-node tests verify the contract. The launchable-flow projection now hands MCP the underlying typed flow ID, so the standard run_flow path can launch a replay flow. Dedicated resource OpenAPI documents live under `kn-protocol/openapi/collections/llm-*.yaml`.
They describe the concrete CRUD paths of the generic record entry, including caller, agent,
node scope, resource type and wire ID. The lint validates the projections without duplicating
routed operations, conformance rows or agent tools. The protocol test checks the declared
agent and read-only policies against the seeded collection definitions.

**Tests.** `core_llm::*::tests` (8), `core_metadata::llm::{tests, size_tests, literal_tests}`, `core_metadata::actor::tests::llm_writer_is_scan_pinned`, `core_settings::seed::tests::llm_settings_and_quotas`, `core_vault::capabilities::tests::flows_llm_opens_only_the_models_credential`; DB tests `authz_it::llm::*` (a call answered and recorded with its cost, the tenant switch, an unapproved host, an invalid answer and its repair, the per-run limit, `llm-model.changed`, PAT consent, the in-use guards, the flow-save check, retention), which run a real flow through the process's job workers against a local HTTPS model. Running them found and fixed two defects: the cost read `inputPerMillion` where the contract says `inputPerMillionTokens`, and the p10/06 DB tests (never run before the harness booted) found a calculation sampling that never took ordinal 1 and a test collection without its display field. The black-box spec `llm-step.spec.ts` exercises both protocols, immutable prompts, zero-cost replay under exhausted budgets, and the no-egress miss, including a task with the live-call flag. The provider-refusals case in the same suite covers R12, R13, R14, R16, R19, R21 and R35, including one charged repair, the provider errors and Catch, echoed-secret redaction, disabled-tenant refusal, hash-only recording, content-free audit and cross-tenant call and prompt reads.

**Wasm artifacts:** none rebuilt; no guest, WIT or engine file changed.
