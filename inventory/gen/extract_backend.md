# Backend extractors (`gen/extract_backend.py`)

```bash
python3 gen/extract_backend.py --ref <kelta checkout> --out sources/
```

Python 3.12, stdlib + PyYAML. Reads the checkout read-only and writes `sources/<kind>.json`
(a JSON array per kind) plus `sources/_meta_backend.json` (`refSha`, `counts`, `countsByType`,
`crossChecks`, `warnings`). It touches no other file in `sources/`. Runtime is about 4 s.

Output is deterministic. Items are sorted by `id`, nested lists are sorted, and there are no
timestamps. Two consecutive runs diff clean. Every item has `id`, `file` (repo-relative) and
`line`. IDs come from names, never from line numbers. The exceptions are a second anonymous
handler or executor call in the same method, which gets `#2`.

Numbers below are for reference SHA `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`.

## How Java is read

Extraction is lexical, not a parse. For each `src/main/java` file the script builds two views of
the same length. `code` has comments blanked. `masked` also blanks the contents of string and
char literals. Structure (annotations, braces, parens) is scanned on `masked`, and literal values
are read from `code` at the same offsets. This is a port of the approach in the repo's own
`ci/endpoint-index.ts`.

String constants are resolved in this order: the same file, then `Class.CONSTANT` across all main
sources, then a unique global match by name. Concatenation (`"a" + CONST`) is resolved too.
Simple `int`/`long`/`double`/`boolean` literal constants are also resolved. Arithmetic constants
(`64 * 1024`) are not.

Scope is `src/main/java` under `kelta-{worker,ai,auth,mcp,gateway}`, `kelta-platform/runtime/*`
and `kelta-modules/*`. Tests, `kelta-test-harness`, `examples/` and frontend code are out of scope.

## Kinds

### endpoints — 512 (448 endpoints + 64 routes)

**How.** The script finds every `@{Get,Post,Put,Patch,Delete,Request}Mapping`. A class-level
mapping is joined with each method mapping. Multi-path arrays are expanded as a cross product.
`method = {…}` lists are expanded. A mapping with no method becomes `ANY`. `{id:regex}` becomes
`{id}`. Depth-spelled variants of a `/**` catch-all (`/x/{a}`, `/x/{a}/{b}`) are collapsed into
the catch-all, as `endpoint-index.ts` does; `collapsedDepthVariants` holds the count. Runtime-core
controllers (`DynamicCollectionRouter` and its siblings) are attributed to `service: worker`,
`module: runtime:runtime-core`.

Extra sources:

- The gateway `SimpleUrlHandlerMapping` gives 1 item: `GET /ws/realtime`.
- kelta-auth framework endpoints give 19 items, `source: framework-inferred`, `inferred: true`.
  These are Spring Authorization Server and Spring Security filter endpoints such as
  `/oauth2/token`, `/oauth2/jwks`, `/.well-known/openid-configuration`, `/userinfo`,
  `/connect/logout`, `/login/saml2/sso/{registrationId}`. Each one is emitted only when its
  configurer call is present in kelta-auth (`OAuth2AuthorizationServerConfigurer`, `.oidc(`,
  `.oauth2Login(`, `.saml2Login(`, …). **Paths are the framework defaults, not read from code.**
  If a customised endpoint URI is ever configured, these items will be wrong.
- Gateway routes (`type: route`) give 64 items: 59 from `RouteConfigService.STATIC_ROUTES`, joined
  with `COLLECTION_CHECKED_STATIC_ROUTES` (`collectionCheck`); 2 from
  `RouteInitializer.registerStaticRoutes()` (`ai`, `otel-traces`); and 3 path-list items from the
  gateway `application.yml` (`unauthenticated-paths`, `public-paths`,
  `anonymous-only-public-paths`).

`publicIndex: true` means the endpoint is a row of `docs/authoring/endpoints.md`. The match uses
service, method and path, with `{param}` names normalised. `staticRoute` names the longest
matching static route for worker and ai endpoints.

**Expected vs actual.** The doc index has 409 rows, and all 409 match (unmatched list in
`crossChecks.endpoints`). Its footer says that 22 worker mappings are not routed. The extractor
finds exactly 22 worker mappings with `publicIndex: false` (`/internal/**`,
`/api/internal/**`, `/api/whoami`). So 431 annotation endpoints = 409 + 22, which agrees with the
repo's own generator.

**Gaps.**

- Per-collection routes (`/api/{collection}/**` for each user or system collection) are created at
  runtime and are not enumerated. The generic router endpoints stand for them.
- Actuator and management endpoints are not extracted.
- SCIM content types, `produces`/`consumes` and request parameters are not captured.
- The gateway's own filter-level responses (rate limits, auth) are not endpoints and are not listed.
- kelta-mcp's per-tool surface is in `mcp-tools`, not here.

### system-collections — 95 (expected 95)

**How.** The script reads each `public static CollectionDefinition x()` in
`runtime-core/.../model/system/*SystemCollections.java`. It takes `systemBuilder` or
`readOnlySystemBuilder(name, displayName, table)`, `.tenantScoped(false)` and
`.displayFieldName`. It counts `.addField(` calls and takes the first string argument of each
`FieldDefinition.*(…)` as `explicitFields`. Both builders add 4 audit fields (`createdAt/By`,
`updatedAt/By`), so `fieldCount = explicit + 4`. Each factory is cross-checked against
`SystemCollectionDefinitions.all()` (`registrationOrder`) and against the generated
`docs/authoring/system-collections.md`.

**Result.** 95 of 95 are registered and 95 of 95 are in the doc. `tenantScoped` and `readOnly`
agree with the doc for all 95 rows. Field total is 1234.

**Gaps.** Field types, column names and validation are not extracted (only names). A field added
through a helper rather than an inline `.addField(FieldDefinition.x("name"…))` would be counted
but would have no name. None exist today.

### flow-handlers — 35 (21 action handlers, 9 state types, 5 trigger types)

**How.**

- Action handlers are non-abstract classes that `implements … ActionHandler`, plus anonymous
  `new ActionHandler() {…}`. The key comes from the `return` of `getActionTypeKey()`, resolved
  through constants.
- `registeredBy` and `constructedAt` come from `new XActionHandler(` sites (`CoreActionsModule`,
  `IntegrationModule`, `FlowConfig`, `ExternalModuleRegistry`).
- `inFlowsDoc` and `retiredPerFlowsDoc` come from `docs/authoring/flows.md` → "All accepted
  resources". It lists 16 accepted keys plus retired `DELAY` and `CREATE_TASK`. All 18 are found
  in code.
- State types come from the `case "X" ->` switch in `FlowDefinitionParser`, with the matching
  `XStateExecutor`.
- Trigger types come from the `flowType` enum of the `flows` system collection.

**Result.** The 21 action handlers break down as follows:

- 20 static platform keys: 16 accepted, 2 retired, and the worker-only `ANONYMIZE_USER` and
  `SUBMIT_FOR_APPROVAL`, which are not in `flows.md`.
- 1 handler with dynamic keys (`dynamicKey: true`): `RemoteActionHandler` (external modules). Its
  keys come from module manifests at runtime. The 7 `billing:*` JAR handlers and the 2 anonymous
  `ModuleRegistrar` stubs went with the JAR module path (slice 9g); the billing actions are now
  in `modules` → `module:kelta-billing`.

**Gaps.** A handler is not marked when it is registered only conditionally. `SqlQueryActionHandler`
is gated in `IntegrationModule`, for example, and the condition is not captured. Handler config
schemas and descriptors are not extracted (only `hasDescriptor`).

### scheduled-jobs — 25 (18 `@Scheduled`, 3 periodic executors, 4 delayed tasks)

**How.**

- `@Scheduled` attributes (`cron`, `fixedDelay[String]`, `fixedRate[String]`, `initialDelay…`)
  are read with constants resolved. `${key:default}` is split into `propertyKey`/`defaultValue`
  and linked to the `properties` item (`propertyId`).
- `scheduleAtFixedRate` and `scheduleWithFixedDelay` calls are typed `periodic-executor`.
- `.schedule(` in files that hold a `ScheduledExecutorService` or `TaskScheduler` is typed
  `delayed-task` (retry or debounce, not periodic).
- The enclosing method is found by brace containment.

**Gaps.**

- Tenant-defined periodic work is data, not code: `scheduled_job` rows polled by
  `SchedulerConfig.pollAndExecute`, `SCHEDULED` flows, and flow `Wait` resumes polled by
  `FlowResumePollerConfig`. It is listed only through those pollers.
- Reactor `Flux.interval`, `Thread.sleep` loops and `java.util.Timer` were searched for and are
  absent today. They are not extracted generically.
- The `delayed-task` heuristic can misclassify an unrelated `.schedule(` method in such a file.

### nats-subjects — 35 (27 subject families, 8 JetStream streams)

**How.**

- Streams are the `ensureStream(jsm, "NAME", List.of(...), Duration…)` calls in
  `JetStreamInitializer`, with `maxAge` as ISO-8601.
- Subscriptions are `EventSubscription.<factory>("consumer", "subject"[, "queueGroup"])` in every
  service's `NatsSubscriptionConfig`.
- Other subject evidence comes from string literals in the stream namespaces
  (`kelta.record|config|cerbos|worker|data|trigger|presence|video|chat|availability|event`). A
  literal counts only when it is one of these:
  - a `*SUBJECT*` constant;
  - a `publish…(` argument;
  - a `createEvent(` event type;
  - a value ending in `.`, `.*` or `.>`.
- Literals are grouped into a family (trailing `.<id>`, `.*` and `.>` stripped). Each family has
  `roles`, `publishSites`, `subscribers`, `carriedOn`, the covering `streams` (NATS wildcard
  match) and `inClaudeMdTable`.
- An event type is not a subject. For each `createEvent("kelta…", …)` the extractor finds the
  `publish…(subject, …)` call that sends the event in the same method: either the call wraps
  `createEvent`, or it passes the local variable that `createEvent` was assigned to. The
  subject's constant prefix (constants and a local `subject = PREFIX + …` are followed) gives a
  family, listed in `carriedOn`.
- `streams` come from subjects only. A family with subject evidence takes the streams of its
  own subjects. A family known only as an event type takes the streams of its `carriedOn`
  subjects. The event-type string is never matched against a stream.

**Cross-check against the CLAUDE.md Messaging table (23 rows).**

- CLAUDE.md lists one subject that the code does not have: `kelta.config.field.changed.<tenantId>`.
  Field changes publish on `kelta.config.collection.changed.` (`FieldConfigEventPublisher`).
  **CLAUDE.md is stale here.**
- The code has families that CLAUDE.md does not list: `kelta.cerbos.policies.changed`,
  `kelta.config.module.changed`, `kelta.data.export.completed` and
  `kelta.worker.assignment.changed`. The last has a gateway subscriber and no publisher in code.
- CLAUDE.md names `KELTA_BILLING`, which is retired in code (the doc says so).
- Every family is covered by a stream (`noStream: false` for all 27).

**False positives and gaps.**

- `kelta.availability.matched` is an event-type string only (`subjectEvidence: false`). It is
  published on `kelta.trigger.<tenantId>.availability`, so `carriedOn` is `kelta.trigger` and
  its stream is `KELTA_TRIGGERS` (spec p1/05 Q15).
- `kelta.video.session` is also bridged onto `kelta.trigger.<tenantId>.video.session`.
  `carriedOn` lists both families; its `streams` stay those of its own subject
  (`KELTA_VIDEO_SESSION`). Every other literal event type is published on its own family.
- Event types held in a constant (`createEvent(EVENT_TYPE, …)`) or outside the `kelta.`
  namespace (`data.export.completed`) are not recorded as event types. Their families come from
  the subject constants.
- An event built in one method and published from another has an empty `carriedOn`, and the
  extractor writes a warning. The current run has none.
- A prefix constant counts as `publish` even when it is only used to parse a subject. One example
  is `NatsTriggerFlowListener.SUBJECT_PREFIX`.
- Subjects built entirely at runtime, with no namespace literal, are invisible.
- Publish and subscribe calls through other APIs (raw `Connection.publish`) are not separated.
- Payload types are not extracted.

### properties — 448

**How.**

- Every `src/main/resources/application*.{yml,properties}` is flattened with PyYAML. Line numbers
  come from the composed node tree, and sequences of mappings become `key[i].sub`.
- Every key is kept: `kelta.*` keys and Spring-standard keys
  (`server|spring|management|logging`), with or without an env var. A Spring key with a literal
  value (`spring.cloud.gateway.httpclient.connect-timeout: 5000`) is a knob too (spec p1/04
  A.7).
- `${ENV:${ENV2:default}}` chains are parsed into `envVars` (203 distinct in config files),
  `propertyRefs` and `default`. SpEL `#{…}` defaults are kept intact.
- Java references are attached as `javaRefs`: `@Value` (resolved as a string expression first),
  other `${kelta…}` placeholders, `getProperty("kelta…")` and `@ConditionalOnProperty`.
- A key that Java reads but no config file declares becomes `declaredIn: java-only`, with its
  code default.
- Java reads of a bare environment variable become `namespace: env` items keyed by the variable
  name (`property:<service>:<ENV>`, `declaredIn: java-only`): `@Value("${ENV:…}")` and
  `System.getenv("ENV")`, `System.getenv().get("ENV")` or `.getOrDefault("ENV", d)`.
- `@ConfigurationProperties("kelta.x")` becomes a `kelta.x.*` item, `declaredIn:
  configuration-properties-prefix` (11).
- The packaged `runtime-core/application.properties` is its own service
  (`runtime:runtime-core`). It is inherited by worker, ai, mcp and auth.

**Split.** 364 from config files (194 `kelta`; 170 Spring keys: 75 env-bound, 95 literal), 73
java-only (70 `kelta` keys, 3 env vars), 11 prefixes. There is no documented expected count.

**Gaps.**

- Fields bound under a `@ConfigurationProperties` prefix are not enumerated unless a config file
  or `@Value` also names them. Read the prefix class.
- `@Value` reads of a Spring key (`${spring.datasource.url:}`) are not attached as `javaRefs`.
- An env var read outside `@Value` and `System.getenv` (for example `Environment.getProperty`
  with an env name) is not seen. None exists at this SHA.
- Deployment-only env vars (homelab-argo manifests, docker-compose) are out of scope.
- The `module:*` and `runtime:*` Java refs are attached to every service that declares the key.

### tables — 157 (150 live, 7 dropped)

kelta-ai runs its own Flyway set (`kelta-ai/src/main/resources/db/migration`, V1–V6); its 6
tables are ids `table:ai:<name>` with `service: ai`. The worker set below is ids `table:<name>`.

**How.** Each `kelta-worker/.../db/migration/V*.sql` is read in Flyway version order, with SQL
comments stripped. The script records `CREATE [UNLOGGED] TABLE [IF NOT EXISTS]`, `DROP TABLE
[IF EXISTS] a, b` and `ALTER TABLE x RENAME TO y` as a per-table `history`. `dropped` reflects the
last event. `systemCollections` links tables to system collection `tableName`s. All 95 system
collection tables are created by migrations.

The head is `V227__flow_execution_started_by_source.sql`, over 68 migrations. 105 tables come
from `V1__baseline.sql`. The 7 dropped tables are the legacy `billing_*` tables (V207, V209) and
`tenant_module_signing_key` (V226, the JAR-path contract migration).

**Gaps.**

- `db/migration-archive/` is off the classpath and excluded.
- Dynamic DDL is not here. User-collection tables come from `PhysicalTableStorageAdapter` /
  `CollectionTableDdl`, and `EXECUTE format('CREATE TABLE …')` inside `DO $$` blocks would also be
  missed.
- Views, partitions, columns and indexes are not extracted.
- Tables owned by other stores are not migrations. Spring Session / SAS tables are in the baseline
  if they exist at all.

### error-codes — 102 (100 documented codes, + 2 deliberately undocumented)

**How.**

- The script reads the Code table of `kelta-marketing/src/content/docs/api/errors.md`, under
  `## Codes`. There is no `docs/authoring/errors.md`; the catalogue lives in the marketing site.
- Every backticked code in a row is an item, with `httpStatus` and `when`.
- The 2 `SKIPPED` codes in `ci/doc-error-codes.ts` (`MISSING_TENANT`, `invalid_input`) are added
  as `documented: false` with the stated reason.
- Throw sites are found by literal search for `"CODE"` and for `\"CODE\"` (codes inside
  hand-written JSON bodies). The search covers the same source roots as `doc-error-codes.ts`
  (gateway, worker, ai, auth, runtime-core/jsonapi/module-schema). At most 25 sites are listed,
  and `throwSiteCount` holds the total.

**Expected ~56.** The table has 54 rows, and several rows list more than one code, which gives 93
tokens. 12 of them are field-constraint names (`nullable`, `type`, `pattern`, …) plus `reference`.
For those 13, the throw-site search is skipped (`throwSiteSearch: skipped-generic-name`), because
the literal is too generic to grep. They are emitted as `FieldError.constraint`.

**Gaps.** A literal site means the code is mentioned, not that it is thrown. There is no
call-graph check. Codes derived at runtime (the upper-snaked titles from the 3-argument
`JsonApiResponseBuilder.error`, `HttpStatus` names) are not catalogued. MCP tool error codes are
out of scope.

### mcp-tools — 87 (68 tools, 18 resources, 1 resource template)

**How.**

- Tools: kelta-mcp classes implementing `AdminTool` and/or `UserTool`. The name is the first
  `.name(…)` after `Tool.builder()`. The script also takes `.title(…)` and the `ToolHints.x(…)`
  hint.
- The two built-in `ping` tools come from `McpServerConfig.pingTool("admin"|"user")`.
- Resources: classes implementing `AdminResource`, `UserResource` or `UserResourceTemplate`.
  `DocResource` builds its URI as `"kelta://docs/" + topic`, so it is expanded to one item per
  `new DocResource("topic"…)` bean in `DocResourcesConfig`: 8 topics × 2 toolsets.
- `GetCollectionSchemaTool` and `ListCollectionsTool` implement both markers and appear once per
  toolset.

**Expected ~69 tools.** Actual is 68: admin 50 (including ping) and user 18 (including ping). This
matches the live `kelta-si-admin` / `kelta-si-user` tool lists.

**Gaps.** Input schemas and descriptions are not extracted. A tool whose name is computed at
runtime would show `name: null`; none exists today.

### field-types — 28

The constants of the `FieldType` enum (runtime-core), each with its ordinal and the first Javadoc
text. `REFERENCE` is marked deprecated in its doc. There is no expected count in the docs. The
frontend's own field-type registry is the other agent's concern.

### permissions — 36 (28 system permissions, 8 built-in profiles)

**How.** System permissions are `TenantProvisioningHook.ALL_PERMISSIONS`. Built-in profiles are
the `new ProfileDef("name", "desc", Set.of(…))` entries, which give each permission's
`grantedToProfiles`. `literalRefsElsewhere` counts `"PERM"` literals in other main sources.

**Cross-check.** One permission-shaped literal is not in the list: `MODIFY_FIELD`, in
`SchemaMigrationEngine`. It is probably a migration step type, not a permission, so it is listed
in `crossChecks` only.

**Gaps.** Cerbos policy actions, object permissions (`read`/`create`/`edit`/`delete`), field
visibility levels and permission sets are tenant data or Cerbos policy and are not enumerated.
Permissions added by later migrations, not by the hook, would be missed. V162 seeds
`VIEW_ANALYTICS`, which is in the list.

### quotas — 16

The `KEY_*` constants of `TenantTierQuotas`, each with per-tier defaults parsed from the
`defaultsFor` switch (`FREE`/`PROFESSIONAL`/`ENTERPRISE`/`UNLIMITED`). Numbers are normalised,
and `Integer.MAX_VALUE` is kept as text. `referencedIn` lists the files that use the constant.
`maxReports` and `maxWorkflows` have **no** references outside the class: the defaults are
defined but not enforced.

**Gaps.** Limits outside this class are not here: the gateway `GovernorLimitConfig`
(`apiCallsPerDay` only), rate-limit properties (see `properties`: `kelta.gateway.rate-limit.*`),
AI token budgets and module limits.

### audit-events — 92

| type | n | source |
|---|---|---|
| `security-log-event` | 38 | `SecurityAuditLogger.EventType` enum (worker); `useSites` = `EventType.X` references (11 have 0) |
| `security-log-line` | 43 | hand-written `security_event=NAME` log literals (auth portal flows, worker attachment/SMS/export, gateway websocket) |
| `gateway-security-event` | 3 | `SecurityAuditFilter.logSecurityEvent("X", …)` |
| `security-audit-log-row` | 1 | `INSERT INTO security_audit_log` literal (`LOGIN_SUCCESS`, `LoginTrackingFilter`) |
| `setup-audit-action` | 7 | `setup_audit_trail.chk_audit_action`, taken from the latest migration that redefines it (V217) |

**Gaps.**

- Most "audit" events are log lines (Loki), not rows. Only `security_audit_log`,
  `setup_audit_trail`, `field_history`, `record_version` and `login_history` are persisted.
- Setup-audit entity types, field-history events and flow execution logs are not enumerated.
- A `security_event=` built by `String.format("%s")` is invisible.

### credential-types — 8

Non-abstract classes that implement `CredentialType` or extend `AbstractCredentialType`. Each item
has `getKey()`, `getDisplayName()` and the matching `credential-schemas/<key>.input.json`. There
is no expected count. A credential type contributed by a runtime module would be missed; none
exists.

### modules — 17

- Runtime JAR modules from `kelta-modules/*/src/main/resources/kelta-module.json`. None since
  slice 9g (kelta#2128) removed the in-process JAR path; the extractor still reads one if it
  reappears. The item has its manifest fields, action-handler keys, collections (with field
  counts), permissions and webhook handler key; before-save hooks and service classes are taken
  from the module class source.
- External modules on the Rust module SDK, from `kelta-modules/*/src/manifest.rs`
  (`kelta-billing`, type `external-module`). The manifest is builder code, so the item is read by
  pattern: module id, action keys, collection constants (field counts are not resolved), hooks,
  service ports, routes, schedules, credential and system permissions, webhook and UI bundle
  path.
- 3 compiled-in `KeltaModule`s (`kelta-core-actions`, `kelta-integration`, `kelta-schema`), with
  the handlers and hooks they construct.
- 13 external-module protocol operations from `docs/module-protocol/openapi.yaml`, each with
  `operationId`, method, path and tags. The protocol is version `1.0.0-draft`. The three added
  since `ef8810964` are the module-to-platform calls of 9e.1/9h: `readModuleCredential`,
  `completeModuleTask`, `heartbeatModuleTask`.

**Gaps.** The manifest-v2 JSON schema, the worker's module host endpoints (those are in
`endpoints`, under `/api/modules/**`) and the module UI-bundle contract are not decomposed here.

## Cross-checks worth knowing (in `_meta_backend.json → crossChecks`)

- The endpoint index, the system-collection reference and `flows.md` all reconcile 100% with code.
- CLAUDE.md's NATS table is stale: it lists `kelta.config.field.changed`, and it omits 4 families
  that exist in code.
- `kelta.worker.assignment.changed` has a gateway subscriber and no publisher.
- `maxReports` and `maxWorkflows` quotas are defined but never read.

## Limits of the approach

This is regex over masked Java. Anything that needs type resolution or data flow is not seen:

- inherited mappings;
- mappings declared in interfaces that controllers implement;
- constants computed at runtime;
- beans registered conditionally.

When the script cannot resolve a mapping value, it emits `<unresolved:EXPR>` and adds a warning
to `_meta_backend.json` instead of dropping the item. The current run has 0 warnings.
