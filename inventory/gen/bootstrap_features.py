# ONE-TIME BOOTSTRAP — kept for provenance only.
# It generated the first draft of features.yaml on 2026-10-31. features.yaml is now the
# source of truth and is curated by hand; re-running this script would overwrite those edits.

#!/usr/bin/env python3
"""One-off builder that drafts kn-dev/inventory/features.yaml (the YAML is the curated artifact)."""
import json
import sys
from pathlib import Path

OUT = Path("/home/craig/GitHub/kn-dev/inventory/features.yaml")
A = ".claude/docs/specs/_archive/"

AREA_DEFAULTS = {
    "core.metadata": ("kn-core", 1), "core.settings": ("kn-core", 1), "core.storage": ("kn-core", 1),
    "core.query": ("kn-core", 1), "core.formula": ("kn-core", 2), "core.authz": ("kn-core", 2),
    "core.identity-data": ("kn-core", 2), "core.flows": ("kn-core", 3), "core.approvals": ("kn-core", 3),
    "core.scripts": ("kn-core", 3), "core.events": ("kn-core", 1), "core.audit": ("kn-core", 2),
    "core.tenancy": ("kn-core", 2), "core.search": ("kn-core", 2), "core.ui-meta": ("kn-core", 2),
    "core.modules": ("kn-core", 4), "edge": ("kn-edge", 2), "identity": ("kn-identity", 5),
    "notify": ("kn-notify", 5), "files": ("kn-files", 5), "ai": ("kn-ai", 5), "mcp": ("kn-mcp", 5),
    "observability": ("kn-observability", 5), "webhooks": ("kn-webhooks", 5), "billing": ("kn-billing", 4),
    "telehealth": ("kn-telehealth", 6), "alerting": ("kn-alerting", 6), "support": ("kn-support", 6),
    "campaigns": ("kn-campaigns", 6), "analytics": ("kn-analytics", 6), "documents": ("kn-documents", 6),
    "scim": ("kn-scim", 6), "environments": ("kn-environments", 6), "dataops": ("kn-dataops", 6),
    "external-data": ("kn-external-data", 6), "shell": ("kn-shell", 1), "cli": ("kn-cli", 5),
    "sdk": ("kn-sdk-web", 2), "platform-ops": ("kn-dev", 0),
}


def pre(prefix):
    return lambda *xs: [prefix + x for x in xs]


W = pre("endpoint:worker:")
AUTH = pre("endpoint:auth:")
AIE = pre("endpoint:ai:")
SC = pre("system-collection:")
T = pre("table:")
UR = pre("ui-route:/:tenantSlug")
RT = pre("route:gateway:")
FH = pre("flow-handler:")
JOB = pre("scheduled-job:")
NS = pre("nats-subject:")
ST = pre("nats-stream:")
MA = pre("mcp-tool:admin:")
MU = pre("mcp-tool:user:")
CLI = pre("cli-command:")
SR = pre("status-row:")
G = pre("router-golden:")
C = pre("ci-script:")
D = pre(A)


def E(*specs):
    return [f"e2e:{s} › *" for s in specs]


def ET(spec, title):
    return f"e2e:{spec} › {title}"


def H(*classes):
    return [f"harness:{c}#*" for c in classes]


def HT(cls, method):
    return f"harness:{cls}#{method}"


ROWS = []


def row(rid, name, decision, status, owns=(), tests=(), docs=(), why="", notes="", repo=None, phase="default"):
    area = rid.rsplit(".", 1)[0]
    d_repo, d_phase = AREA_DEFAULTS[area]
    if phase == "default":
        phase = None if decision == "drop" else (8 if decision == "later" else d_phase)
    ROWS.append({
        "id": rid, "name": name, "area": area, "decision": decision, "decisionSource": "draft",
        "why": why, "target": {"repo": None if decision == "drop" else (repo or d_repo), "phase": phase},
        "status": status,
        "owns": list(owns), "usage": {"requests30d": None, "tenantsUsing": None},
        "docs": list(docs), "tests": list(tests), "notes": notes.strip(),
    })


def L(*parts):
    """Flatten lists of patterns."""
    out = []
    for p in parts:
        out.extend([p] if isinstance(p, str) else p)
    return out


CEDAR = "Cerbos PDP + generated policies → Cedar policies compiled per tenant and evaluated in-process (ROADMAP core-authz, spike b)"
JOBTYPE = "`@Scheduled` sweep with a `kelta.*` property → a `job-types` entry + `scheduled-jobs` row (visible, pausable; dry-run is a setting)"
MCPGEN = "hand-written MCP tool classes → tools generated from metadata (`apply_<type>` per config type, per-collection CRUD); today's tool names kept as aliases"

# =================================================================== core.metadata
row("core.metadata.collections", "Collections: define, edit, delete", "port", "complete",
    L(SC("collections"), T("collection"), RT("collections"), W("GET /api/collections/{name}/schema"),
      UR("/collections", "/collections/:id", "/collections/:id/edit"), SR("dynamic-schema-engine")),
    L(E("admin/collections/collections-crud.spec.ts", "admin/collections/collection-detail.spec.ts",
        "journeys/admin-collection-setup.spec.ts"),
      H("CollectionLifecycleScenarioTest", "CollectionDeletionScenarioTest",
        "CollectionRegistryTenantScopingScenarioTest")),
    ["docs/authoring/system-collections.md"],
    notes="""
Collection delete cascades field history, list views and record versions (CollectionDeletionScenarioTest).
`GET /api/collections/{name}/schema` serves the per-collection schema (also used by MCP get_collection_schema).
""")
row("core.metadata.collection-wizard", "New-collection wizard", "port", "complete",
    UR("/collections/new"), E("admin/collections/collection-wizard.spec.ts"))
row("core.metadata.fields", "Fields: add, edit, remove", "port", "complete",
    L(SC("fields"), T("field")),
    L(E("admin/collections/collection-fields.spec.ts"), H("FieldTenantScopingScenarioTest"),
      G("*_shared_system_field", "*platform_non_system_field*", "child_*_other_tenant_not_found")),
    notes="""
finding: CLAUDE.md lists `kelta.config.field.changed`, but field changes publish on `kelta.config.collection.changed` (FieldConfigEventPublisher); the doc row is stale.
Fields are served as a child resource of collections (`/api/collections/{id}/fields`) and as the `fields` system collection.
""")
row("core.metadata.field-types", "Field type catalog (28 types)", "change", "complete",
    L(["field-type:*", "ui-registry:field-controls:*"]),
    L(E("journeys/field-types-journey.spec.ts"),
      [ET("journeys/record-parity.spec.ts", "* › create through the form persists every field type")]),
    why="`FieldType` enum + UI `CONTROLS` map → `field-types` catalog over a closed set of storage types; tenants may add types (e.g. Phone = string + pattern + formatter)",
    notes="""
finding: `REFERENCE` is marked deprecated in its Javadoc but is still an enum constant; do not seed it into the Kelta Next catalog without a usage check.
finding: the UI field-control registry has 23 entries for 28 server `FieldType` constants; the two lists are maintained by hand on each side.
""")
row("core.metadata.relationships", "Lookup and master-detail relationships", "port", "complete",
    tests=G("create_null_relationship", "patch_relationships", "delete_referenced", "child_delete_referenced"),
    notes="LOOKUP = FK ON DELETE SET NULL; MASTER_DETAIL = FK CASCADE; REFERENCED_RECORD error on a blocked delete.")
row("core.metadata.picklists", "Picklists: global and field-scoped values, dependencies", "port", "complete",
    L(SC("global-picklists", "picklist-values", "picklist-dependencies"),
      T("global_picklist", "picklist_value", "picklist_dependency"),
      W("DELETE /api/global-picklists/{id}", "POST /api/picklist-values"), RT("global-picklists"),
      UR("/picklists")),
    E("admin/customization/picklists.spec.ts"))
row("core.metadata.record-types", "Record types with per-type picklist values", "port", "partial",
    L(SC("record-types", "record-type-picklists"), T("record_type", "record_type_picklist"), SR("record-types")),
    E("admin/collections/record-type-picklists.spec.ts"),
    notes="Layout-per-record-type is client-side only (status.md).")
row("core.metadata.validation-rules", "Validation rules (formula-based)", "port", "complete",
    L(SC("validation-rules"), T("validation_rule")),
    L(E("journeys/validation-rules-journey.spec.ts"),
      G("create_validation_error", "patch_validation_error", "child_create_validation_error")))
row("core.metadata.unique-constraints", "Composite unique constraints", "port", "complete",
    W("GET /api/admin/collections/{name}/unique-constraints", "POST /api/admin/collections/{name}/unique-constraints",
      "DELETE /api/admin/collections/{name}/unique-constraints/{indexName}"),
    G("create_duplicate"))
row("core.metadata.schema-history", "Schema version history (collection + field versions)", "change", "complete",
    L(SC("collection-versions", "field-versions"), T("collection_version", "field_version"), RT("collection-versions")),
    why="collection/field version tables generalize to metadata history + diff + one-click revert for every system collection (metadata contract #5)")
row("core.metadata.dependency-graph", "Metadata dependency graph, impact analysis, deployment plan", "port", "complete",
    L(W("GET /api/metadata/graph", "GET /api/metadata/impact", "POST /api/metadata/deployment-plan"), RT("metadata"),
      SR("metadata-dependency-impact")),
    notes="finding: no e2e or harness test covers `/api/metadata/{graph,impact,deployment-plan}`.")
row("core.metadata.system-collections-package", "System collections as core's metadata package", "change", "complete",
    tests=G("*system*", "*read_only*"),
    docs=["docs/authoring/system-collections.md"],
    why="95 system collections declared in Java (`<Area>SystemCollections`) become `kn-core/metadata/system/*.json`, embedded and applied by the migrate job; only the kernel metamodel stays in Rust",
    notes="Read-only system collections (direct-JDBC-written) refuse writes with READ_ONLY_COLLECTION (router goldens *read_only*).")

# =================================================================== core.settings
row("core.settings.tenant-settings", "Tenant settings and feature toggles (incl. map provider settings)", "change", "complete",
    UR("/map-settings"),
    why="tenant setting columns / settings JSON → `setting-definitions` + `setting-values` with platform → tier → tenant → profile → user precedence, NATS-invalidated",
    notes="""
Map settings (Mapbox token/style) persist through `useTenantSettings`; governor limits and feature toggles live on the tenant row and broadcast `kelta.config.feature.changed`.
finding: `/map-settings` has no setup-hub entry; it is reachable only by URL or the search modal.
""")
row("core.settings.platform-properties", "Platform configuration properties (application.yml, env)", "change", "complete",
    ["property:*"],
    why="`application.yml` knobs (rate-limit paths, budgets, CORS, session timeouts, reset limits…) become runtime settings with seeded defaults; only bootstrap values (DB URL, NATS URL, master keys) stay in env",
    notes="""
untestable: configuration plumbing; settings precedence is covered by the new-stack-only `metadata-contract/` suite.
finding: 75 `kelta.*` keys are read by Java but declared in no config file (java-only defaults); 205 distinct env vars bind properties.
""")

# =================================================================== core.storage
row("core.storage.physical-ddl", "Dynamic table DDL and schema reconcile", "port", "complete",
    T("kelta_migrations"),
    [HT("CollectionLifecycleScenarioTest", "gatewayRoutesSeededCollection"), HT("GeoCaptureScenarioTest", "captureGeoFlipAndStampRoundTrips")],
    notes="""
`kelta_migrations` holds SchemaMigrationEngine's per-collection DDL history. Collection DDL runs in the migrate Job (SchemaBootstrapRunner, ArgoCD PreSync), not at pod start; runtime-created collections get their table via `collection.changed`.
""")
row("core.storage.migrate-job", "Migrate job: Flyway baseline + schema bootstrap", "port", "complete",
    tests=C("ci/upgrade-seed.sh", "ci/upgrade-verify.sh"),
    notes="Baseline V1 (#1189 flatten); deployed history keeps pre-flatten numbering. kn-migrate-from-kelta (Phase 7) checks `flyway_schema_history` for a tagged source version.")
row("core.storage.schema-migrations", "Schema migration planner: snapshot, plan, execute, rollback", "port", "complete",
    L(W("GET /api/migrations/versions", "POST /api/migrations/execute", "POST /api/migrations/plan",
        "POST /api/migrations/snapshot", "POST /api/migrations/{runId}/rollback"),
      SC("migration-runs", "migration-steps"), T("migration_run", "migration_step", "metadata_snapshot"),
      RT("migrations", "migration-runs"), UR("/migrations"), SR("schema-migration-planner")),
    L(E("admin/building/migrations.spec.ts"), H("SchemaMigrationScenarioTest")),
    notes="Security — destructive execute (`ALTER`/`DROP COLUMN`); never auto-merge.")
row("core.storage.rls", "Row-level security tenant isolation", "change", "complete",
    L(T("tenant_db_role"), SR("data-security")),
    L(H("TenantIsolationScenarioTest", "ServiceDatabaseRoleScenarioTest"), ["harness:*#rlsIsolatesTenants"],
      [HT("ChildResourceScopingScenarioTest", "platformNonSystemCollectionIsNotVisibleToOtherTenants")]),
    why="RLS bypass keyed on an empty `app.current_tenant_id` → typed `TenantTx` / `PlatformTx`; no sentinel tenant, no run-as-platform path (Critical rule 4, spike a)",
    notes="FORCE RLS, NOBYPASSRLS app role, pinned direct-login roles (V201), child tables via parent EXISTS.")

# =================================================================== core.query
row("core.query.record-crud", "Record CRUD over JSON:API", "port", "complete",
    L(W("GET /api/{collectionName}", "GET /api/{collectionName}/{id}", "POST /api/{collectionName}",
        "PATCH /api/{collectionName}/{id}", "PUT /api/{collectionName}/{id}", "DELETE /api/{collectionName}/{id}"),
      SR("auto-generated-json-api")),
    L(G("create_*", "get_*", "patch_*", "put_*", "delete_*", "routing_*"),
      E("end-user/record-crud.spec.ts", "journeys/end-user-record-lifecycle.spec.ts",
        "admin/building/resource-browser-crud.spec.ts")),
    ["docs/authoring/jsonapi.md"],
    notes="""
Records resolve by id or display field (golden get_by_display_field). Never map `/**` under `/api`: the 4-segment catch-all shadows it (concerns.md).
finding: status.md documents atomic ops as `POST /{tenant}/_operations`; the mapping is `POST /api/operations`.
""")
row("core.query.list-query", "List queries: filter, sort, paginate, sparse fieldsets", "port", "complete",
    tests=L(G("list_*"), E("end-user/record-list.spec.ts")),
    docs=["docs/authoring/jsonapi.md"],
    notes="HTTP page size clamps at 200 (MAX_HTTP_PAGE_SIZE), internal at 1000.")
row("core.query.includes", "Included resources (multi-level includes)", "change", "complete",
    tests=L(G("*include*"), H("IncludedResourceAuthorizationScenarioTest")),
    why="include results are Redis-cached today; Redis is dropped (ROADMAP Infrastructure), so includes are recomputed or cached in-process with ConfigChanged invalidation")
row("core.query.sub-resources", "Parent/child sub-resource routes", "port", "complete",
    W("GET /api/{parentName}/{parentId}/{childName}", "POST /api/{parentName}/{parentId}/{childName}",
      "GET /api/{parentName}/{parentId}/{childName}/{childId}", "PATCH /api/{parentName}/{parentId}/{childName}/{childId}",
      "PUT /api/{parentName}/{parentId}/{childName}/{childId}", "DELETE /api/{parentName}/{parentId}/{childName}/{childId}"),
    L(G("child_*"), H("ChildResourceScopingScenarioTest")))
row("core.query.atomic-operations", "Atomic operations (all-or-nothing batch)", "port", "complete",
    L(W("POST /api/operations"), RT("operations")),
    notes="Per-collection Cerbos check, stamps createdBy/updatedBy, no geo stamping; max 100 ops (TOO_MANY_OPERATIONS). Reached by `kelta records bulk` and MCP `bulk_apply`, neither of which has a test.")
row("core.query.changes-feed", "Change feed (`_changes` cursor + tombstones)", "port", "complete",
    L(W("GET /api/{collection}/_changes"), T("record_tombstone")),
    notes="Feeds the offline replica (shell.offline-sync). INVALID_SINCE on a bad cursor.")
row("core.query.aggregate", "Aggregate and latest-value queries", "port", "complete",
    W("GET /api/{collectionName}/aggregate", "GET /api/{collectionName}/latest"),
    notes="Both return field-scoped shapes that CerbosRecordAuthorizationAdvice never sees; they gate on canViewAll instead.")
row("core.query.optimistic-locking", "Optimistic locking (ETag / If-Match → 409)", "port", "complete",
    tests=L(G("*if_match*", "etag_*"), [ET("journeys/record-parity.spec.ts", "* › a concurrent edit (409) prompts instead of overwriting")]),
    docs=D("unified-record/5-optimistic-locking.md"))
row("core.query.openapi", "Per-tenant OpenAPI document (`/api/docs`)", "port", "complete",
    L(W("GET /api/docs", "GET /api/docs/openapi.json"), RT("docs"), SR("developer-experience")),
    notes="Covers system collections; consumed by `kelta sdk types` and the MCP `kelta://openapi.json` resource.")
row("core.query.error-envelope", "JSON:API error envelope and stable error codes", "port", "complete",
    ["error-code:*"],
    L(G("*unknown*", "create_malformed_json", "create_unsupported_media_type"), C("ci/doc-error-codes.ts")),
    ["docs/authoring/jsonapi.md"],
    notes="""
Codes are a black-box contract; wording moves to the `error-messages` catalog.
finding: the error catalogue lives in kelta-marketing (`src/content/docs/api/errors.md`, 54 rows / 93 codes), not docs/authoring; 2 codes are deliberately undocumented (`MISSING_TENANT`, `invalid_input`).
""")
row("core.query.system-collection-cache", "System-collection response cache", "change", "complete",
    tests=L(G("*system_first_miss", "*system_second_hit", "etag_get_system_cached", "get_system_include_skips_cache"),
            H("SystemCollectionResponseCacheScenarioTest")),
    why="Caffeine → Redis cache tier is dropped with Redis; cache entries are evicted only by ConfigChanged handlers (Critical rule 3)",
    notes="Read-only (direct-JDBC-written) system collections are excluded from the cache because nothing can invalidate them.")

# =================================================================== core.formula
row("core.formula.formula-fields", "Formula fields and formula language", "change", "complete",
    ["sdk-export:@kelta/formula:*"],
    why="server evaluator + `@kelta/formula` are two implementations; Kelta Next has one Rust engine built to WASM as `@kn/formula` (spike d)",
    notes="finding: zero e2e coverage of formula fields (ROADMAP acceptance-oracle gap list).")
row("core.formula.rollup-summary", "Rollup summary fields", "port", "complete",
    tests=E("journeys/rollup-summary-journey.spec.ts"))
row("core.formula.auto-number", "Auto-number fields", "port", "complete",
    notes="finding: zero e2e coverage of auto-number (ROADMAP acceptance-oracle gap list).")

# =================================================================== core.authz
row("core.authz.profiles", "Profiles with object, field and system permissions", "change", "complete",
    L(SC("profiles", "profile-object-permissions", "profile-field-permissions", "profile-system-permissions"),
      T("profile", "profile_object_permission", "profile_field_permission", "profile_system_permission"),
      RT("profiles"), UR("/profiles", "/profiles/:id"), SR("rbac")),
    L(E("admin/security/profiles.spec.ts", "admin/security/profile-detail.spec.ts", "journeys/permission-enforcement.spec.ts"),
      H("CerbosGeneratedPolicyIT")),
    why=CEDAR,
    notes="""
Most-permissive-wins across profile + groups; permission sets were removed.
finding: e2e runs Cerbos allow-all, so no deny path is tested end to end; only CerbosGeneratedPolicyIT exercises real generated policies.
""")
row("core.authz.permission-catalog", "System permissions and built-in profile templates", "change", "complete",
    ["permission:*", "profile:*"],
    [HT("CerbosGeneratedPolicyIT", "adminHasFullCrudEverywhere"), HT("CerbosGeneratedPolicyIT", "viewerReadsEverywhereOnly")],
    why="hardcoded `TenantProvisioningHook.ALL_PERMISSIONS` + `ProfileDef`s → `permissions` + `profile-templates` catalogs (modules add entries)",
    notes="""
finding: status.md and ROADMAP say 7 built-in profiles; TenantProvisioningHook defines 8 (incl. Portal User).
`MODIFY_FIELD` in SchemaMigrationEngine looks like a permission but is a migration step type.
""")
row("core.authz.groups", "User groups and memberships", "port", "complete",
    L(SC("user-groups", "group-memberships"), T("user_group", "group_membership")),
    notes="finding: no e2e or harness test covers groups directly (record-share widening by group is the only one).")
row("core.authz.policy-sync", "Per-tenant authorization policy generation and sync", "change", "complete",
    L(NS("kelta.cerbos.policies.changed"), JOB("worker:CerbosPolicySeeder.startHeartbeat#scheduleAtFixedRate",
                                              "worker:CerbosPolicySyncCoalescer.requestSync#schedule"),
      SR("cerbos-authz")),
    H("CerbosGeneratedPolicyIT"),
    why=CEDAR + "; no PDP sidecar, no seeder lock heartbeat, policy sets cached in-process and invalidated by ConfigChanged",
    notes="Fail-closed breaker (3 fails → 10 s); ≤50 resources per CheckResources.")
row("core.authz.custom-rules", "Per-profile custom (ABAC) rules", "change", "complete",
    L(W("GET /api/admin/profiles/{profileId}/custom-rules", "POST /api/admin/profiles/{profileId}/custom-rules",
        "PUT /api/admin/profiles/{profileId}/custom-rules/{ruleId}", "DELETE /api/admin/profiles/{profileId}/custom-rules/{ruleId}"),
      T("profile_custom_rules")),
    [HT("CerbosGeneratedPolicyIT", "customAbacDenyApplies"), HT("CerbosGeneratedPolicyIT", "ownRecordRuleMatchesCallerUuid")],
    why="CEL rules translate to Cedar, or run in a `cel-interpreter` post-check where they do not (spike b)",
    notes="Own-record rules compare `P.attr.userId` (UUID); `P.id` is the email.")
row("core.authz.permission-tester", "Authorization test endpoint (permission tester)", "change", "complete",
    W("POST /api/admin/authorization/test"),
    why="becomes the permission simulator / preview-as (Cedar WASM, instant) and access-change analysis (ROADMAP P2 enhancements)")
row("core.authz.record-authz", "Record-level authorization (reads, writes, included resources)", "change", "complete",
    tests=L(H("IncludedResourceAuthorizationScenarioTest", "SystemCollectionTenantScopingScenarioTest")),
    why=CEDAR + "; partial evaluation yields SQL row predicates instead of post-filtering")
row("core.authz.field-level-security", "Field-level security (hidden / read-only)", "change", "complete",
    SR("field-level-security"),
    H("FieldMaskingPermissionScenarioTest"),
    why="Cerbos field checks in `@ControllerAdvice` → in-process Cedar field checks in core-authz",
    notes="finding: zero e2e coverage of FLS (ROADMAP gap list); service-layer QueryEngine callers bypass both advices.")
row("core.authz.data-masking", "Data masking (MASKED visibility)", "port", "partial",
    SR("data-masking"),
    notes="""
finding: masking v2 gaps — flows, scripts, webhooks, NATS consumers and null-principal jobs see plaintext; bulk/merge write side unmasked; no per-subscriber realtime masking.
Security — not auto-merged.
""")
row("core.authz.field-encryption", "Encrypted fields (AES-256-GCM)", "port", "complete",
    tests=[HT("OidcProviderSecretScenarioTest", "clientSecretRoundTrip")],
    notes="Kelta Next must decrypt today's AES-GCM ciphertexts (spike g).")
row("core.authz.server-only-fields", "Server-only fields (secrets never serialized)", "port", "complete",
    tests=H("ServerOnlyFieldScenarioTest"),
    notes="Kelta Next types these as `Secret<T>` with no Serialize impl (Critical rule 5).")
row("core.authz.owner-scope", "Owner-scoped collections", "port", "partial",
    SR("owner-scoped-collections"),
    L(H("OwnerScopedCollectionScenarioTest"), E("admin/collections/collection-ownership.spec.ts")),
    D("member-data-ownership/2-owner-scoped-collections.md", "member-data-ownership/4-retire-guard-hooks.md"),
    notes="finding: raw-JDBC member repositories are not owner-scoped; connected-app identities are admitted as internal tier.")
row("core.authz.record-shares", "Record sharing (user and group grants)", "port", "complete",
    L(SC("record-shares"), T("record_share")),
    H("RecordShareScenarioTest", "RecordShareWideningScenarioTest"))
row("core.authz.delegated-admin", "Delegated administration scopes", "port", "partial",
    L(SC("delegated-admin-scopes"), T("delegated_admin_scope"),
      W("GET /api/admin/delegated-admin-scopes", "POST /api/admin/delegated-admin-scopes",
        "GET /api/admin/delegated-admin-scopes/{id}", "PATCH /api/admin/delegated-admin-scopes/{id}",
        "DELETE /api/admin/delegated-admin-scopes/{id}", "GET /api/admin/delegated/me", "GET /api/admin/delegated/users",
        "POST /api/admin/delegated/users", "PATCH /api/admin/delegated/users/{id}",
        "POST /api/admin/delegated/users/{id}/invite", "POST /api/admin/delegated/users/{id}/reset-password"),
      UR("/delegated-admins"), SR("delegated-administration")),
    H("DelegatedAdminScenarioTest"),
    notes="Security — not auto-merged. Missing: delegated UserDetailPage mode, delegated group-membership management.")
row("core.authz.system-maintained-fields", "System-maintained fields (flow-writable, API read-only)", "port", "complete",
    tests=H("SystemMaintainedFieldScenarioTest"))
row("core.authz.guest-access", "Guest (anonymous) access profile", "port", "complete",
    W("GET /internal/tenants/{tenantId}/guest-profile"),
    notes="Guest read is how public media and public pages work; gateway resolves the guest profile per tenant.")
row("core.authz.caller-context", "Caller identity plumbing (INTERNAL / PORTAL / SERVICE)", "port", "complete",
    tests=H("PortalPatCallerTypeScenarioTest"),
    docs=D("member-data-ownership/1-caller-identity.md"),
    notes="PATs carry the owner's type; machine identities bind no CallerContext.")

# =================================================================== core.identity-data
row("core.identity-data.users", "Users: list, create, edit, deactivate", "port", "complete",
    L(SC("users"), T("platform_user"), RT("users"), UR("/users", "/users/:id")),
    E("admin/security/users.spec.ts", "admin/security/user-detail.spec.ts"),
    phase=1,
    notes="`/users` carries no permission wrapper (delegated admins use it); `/users/:id` requires MANAGE_USERS.")
row("core.identity-data.invites-resets", "User invites and admin-triggered password reset", "port", "complete",
    W("POST /api/admin/users/{userId}/invite", "POST /api/admin/users/{userId}/reset-password"),
    H("AdminSignOutScenarioTest"),
    notes="Admin reset ends the user's signed-in kelta-auth session.")
row("core.identity-data.pats", "Personal access tokens (self-service + admin mint)", "port", "complete",
    L(W("GET /api/me/tokens", "POST /api/me/tokens", "DELETE /api/me/tokens/{tokenId}",
        "GET /api/admin/users/{id}/tokens", "POST /api/admin/users/{id}/tokens", "DELETE /api/admin/users/{id}/tokens/{tokenId}"),
      T("user_api_token"), UR("/app/api-tokens"), SR("personal-access-tokens")),
    E("end-user/api-tokens.spec.ts", "admin/security/admin-pat-mint.spec.ts"),
    notes="`klt_` + 40 chars, SHA-256 hashed, ≤10 live per user; PATs must survive the Phase 7 migration.")
row("core.identity-data.me", "Current-user identity and effective permissions", "port", "complete",
    L(W("GET /api/me/identity", "GET /api/me/permissions", "GET /api/whoami"), RT("me")),
    phase=1,
    notes="`/api/whoami` is not routed through the gateway (internal). The SPA must never call an authenticated API during bootstrap (401 loops login).")
row("core.identity-data.self-profile", "Member self-profile (own name, locale, timezone)", "port", "complete",
    L(W("GET /api/me/profile", "PATCH /api/me/profile"), SR("member-self-profile")),
    L(H("MemberSelfProfileScenarioTest"), E("end-user/profile-dialog.spec.ts")),
    D("member-data-ownership/3-member-self-profile.md"),
    notes="Allow-list is a code constant today (should become a setting). Security — not auto-merged.")
row("core.identity-data.anonymization", "User anonymization (GDPR erasure of a user)", "port", "complete",
    L(W("POST /api/admin/users/{id}/anonymize"), FH("ANONYMIZE_USER"), SR("user-anonymization")),
    phase=3,
    notes="finding: `ANONYMIZE_USER` and `SUBMIT_FOR_APPROVAL` are registered flow actions but are not listed in docs/authoring/flows.md.")
row("core.identity-data.portal-users", "Portal (external) users and invites", "port", "partial",
    W("POST /api/admin/users/portal-invite"),
    H("PortalIdentityScenarioTest"),
    phase=5,
    docs=D("telehealth/1-portal-identity.md"),
    notes="`user_type` INTERNAL/PORTAL (V167); seat cap via `maxPortalUsers` quota.")
row("core.identity-data.connected-apps", "Connected apps registry, tokens and audit", "port", "complete",
    L(SC("connected-apps", "connected-app-tokens"), T("connected_app", "connected_app_token", "connected_app_audit"),
      W("GET /api/connected-apps/{appId}/audit", "GET /api/connected-apps/{appId}/tokens",
        "DELETE /api/connected-apps/{appId}/tokens/{tokenId}"),
      RT("connected-apps"), UR("/connected-apps"), SR("connected-apps-oauth")),
    E("admin/integrations/connected-apps.spec.ts"),
    phase=5,
    notes="Security — not auto-merged.")
row("core.identity-data.connected-app-token-mint", "Worker-side connected-app token mint", "drop", "stub",
    W("POST /api/connected-apps/{appId}/tokens"),
    why="returns 410 Gone by design: tokens are minted by kelta-auth OAuth flows (status.md Connected apps row); keep only if black-box compatibility needs the 410",
    notes="finding: a public endpoint whose only behavior is 410.")
row("core.identity-data.password-policy", "Password policy, history and lockout (admin)", "port", "complete",
    L(W("GET /api/admin/password-policy", "PUT /api/admin/password-policy",
        "POST /api/admin/password-policy/users/{userId}/unlock"),
      T("password_policy", "password_history"), UR("/password-policy"), SR("password-policies")),
    E("admin/security/password-policy.spec.ts"),
    phase=5,
    notes="Data lives in core; enforcement runs in kn-identity (identity.password-login).")

# =================================================================== core.flows
row("core.flows.definitions", "Flow definitions, versions and publishing", "port", "complete",
    L(SC("flows"), T("flow", "flow_version"), RT("flows"), UR("/flows"),
      W("POST /api/flows/{flowId}/publish", "GET /api/flows/{flowId}/versions",
        "GET /api/flows/{flowId}/versions/{versionNumber}"),
      SR("visual-flow-builder")),
    E("admin/automation/flows.spec.ts"),
    ["docs/authoring/flows.md"])
row("core.flows.engine", "Flow engine: state machine, JSONPath, retry/catch", "port", "complete",
    ["flow-state:*"],
    tests=H("FlowWaitResumeScenarioTest"),
    docs=["docs/authoring/flows.md"],
    notes="""
Inputs are read as `$.input.<key>` (manual/MCP/HTTP invocation double-wraps) — keep one boundary shape only.
finding: status.md says 8 state types; FlowDefinitionParser accepts 9 (incl. InvokeFlow), and the designer has property panels for 8 (none for InvokeFlow).
finding: flow `TimeoutSeconds` is parsed but not enforced (ROADMAP pitfall); waits inside Parallel/Map are not resumable.
""")
row("core.flows.designer", "Visual flow designer", "change", "complete",
    L(UR("/flows/:flowId/design"), ["ui-registry:flow-canvas-node-types:*", "ui-registry:flow-state-properties:*",
                                    "ui-registry:flow-task-params:*", "ui-registry:flow-task-resources:*"]),
    E("admin/automation/flows.spec.ts"),
    why="hardcoded step forms (`TaskProperties` chain) → `flow-tools` catalog with config schema + `configEditor`; `GET /api/flows/step-catalog`",
    notes="""
finding: the `ActionHandlerDescriptor` SPI is not consumed by the builder; a new handler needs hardcoded UI wiring.
finding: INVOKE_SCRIPT and OUTBOUND_MESSAGE are offered in the step picker with no parameter form.
""")
row("core.flows.step-catalog", "Flow step resource list", "change", "complete",
    L(W("GET /api/flows/resources"), ["module:compiled:*"]),
    why="compiled-in `KeltaModule`s + `GET /api/flows/resources` → `flow-tools` catalog (core, module action, subflow, API operation, script) served at `GET /api/flows/step-catalog`")
row("core.flows.executions", "Flow runs: start, monitor, cancel, retry, step logs", "port", "complete",
    L(SC("flow-executions"), T("flow_execution", "flow_step_log", "flow_audit_log"),
      W("POST /api/flows/{flowId}/execute", "GET /api/flows/executions/{executionId}",
        "GET /api/flows/executions/{executionId}/steps", "POST /api/flows/executions/{executionId}/cancel",
        "POST /api/flows/executions/{executionId}/retry", "GET /api/flows/record-executions",
        "GET /api/flows/{flowId}/flow-executions")),
    E("admin/automation/flow-step-logging.spec.ts"),
    notes="Per-flow step logging FULL / ERRORS_ONLY / NONE; FLOW_INACTIVE, FLOW_NOT_LAUNCHABLE, FLOW_HAS_ACTIVE_EXECUTIONS errors.")
row("core.flows.record-triggers", "Record-triggered flows", "port", "complete",
    FH("RECORD_TRIGGERED") if False else ["flow-trigger:RECORD_TRIGGERED"],
    [HT("SystemMaintainedFieldScenarioTest", "flowWritesAndApiCannotChangeSystemMaintainedField")])
row("core.flows.schedule-triggers", "Scheduled (cron) flows", "port", "complete",
    L(["flow-trigger:SCHEDULED"], W("GET /api/flows/{flowId}/schedule", "GET /api/flows/{flowId}/runs")))
row("core.flows.webhook-triggers", "Inbound webhook flows", "port", "complete",
    L(["flow-trigger:AUTOLAUNCHED"], W("GET /api/webhooks/{flowId}", "POST /api/webhooks/{flowId}",
                                         "GET /api/flows/{flowId}/webhook-url"), RT("webhooks")),
    E("admin/automation/webhook-flows.spec.ts"),
    notes="Opt-in GET/form/secret/response via `triggerConfig.webhook`. The `webhooks` gateway route also fronts `/api/webhooks/mail/*` (support) and `/api/webhooks/ses` (notify).")
row("core.flows.nats-triggers", "Event-topic (NATS) triggered flows", "port", "complete",
    L(["flow-trigger:NATS_TRIGGERED"], NS("kelta.trigger"), ST("KELTA_TRIGGERS")),
    notes="External publishers use `kelta.trigger.<tenantId>.<topic>`; keep the subject (black-box rule 2).")
row("core.flows.member-launchable", "Screen / member-launchable flows", "port", "complete",
    ["flow-trigger:SCREEN"],
    notes="SCREEN flows (or `trigger_config.memberLaunchable`) may be started by members without MANAGE_WORKFLOWS.")
row("core.flows.wait-resume", "Wait states and durable resume", "change", "complete",
    L(T("flow_pending_resume"), JOB("worker:FlowResumePollerConfig.pollAndResume")),
    H("FlowWaitResumeScenarioTest"),
    why="`flow_pending_resume` poller → resumes on the shared `SKIP LOCKED` job queue in core-outbox",
    notes="finding: event-based Wait publisher hook is still TODO (status.md).")
row("core.flows.log-retention", "Flow and job log retention", "change", "complete",
    L(JOB("worker:FlowLogRetentionSweep.sweep"), SR("flow-job-log-retention")),
    L(E("admin/automation/flow-retention-days.spec.ts"), H("FlowLogRetentionScenarioTest")),
    D("consumer-alerting/2-flow-log-retention.md"),
    why=JOBTYPE,
    notes="Dry-run by default (`kelta.flow.retention.dry-run`).")
row("core.flows.record-actions", "Record actions: create, update, delete, query, field update", "port", "complete",
    FH("CREATE_RECORD", "UPDATE_RECORD", "DELETE_RECORD", "QUERY_RECORDS", "FIELD_UPDATE"),
    [HT("SystemMaintainedFieldScenarioTest", "flowWritesAndApiCannotChangeSystemMaintainedField")])
row("core.flows.logic-actions", "Logic actions: decision, log message, trigger flow", "port", "complete",
    FH("DECISION", "LOG_MESSAGE", "TRIGGER_FLOW"))
row("core.flows.http-callout", "HTTP callout and outbound message actions", "port", "complete",
    FH("HTTP_CALLOUT", "OUTBOUND_MESSAGE"),
    notes="finding: zero e2e coverage of HTTP callout (ROADMAP gap list); every remote call needs an enforced timeout in Kelta Next.")
row("core.flows.publish-event", "Publish-event action (external event topics)", "port", "complete",
    L(FH("PUBLISH_EVENT"), NS("kelta.event"), ST("KELTA_EVENTS")),
    notes="Publishes `kelta.event.<tenantId>.<topic>` outside `kelta.trigger.>` so flows cannot loop; custom topics join the `event-types` catalog.")
row("core.flows.sql-query", "SQL query action", "port", "complete",
    FH("SQL_QUERY"),
    notes="Registered only conditionally in IntegrationModule (the extractor does not capture the condition).")
row("core.flows.retired-actions", "Retired flow actions DELAY and CREATE_TASK", "drop", "complete",
    FH("DELAY", "CREATE_TASK"),
    why="retired per docs/authoring/flows.md and rejected at save (use `Wait` / `CREATE_RECORD`); the handlers are still registered but unreachable from a valid flow")
row("core.flows.transform-data-step", "Transform Data step in the designer", "drop", "stub",
    ["ui-registry:flow-task-resources:TRANSFORM_DATA"],
    why="offered in the designer's step picker but there is no TRANSFORM_DATA action handler and no parameter form — a UI-only stub",
    notes="finding: the step picker offers a step the engine cannot run.")
row("core.flows.scheduled-jobs", "Scheduled jobs (FLOW, SCRIPT, REPORT_EXPORT, DATA_EXPORT)", "change", "complete",
    L(SC("scheduled-jobs", "job-execution-logs"), T("scheduled_job", "job_execution_log"),
      W("POST /api/scheduled-jobs/validate-cron", "POST /api/scheduled-jobs/{id}/execute",
        "POST /api/scheduled-jobs/{id}/pause", "POST /api/scheduled-jobs/{id}/resume"),
      RT("scheduled-jobs"), UR("/scheduled-jobs"), JOB("worker:SchedulerConfig.pollAndExecute"), SR("scheduled-jobs")),
    E("admin/automation/scheduled-jobs.spec.ts"),
    why="`SchedulerConfig` poller over `scheduled_job` → `job-types` catalog + rows on the shared SKIP LOCKED queue; platform sweeps become rows of the same table",
    notes="REPORT_EXPORT emails a CSV to `config.recipients`.")

# =================================================================== core.approvals
row("core.approvals.processes", "Approval process definitions", "port", "partial",
    L(SC("approval-processes", "approval-steps"), T("approval_process", "approval_step"), RT("approval-processes"),
      UR("/approvals")),
    E("admin/automation/approvals.spec.ts"))
row("core.approvals.runtime", "Approval submit / approve / reject / recall + record locking", "port", "partial",
    L(SC("approval-instances", "approval-step-instances"), T("approval_instance", "approval_step_instance"),
      W("GET /api/approvals/history", "GET /api/approvals/lock-status", "GET /api/approvals/status",
        "POST /api/approvals/submit", "POST /api/approvals/{instanceId}/approve",
        "POST /api/approvals/{instanceId}/recall", "POST /api/approvals/{instanceId}/reject"),
      RT("approvals"), FH("SUBMIT_FOR_APPROVAL"), SR("approval-processes")),
    H("ApprovalActorScenarioTest"),
    notes="Actor comes from X-User-Id; body ids are inert. Missing: queue-approver semantics, row-level read restriction (approvals are tenant-visible).")
row("core.approvals.inbox", "Approvals inbox (end-user app)", "port", "partial",
    UR("/app/approvals"),
    E("end-user/approvals-inbox.spec.ts"),
    D("app-surfacing/2-approvals-inbox.md"))

# =================================================================== core.scripts
row("core.scripts.scripts", "Scripts: author, execute, execution logs", "change", "complete",
    L(SC("scripts", "script-execution-logs"), T("script", "script_execution_log"), W("POST /api/scripts/{id}/execute"),
      RT("scripts"), UR("/scripts"), SR("script-execution")),
    E("admin/integrations/scripts.spec.ts"),
    why="GraalVM `ScriptExecutor` → one wasmtime sandbox running tenant JS via javy, fuel + memory caps (core-wasm, spike c)",
    notes="Optional per-script `required_permission` (V156).")
row("core.scripts.script-triggers", "Script triggers", "change", "complete",
    L(SC("script-triggers"), T("script_trigger")),
    why="trigger wiring moves to the shared `trigger-types` catalog")
row("core.scripts.record-scripts", "Record-event scripts and client layout rules", "change", "complete",
    L(SC("record-scripts"), T("record_script")),
    docs=D("unified-record/6-client-event-rules.md", "unified-record/7-server-event-scripts.md"),
    why="server record-event scripts run in the wasmtime sandbox; client `SCRIPT` rules use the same formula/WASM runtime",
    notes="Security — RecordScriptHook is the enforced server gate.")
row("core.scripts.invoke-script-action", "Invoke-script flow action", "change", "complete",
    FH("INVOKE_SCRIPT"),
    why="becomes a `flow-tools` entry backed by the wasmtime sandbox; tenant scripts become reusable tools")

# =================================================================== core.events
row("core.events.record-change-events", "Record change events", "change", "complete",
    L(NS("kelta.record.changed"), ST("KELTA_RECORDS")),
    why="direct NATS publish after commit → transactional outbox relayed to JetStream with `Nats-Msg-Id` de-dup (spike j)",
    notes="""
Feeds flows, search index, webhooks, realtime and cross-pod cache eviction. `containsMaskedFields` ⇒ realtime omits data; `payloadOmitted` ⇒ re-read by id.
finding: zero black-box test of event delivery; the planned `platform/` lost-event check (kill mid-write) has no equivalent today.
""")
row("core.events.config-broadcast", "Configuration change broadcast", "change", "complete",
    L(["nats-subject:kelta.config.*"], ST("KELTA_CONFIG")),
    why="one hand-written publisher per config type → a generic `ConfigChanged` broadcast for every system collection; registries mutate only inside ConfigChanged handlers (Critical rule 3)",
    notes="""
finding: `kelta.config.api-spec.changed`, `kelta.config.environment.changed`, `kelta.config.page.changed` and `kelta.config.promotion.executed` are published with no in-repo subscriber.
finding: CLAUDE.md's NATS table omits `kelta.config.module.changed` and lists a nonexistent `kelta.config.field.changed`.
untestable: multi-pod refresh needs a second pod; covered by the new-stack-only `metadata-contract/` NATS refresh check.
""")
row("core.events.subscription-infra", "NATS subscription manager (retry, lag polling)", "change", "complete",
    ["scheduled-job:runtime:runtime-messaging-nats:*"],
    why="startup retry + lag polling move into core-events consumer infrastructure on the outbox relay",
    notes="untestable: internal plumbing with no public surface.")
row("core.events.worker-assignment", "Worker assignment change events", "drop", "stub",
    NS("kelta.worker.assignment.changed"),
    why="the gateway subscribes to `kelta.worker.assignment.changed.*` but nothing in the codebase publishes it — dead subscription",
    notes="finding: dead gateway subscription (no publisher).")

# =================================================================== core.audit
row("core.audit.field-history", "Field history tracking", "port", "complete",
    L(SC("field-history"), T("field_history"), RT("field-history"), SR("field-history")),
    H("FieldHistoryScenarioTest"))
row("core.audit.record-versions", "Record versioning and history tab", "change", "complete",
    L(SC("record-versions"), T("record_version"), RT("record-versions"), JOB("worker:RecordVersionRetentionSweep.sweep"),
      SR("record-versioning")),
    L(E("end-user/record-history.spec.ts"), H("RecordVersionScenarioTest")),
    why="retention sweep → a job-type row (dry-run is a setting); otherwise ported as is",
    notes="Security — RecordVersionSecurityAdvice. DELETED author = last updater; historical lookup ids render raw.")
row("core.audit.setup-audit-trail", "Setup audit trail", "port", "complete",
    L(SC("setup-audit-entries"), T("setup_audit_trail"), RT("setup-audit-entries"), UR("/audit-trail"),
      ["audit-event:setup-audit:*"]),
    L(E("admin/monitoring/audit-trail.spec.ts"), H("SetupAuditActionScenarioTest")))
row("core.audit.security-audit-log", "Security audit log", "change", "complete",
    L(SC("security-audit-logs"), T("security_audit_log"), RT("security-audit-logs"), UR("/security-audit"),
      ["audit-event:security-log:*", "audit-event:security-audit-log:*", "audit-event:gateway:*",
       "audit-event:*-log-line:*"]),
    E("admin/security/security-audit.spec.ts"),
    why="`SecurityAuditLogger` enums + `security_event=` log literals → `audit-event-types` catalog (modules add entries)",
    notes="finding: most security events are Loki log lines (43 hand-written literals), not rows; 11 enum event types have no use site.")
row("core.audit.login-history", "Login history", "port", "complete",
    L(SC("login-history"), T("login_history"), RT("login-history"), UR("/login-history")),
    E("admin/security/login-history.spec.ts"))

# =================================================================== core.tenancy
row("core.tenancy.tenants", "Tenants: create, provision, admin invite", "port", "complete",
    L(SC("tenants"), T("tenant"), RT("tenants"), UR("/tenants"), W("POST /api/tenants/{id}/admin-invite"),
      SR("multi-tenancy-governors")),
    L(E("admin/tenants/tenants.spec.ts"), H("TenantAdminProvisioningScenarioTest")),
    phase=1,
    notes="New tenant admins are claimed by invite (no default password).")
row("core.tenancy.bootstrap-token", "Tenant bootstrap token (short-lived admin PAT)", "port", "complete",
    W("POST /api/tenants/{id}/bootstrap-token"),
    L(H("TenantBootstrapTokenScenarioTest"),
      [ET("admin/tenants/tenants.spec.ts", "Tenants › offers a Bootstrap token action that opens and cancels without minting")]))
row("core.tenancy.governor-limits", "Governor limits and tiers", "change", "complete",
    L(W("GET /api/governor-limits", "PUT /api/governor-limits", "PUT /api/governor-limits/tier"),
      RT("governor-limits"), UR("/governor-limits"), ["quota:*"]),
    E("admin/monitoring/governor-limits.spec.ts"),
    why="`TenantTierQuotas` keys + tier values → `quotas` + `tiers` catalogs; the platform operator edits tiers",
    notes="""
finding: quotas `maxReports` and `maxWorkflows` are defined but never read; `maxUsers` is only displayed by GovernorLimitsController, never enforced.
finding: `storageGb` is enforced only on attachment upload (AttachmentUploadController), which reads the tenant's explicit limit and falls back to a hardcoded 10 GB instead of the tier default (FREE = 1 GB, ENTERPRISE = unlimited); media-field uploads are not counted.
""")
row("core.tenancy.custom-domains", "Custom domains (add, verify, remove)", "port", "complete",
    L(W("GET /api/admin/domains", "POST /api/admin/domains", "POST /api/admin/domains/{domainId}/verify",
        "DELETE /api/admin/domains/{domainId}"), T("tenant_custom_domain")),
    notes="Resolution happens at the edge (edge.custom-domain-routing).")
row("core.tenancy.credentials-vault", "Credentials vault (typed, encrypted, OAuth-capable)", "change", "complete",
    L(SC("credentials", "credential-oauth-tokens"), T("credential", "credential_oauth_token"),
      W("GET /api/credentials/templates", "GET /api/credentials/types", "POST /api/credentials/test",
        "POST /api/credentials/{id}/test", "POST /api/credentials/oauth/complete",
        "POST /api/credentials/{id}/oauth/authorize-url"),
      UR("/credentials"), ["credential-type:*"]),
    phase=3,
    why="8 `CredentialType` classes → `credential-types` catalog with JSON schemas; modules add types",
    notes="Secrets are credentials in the vault, never settings (ROADMAP Unified settings).")
row("core.tenancy.config-health", "Config-health governance score", "port", "complete",
    L(W("GET /api/config-health"), RT("config-health"), UR("/monitoring/health"), SR("config-health-governance")),
    notes="One-click AI remediation not built.")
row("core.tenancy.packages", "Configuration packages: export, preview, import, history", "port", "complete",
    L(W("POST /api/packages/export", "POST /api/packages/import", "POST /api/packages/import/preview",
        "GET /api/packages/history"),
      SC("packages", "package-items"), T("package", "package_history", "package_item", "platform_instance"),
      RT("packages"), UR("/packages"), SR("configuration-packages")),
    L(E("admin/building/packages.spec.ts"), C("ci/templates-roundtrip-check.sh")),
    ["docs/authoring/packages.md"],
    notes="`platform_instance` is the per-installation id for cross-cluster package provenance (V157). Any id inside a JSON config column must export with a natural key.")
row("core.tenancy.tenant-templates", "Tenant templates (installable example apps)", "change", "complete",
    tests=C("examples/templates/applicant-tracking/install.sh", "examples/templates/crm/install.sh",
            "examples/templates/inspections/install.sh", "ci/templates-install-check.sh"),
    why="templates are install scripts today; Kelta Next lets a new tenant or sandbox start from a chosen template (modules, packages, profiles, theme) — ROADMAP P2 enhancement")
row("core.tenancy.cell-routing", "Cell-based tenant routing", "later", "planned",
    SR("cell-based-tenant-routing-the-runtime-does-not-route-by-cellid"),
    why="⚪ planned: `tenant.cell_id` exists but nothing reads it; no slice in the ROADMAP phases")

# =================================================================== core.search
row("core.search.full-text", "Global full-text search", "port", "complete",
    L(W("GET /api/_search"), RT("search"), T("search_index"), UR("/app/search"), SR("global-full-text-search")),
    E("end-user/global-search.spec.ts"),
    notes="`tsvector` today; spike k evaluates `pg_search`. Masking-configured fields are excluded from the index.")
row("core.search.search-settings", "Search settings and reindex", "port", "complete",
    L(W("GET /api/admin/search-reindex", "POST /api/admin/search-reindex"), UR("/search-settings")),
    E("admin/setup/search-settings.spec.ts"))

# =================================================================== core.ui-meta
row("core.ui-meta.page-layouts", "Page layouts (sections, fields, related lists)", "port", "complete",
    L(SC("page-layouts", "layout-sections", "layout-fields", "layout-related-lists"),
      T("page_layout", "layout_section", "layout_field", "layout_related_list"), RT("page-layouts"), UR("/layouts")),
    E("admin/customization/page-layouts.spec.ts", "admin/customization/related-list-column-order.spec.ts"),
    ["docs/authoring/page-layouts.md"])
row("core.ui-meta.layout-tree-api", "Layout tree endpoint (idempotent apply)", "port", "complete",
    L(W("GET /api/page-layouts/{layoutId}/tree", "PUT /api/page-layouts/{layoutId}/tree",
        "PUT /api/collections/{collectionName}/layouts/{layoutName}/tree"), SR("layout-tree-endpoint")),
    notes="Upsert by natural key, returns {created,updated,deleted,unchanged}, 400 with `source.pointer`.")
row("core.ui-meta.layout-assignments", "Layout assignments (per profile / record type)", "change", "complete",
    L(SC("layout-assignments"), T("layout_assignment")),
    why="assignments generalize to slot assignments (`detail.tab`, `detail.rail`, … per collection / record type / profile)")
row("core.ui-meta.layout-rules", "Conditional layout rules", "port", "complete",
    L(SC("layout-rules"), T("layout_rule")),
    docs=D("app-platform/1-conditional-visibility.md", "unified-record/6-client-event-rules.md"))
row("core.ui-meta.list-views", "Saved list views (shared)", "port", "complete",
    L(SC("list-views"), T("list_view"), RT("list-views"), UR("/listviews"), SR("end-user-list-views")),
    E("admin/customization/list-views.spec.ts"),
    ["docs/authoring/list-views.md"])
row("core.ui-meta.saved-views-favorites", "Personal saved views, favorites and UI preferences", "port", "complete",
    L(SC("user-ui-preferences"), T("user_ui_preference")),
    L(E("end-user/favorites-server-backed.spec.ts"), H("UserPreferenceScenarioTest")),
    D("app-data-entry/1-user-preferences.md", "app-surfacing/5-saved-views.md"),
    notes="Recents stay localStorage-only.")
row("core.ui-meta.menus", "Apps and navigation menus", "change", "complete",
    L(SC("ui-menus", "ui-menu-items"), T("ui_menu", "ui_menu_item"),
      W("GET /api/ui-menus/{name}/tree", "PUT /api/ui-menus/{name}/tree"), RT("ui-menus"), UR("/menus"),
      ["ui-nav-grammar:*"]),
    E("admin/building/menu-builder.spec.ts", "end-user/navigation.spec.ts"),
    ["docs/authoring/ui-menus.md"] + D("app-platform/3-apps-nav.md"),
    why="closed `navTabs.ts` path grammar → `ui-menu-items.routeId` referencing `ui-routes`, so a path rename never breaks a menu",
    notes="finding: MenuBuilder does not persist nesting; submenus are authorable only via API/MCP.")
row("core.ui-meta.page-builder", "Page builder (custom UI pages)", "change", "partial",
    L(SC("ui-pages"), T("ui_page"), W("GET /api/pages/widgets", "GET /api/pages/config-schema", "POST /api/ui-pages/validate"),
      RT("ui-pages"), UR("/pages"), ["ui-registry:page-widgets:*"], SR("page-builder")),
    L(E("admin/building/page-builder.spec.ts", "page-builder-v2.spec.ts"), H("UiPageCreateScenarioTest")),
    [".claude/docs/specs/page-builder-parity.md", "docs/authoring/ui-pages.md"]
    + D("page-builder/2a-widget-registry.md", "page-builder/2b-inspector-palette.md", "page-builder/2c-layout-engine.md",
        "page-builder/2d-binding-expressions.md", "page-builder/2e-events-actions.md", "page-builder/2f-typed-forms.md",
        "page-builder/2g-widget-breadth.md", "app-platform/2-computed-variables.md", "app-platform/4-undo-redo.md"),
    why="page builder generalizes to the view builder over the component catalog (descriptors drive palette, inspector, validation); 33-widget registry → `components` catalog",
    notes="finding: plugin/module page components are rejected by the page validator; no positive Playwright e2e of the builder canvas.")
row("core.ui-meta.page-render", "Page render contract and per-page authorization", "change", "partial",
    L(W("GET /api/pages/{slug}/render"), RT("pages")),
    H("PageRenderAuthzScenarioTest", "PageRenderV2ScenarioTest"),
    D("page-builder/1g-render-contract-v2.md", "page-builder/1h-per-page-authz.md"),
    why="render contract v2 generalizes to `ui-views`, rendered by the shell's view runtime; deny → 404 kept")
row("core.ui-meta.custom-pages-app", "Custom pages in the end-user app", "port", "partial",
    UR("/app/p/:pageSlug"),
    E("end-user/custom-page.spec.ts"),
    notes="Becomes a `ui-routes` row targeting a view.")
row("core.ui-meta.translations", "Tenant UI translations (i18n overlay)", "port", "complete",
    L(SC("ui-translations"), T("ui_translation"), UR("/translations"), SR("tenant-i18n-authoring")),
    H("UiTranslationScenarioTest"),
    D("app-intelligence/4-tenant-i18n.md"),
    notes="Gaps: missing-key report, >2000-row lazy fetch, metadata-label consumers.")
row("core.ui-meta.quick-actions", "Quick actions on records", "port", "complete",
    L(SC("quick-actions"), T("quick_action"), SR("quick-actions")),
    H("QuickActionScenarioTest"))

# =================================================================== core.modules
row("core.modules.registry", "Installed modules: list, enable, disable, health, uninstall", "port", "partial",
    L(W("GET /api/modules", "DELETE /api/modules/{moduleId}", "POST /api/modules/{moduleId}/enable",
        "POST /api/modules/{moduleId}/disable", "GET /api/modules/{moduleId}/health",
        "GET /api/modules/{moduleId}/actions", "GET /api/modules/{moduleId}/provisioned-resources"),
      T("tenant_module", "tenant_module_action", "module_provisioned_resource"), RT("modules"), UR("/modules"),
      SR("extensibility-modules")),
    E("admin/integrations/modules.spec.ts"),
    [".claude/docs/specs/module-platform/README.md"] + D("module-platform/2-provenance-provisioning.md"))
row("core.modules.install-plan", "Module install by URL: plan, consent, install, upgrade, uninstall plan", "change", "partial",
    W("POST /api/modules/plan", "POST /api/modules/install", "POST /api/modules/{moduleId}/upgrade",
      "GET /api/modules/{moduleId}/uninstall-plan"),
    L([HT("ExternalModuleInstallScenarioTest", "installUseAndUninstall"), HT("ExternalModuleInstallScenarioTest", "staleHashIsRefused"),
       ET("admin/integrations/modules.spec.ts", "Modules › installs an external module by URL after reviewing its plan")]),
    [".claude/docs/specs/module-platform/9-external-modules.md", ".claude/docs/specs/module-platform/3-lifecycle.md",
     "docs/module-protocol/openapi.yaml"],
    why="manifest v1 → protocol v2 (scope + tier, per-capability runtime native|wasm|http, catalogs, settings definitions)")
row("core.modules.signing-jwks", "Module signing keys and JWKS", "port", "complete",
    L(W("GET /api/modules/signing-keys", "POST /api/modules/signing-keys", "POST /api/modules/signing-keys/{id}/activate",
        "POST /api/modules/signing-keys/{id}/retire", "DELETE /api/modules/signing-keys/{id}",
        "GET /api/modules/.well-known/jwks.json"), T("tenant_module_signing_key")),
    notes="ES256 assertions with body_sha256 + htm/htu; security path (never auto-merge).")
row("core.modules.invocation", "Module invocation: remote actions, hooks, routes, webhooks", "change", "partial",
    L(FH("RemoteActionHandler"),
      W("GET /api/modules/{moduleId}/x/**", "POST /api/modules/{moduleId}/x/**", "PUT /api/modules/{moduleId}/x/**",
        "PATCH /api/modules/{moduleId}/x/**", "DELETE /api/modules/{moduleId}/x/**",
        "POST /api/modules/webhooks/{tenantId}/{moduleId}"),
      JOB("worker:ExternalModuleReconcileScheduler.reconcile"), ["module-protocol:*"]),
    [HT("ExternalModuleInstallScenarioTest", "invokesTheModule")],
    why="protocol v1 → v2: async actions with task tokens, module triggers, service ports brokered by core, streaming routes through edge, wasm runtime mode for sync hooks",
    notes="finding: module routes declare no permission; the circuit breaker is per pod.")
row("core.modules.event-delivery", "Module event delivery and dead letter", "change", "partial",
    T("module_event_dead_letter"),
    [HT("ExternalModuleInstallScenarioTest", "deliversEventsAndPinsTheUiBundle")],
    why="delivery shares one at-least-once engine with outbound webhooks (JetStream retries + dead letter)",
    notes="finding: dead letters are neither listed nor replayable today.")
row("core.modules.ui-bundles", "Module UI bundles and plugins page", "change", "partial",
    L(W("GET /api/modules/{moduleId}/ui-bundle.js"), UR("/plugins"), ["ui-registry:plugin-extension-points:*"]),
    L(E("admin/plugins/plugins.spec.ts"), [HT("ExternalModuleInstallScenarioTest", "deliversEventsAndPinsTheUiBundle")]),
    why="one global `__keltaComponentRegistry` bundle → ES-module MFEs with an import map, SHA-256 pinned, served from the Kelta origin; plugins page becomes the component catalog page",
    notes="finding: module UI is same-origin today (the JAR signature is the whole trust model).")
row("core.modules.jar-runtime", "Runtime JAR module install and load", "change", "partial",
    L(W("POST /api/modules/install-jar"), JOB("worker:ModuleLoadRetryScheduler.retryPendingLoads"),
      FH("anonymous:ModuleRegistrar#1")),
    why="the JAR SPI is not carried over: modules install by URL over protocol v2 (wasm/http runtime); the one JAR module (billing) is rebuilt as kn-billing in Phase 4",
    notes="finding: native images cannot run uploaded JARs; JAR reinstall/upgrade returns 409 and `manifest.permissions` is unread.")
row("core.modules.stub-mode", "Module stub mode", "drop", "stub",
    FH("anonymous:ModuleRegistrar#2"),
    why="opt-in `kelta.modules.stub-mode` handler returns a canned success for any module action — a dev/test stub, not a tenant feature")
row("core.modules.service-principals", "Module service principals", "port", "complete",
    tests=H("ModuleServicePrincipalScenarioTest"),
    notes="A SERVICE user per module install: not a seat, cannot sign in, confined to its profile's grants.")
row("core.modules.marketplace", "Module marketplace (\"Kelta Exchange\")", "later", "planned",
    SR("kelta-exchange-module-marketplace"),
    why="⚪ planned; ROADMAP lists it as a post-parity enhancement (Phase 8)")

# =================================================================== edge
row("edge.tenant-resolution", "Tenant resolution by slug", "port", "complete",
    L(W("GET /internal/tenants/slug-map"), JOB("gateway:GatewayCacheManager.refreshTenantSlugsFromWorker")),
    [HT("TenantIsolationScenarioTest", "unknownSlugReturns404"), HT("TenantIsolationScenarioTest", "bothSeededTenantsExist"),
     HT("CollectionLifecycleScenarioTest", "unknownSlugReturns404")],
    phase=1,
    notes="Slug map refresh poll → NATS-fed registry in kn-edge.")
row("edge.custom-domain-routing", "Custom-domain tenant resolution", "port", "complete",
    W("GET /internal/domains/resolve"))
row("edge.jwt-auth", "JWT authentication and public path lists", "port", "complete",
    RT("path-list:anonymous-only-public-paths", "path-list:public-paths", "path-list:unauthenticated-paths"),
    [HT("AuthFlowScenarioTest", "gatewayAcceptsValidToken"), HT("AuthFlowScenarioTest", "gatewayRejectsNoToken"),
     HT("TenantIsolationScenarioTest", "tokenForTenantARejectedOnTenantBSlug"),
     HT("TenantIsolationScenarioTest", "tokenGrantsAccessToOwnTenantSlug"),
     HT("TenantIsolationScenarioTest", "unauthenticatedRequestRejectedOnBothSlugs")],
    phase=1)
row("edge.pat-auth", "PAT authentication and revocation", "change", "complete",
    W("GET /api/me/tokens/validate/{tokenHash}", "POST /internal/tokens/{tokenHash}/last-used"),
    H("PortalPatCallerTypeScenarioTest"),
    why="Redis PAT revocation → NATS KV watch; `lastUsedAt` stamping stays once per window",
    notes="The gateway calls `GET /api/me/tokens/validate/{hash}` on the worker today.")
row("edge.routing", "Request routing to services", "change", "complete",
    L(RT("admin"), W("GET /internal/bootstrap"), JOB("gateway:RouteInitializer.scheduleBootstrapRetry#schedule")),
    [HT("AuthFlowScenarioTest", "gatewayForwardsToWorker"), HT("CollectionLifecycleScenarioTest", "gatewayRoutesSeededCollection"),
     "ci-script:ci/doc-http-paths.ts"],
    phase=1,
    why="hand-kept `STATIC_ROUTES` (59 + 2) + bootstrap poll → routes fed from the collection/module registry on Pingora (Critical rule 7, spike i)",
    notes="finding: a 2026-07 audit found real controllers unreachable because they lacked a static gateway route; the hand-kept list is the failure mode.")
row("edge.route-authz", "Route-level authorization at the edge", "change", "complete",
    why="Cerbos route check → in-process Cedar route check in kn-edge",
    phase=1,
    notes="finding: harness and e2e Cerbos is allow-all, so no route-level deny is tested.")
row("edge.rate-limiting", "Rate limits, daily API quota, public-traffic hardening", "change", "partial",
    L(W("GET /internal/governor-limits"), SR("rate-limiting", "public-traffic-hardening")),
    docs=D("consumer-alerting/7-public-traffic-hardening.md"),
    why="Redis-backed fixed windows → GCRA with NATS KV sync (spike h); paths, budgets and exempt CIDRs become settings",
    notes="""
finding: no test proves two replicas share a counter, and e2e no longer exercises the limiters (ROADMAP: rate limits have zero e2e coverage).
Portal public paths are limited in kelta-auth, not the gateway.
""")
row("edge.ip-allowlist", "Tenant IP allowlist", "port", "complete",
    L(W("GET /internal/ip-allowlists"), UR("/network-access"), SR("tenant-ip-allowlist")),
    L(E("admin/security/network-access.spec.ts"), H("TenantIpAllowlistScenarioTest")),
    notes="Judges the socket peer until `kelta.security.trusted-proxies` is set; MANAGE_TENANTS bypass; fail-open.")
row("edge.geo", "IP geolocation (GeoLite2)", "port", "partial",
    L(JOB("gateway:GeoIpDatabaseManager.refresh"), SR("ip-geolocation")),
    H("GeoCaptureScenarioTest"),
    notes="The geo DB becomes a `providers` entry; per-collection `captureGeo` stamps record writes.")
row("edge.security-headers", "Security headers and CSP", "change", "complete",
    why="today sends security headers but no CSP; Kelta Next adds strict CSP (`script-src 'self'`) with import-map integrity",
    phase=1)
row("edge.realtime", "WebSocket realtime invalidation", "port", "complete",
    L(["endpoint:gateway:GET /ws/realtime"], SR("websocket-realtime-presence")),
    E("end-user/realtime-updates.spec.ts"),
    D("app-surfacing/4-realtime-client.md"),
    notes="Invalidation-only: pushed data is never cached by the client. No per-subscriber FLS server-side.")
row("edge.presence", "Presence (who is viewing)", "port", "complete",
    L(JOB("gateway:PresenceService.PresenceService#scheduleAtFixedRate"), NS("kelta.presence"), ST("KELTA_PRESENCE")),
    docs=D("app-intelligence/3-presence.md"),
    notes="finding: zero e2e coverage of presence (ROADMAP gap list).")

# =================================================================== identity
row("identity.oidc-provider", "OIDC / OAuth 2.1 provider (authorize, token, JWKS, userinfo)", "port", "complete",
    L(AUTH("GET /.well-known/oauth-authorization-server", "GET /.well-known/openid-configuration",
           "GET /oauth2/authorize", "POST /oauth2/authorize", "POST /oauth2/token", "GET /oauth2/jwks",
           "POST /oauth2/introspect", "POST /oauth2/revoke", "GET /userinfo", "POST /userinfo"),
      T("oauth2_authorization", "oauth2_registered_client"), SR("auth-identity")),
    [HT("AuthFlowScenarioTest", "accessTokenHasRequiredClaims")],
    phase=1,
    notes="These paths are Spring Authorization Server defaults inferred by the extractor, not read from code; OIDF conformance (spike e) is the real oracle.")
row("identity.consent", "OAuth consent screen", "port", "complete",
    L(AUTH("GET /oauth2/consent"), T("oauth2_authorization_consent")))
row("identity.refresh-rotation", "Refresh-token rotation for the SPA client", "port", "complete",
    phase=1,
    notes="Public SPA client gets rotating refresh tokens (30-day idle). finding: zero black-box test of refresh rotation; idle logout was a real prod bug (2026-10).")
row("identity.authorization-retention", "Expired authorization sweep", "change", "complete",
    JOB("auth:AuthorizationRetentionSweep.sweep"),
    why=JOBTYPE,
    notes="untestable: background housekeeping with no public surface; verify via job-run rows in Kelta Next.")
row("identity.password-login", "Password sign-in pages", "change", "complete",
    L(AUTH("GET /login", "POST /login", "ANY /error"), T("user_credential")),
    E("auth/login.spec.ts", "auth/real-sign-in.spec.ts"),
    phase=1,
    why="Thymeleaf pages + wording → `auth-methods` + themed identity templates; defaults reproduce today's markup and form ids for the acceptance suite",
    notes="Kelta Next must verify today's `{bcrypt}` hashes (spike g).")
row("identity.direct-login", "Direct login (test-only token endpoint)", "change", "complete",
    AUTH("POST /auth/direct-login"),
    [HT("AuthFlowScenarioTest", "directLoginReturnsAccessToken")] + H("SandboxAdminLoginScenarioTest"),
    phase=1,
    why="kept only behind a test setting (`/auth/direct-login` behind a test setting, ROADMAP kn-identity)")
row("identity.sessions-signout", "Sessions, sign-out and session revocation", "change", "complete",
    AUTH("POST /auth/session", "DELETE /auth/session", "GET /connect/logout", "POST /connect/logout",
         "POST /internal/tenants/{tenantId}/users/{userId}/revoke-sessions"),
    L(H("AdminSignOutScenarioTest"), E("auth/logout.spec.ts")),
    phase=1,
    why="Redis auth sessions → NATS KV sessions with a revocation watch (spike h)")
row("identity.forgot-password", "Forgot / reset password", "port", "complete",
    AUTH("GET /forgot-password", "POST /forgot-password", "GET /reset-password", "POST /reset-password",
         "POST /auth/password/reset-request", "POST /auth/password/reset"),
    E("auth/forgot-password.spec.ts"),
    notes="A password change ends the user's other sessions and revokes their refresh tokens.")
row("identity.password-change", "Forced and self-service password change", "port", "complete",
    AUTH("GET /change-password", "POST /change-password", "POST /auth/password/change"),
    L([HT("BaselineAdminPasswordScenarioTest", "forcedChangeCompletes")], C("ci/admin-first-sign-in.sh")),
    phase=1)
row("identity.bootstrap-admin", "Platform admin bootstrap password", "port", "complete",
    tests=[HT("BaselineAdminPasswordScenarioTest", "baselinePasswordIsRejected"),
           HT("BaselineAdminPasswordScenarioTest", "bootLogNamesTheAccountButNotTheValue")],
    phase=1)
row("identity.email-verification", "Email verification", "port", "complete",
    AUTH("GET /auth/email/verify", "POST /auth/email/send-verification"))
row("identity.mfa", "Multi-factor auth: TOTP and recovery codes", "port", "complete",
    L(AUTH("GET /mfa-challenge", "POST /mfa-challenge", "POST /mfa-challenge/recovery", "GET /mfa-setup",
           "POST /mfa-setup", "POST /mfa-setup/complete"),
      T("user_totp_secret", "user_recovery_code"), SR("mfa")),
    notes="""
finding: zero e2e coverage of MFA (ROADMAP gap list).
finding: status.md cites `MfaController (/api/auth/mfa/*)`; the mappings are `/mfa-challenge` and `/mfa-setup` in kelta-auth.
""")
row("identity.mfa-admin", "MFA policy and per-user reset (admin)", "port", "complete",
    L(W("GET /api/admin/mfa/policy", "PUT /api/admin/mfa/policy", "GET /api/admin/mfa/users/{userId}/status",
        "POST /api/admin/mfa/users/{userId}/reset"), UR("/mfa-policy")))
row("identity.sms-otp", "SMS one-time codes", "port", "complete",
    L(AUTH("POST /auth/sms/send", "POST /auth/sms/verify"), W("POST /internal/sms/send", "POST /internal/sms/verify"),
      T("sms_verification")),
    notes="`SmsProvider` SPI (Twilio) becomes a `providers` entry.")
row("identity.oidc-federation", "OIDC federation (per-tenant external IdPs)", "port", "complete",
    L(AUTH("GET /oauth2/authorization/{registrationId}", "GET /login/oauth2/code/{registrationId}"),
      W("GET /internal/oidc/by-issuer", "GET /internal/oidc/providers"),
      SC("oidc-providers"), T("oidc_provider"), RT("oidc-providers"), UR("/oidc-providers")),
    L(E("admin/customization/oidc-providers.spec.ts"), H("OidcProviderSecretScenarioTest")),
    notes="Client secret encrypted on save, discovery on save; needs KELTA_ENCRYPTION_KEY.")
row("identity.saml-sso", "SAML 2.0 SSO", "port", "complete",
    L(AUTH("GET /saml2/authenticate/{registrationId}", "GET /saml2/metadata/{registrationId}",
           "POST /login/saml2/sso/{registrationId}"),
      W("GET /internal/saml/by-entity-id", "GET /internal/saml/providers"),
      SC("saml-providers"), T("saml_provider"), SR("saml-2-0-sso")),
    H("SamlProviderScenarioTest"),
    notes="finding: zero e2e coverage of SAML (positive e2e needs a live IdP); spike f checks `samael` against Keycloak.")
row("identity.saml-slo", "SAML single logout", "port", "complete",
    AUTH("GET /logout/saml2/initiate", "POST /logout/saml2/slo"))
row("identity.jit-provisioning", "Just-in-time user provisioning from federation", "port", "complete",
    W("GET /internal/user-identity", "POST /internal/user-identity/jit", "GET /internal/profile/by-name"),
    notes="Internal contract between identity and core (kn-protocol/internal/).")
row("identity.magic-link-login", "Magic-link portal login", "port", "partial",
    L(AUTH("GET /portal/login", "GET /portal/login/verify", "POST /portal/login/request"), T("portal_login_token"),
      SR("telehealth-portal-identity-headless-auth")),
    E("auth/portal-login.spec.ts"),
    D("telehealth/1-portal-identity.md"))
row("identity.headless-portal-auth", "Headless portal auth API for external frontends", "port", "partial",
    L(AUTH("POST /portal/api/login/request", "POST /portal/api/login/verify"),
      W("GET /api/admin/tenant/portal-auth-settings", "PUT /api/admin/tenant/portal-auth-settings")),
    docs=D("telehealth/8-portal-auth-headless.md"),
    notes="Missing: portal refresh tokens, revocation of issued portal JWTs, allowlist authoring UI. Security — not auto-merged.")
row("identity.portal-signup", "Portal self-signup", "port", "partial",
    L(AUTH("POST /portal/api/signup"), W("POST /api/internal/portal/signup")),
    docs=D("consumer-alerting/5-portal-member-surface.md"),
    notes="Always 202, off by default, seat-capped.")
row("identity.bot-challenge", "Proof-of-work bot challenge (ALTCHA)", "port", "partial",
    AUTH("GET /portal/api/challenge"),
    docs=D("consumer-alerting/7-public-traffic-hardening.md"))
row("identity.connected-app-oauth", "Connected-app OAuth grants (client credentials, auth code)", "port", "complete",
    tests=L([HT("ModuleServicePrincipalScenarioTest", "plainConnectedAppKeepsThePlainToken")]),
    notes="Clients resolve live from `connected_app` (no restart); PKCE/consent honored; every issued token recorded.")

# =================================================================== notify
row("notify.email-send", "Email send API and email log", "port", "complete",
    L(W("POST /api/email/send", "GET /api/email/logs"), SC("email-logs"), T("email_log"), RT("email"),
      SR("integration")),
    phase=2,
    notes="finding: zero e2e coverage of SMTP send (ROADMAP gap list); Mailpit is only exercised through forgot-password and portal login.")
row("notify.internal-email", "Internal email service (invites, templated sends)", "port", "complete",
    W("POST /api/internal/email/invite", "POST /api/internal/email/send", "POST /api/internal/email/send-template"),
    E("auth/forgot-password.spec.ts"),
    phase=2,
    notes="Becomes the `notify.send` port in Kelta Next.")
row("notify.tenant-email-settings", "Per-tenant SMTP override", "change", "complete",
    L(W("GET /api/admin/tenant/email-settings", "PUT /api/admin/tenant/email-settings",
        "POST /api/admin/tenant/email-settings/test"), UR("/email-settings")),
    E("admin/setup/email-settings.spec.ts"),
    why="tenant SMTP columns → a `providers` entry (SMTP/SES) + a vault credential per tenant",
    notes="finding: `/email-settings` has no setup-hub entry.")
row("notify.email-templates", "Email templates with tenant overrides", "change", "complete",
    L(SC("email-templates"), T("email_template"),
      W("GET /api/admin/email-templates", "POST /api/admin/email-templates/{templateKey}/override",
        "DELETE /api/admin/email-templates/{templateKey}/override"), RT("email-templates"), UR("/email-templates")),
    E("admin/automation/email-templates.spec.ts"),
    phase=2,
    why="system email wording → `message-templates` catalog with locale variants; tenants override per template")
row("notify.suppression-unsubscribe", "Email suppression list and one-click unsubscribe", "port", "complete",
    L(SC("email-suppressions"), T("email_suppression"), W("GET /api/track/email-unsubscribe", "POST /api/track/email-unsubscribe")),
    notes="`EMAIL_ALERT transactional:false` checks suppression and sends List-Unsubscribe; plain `queueEmail` does not.")
row("notify.ses-feedback", "SES bounce and complaint webhook", "port", "complete",
    W("POST /api/webhooks/ses"))
row("notify.email-alert-action", "Email-alert flow action", "port", "complete",
    FH("EMAIL_ALERT"),
    phase=3)
row("notify.in-app-notifications", "In-app notifications and bell", "port", "complete",
    L(T("notification"), W("GET /api/me/notifications", "POST /api/me/notifications/read-all",
                           "POST /api/me/notifications/{id}/read"), FH("SEND_NOTIFICATION")),
    E("end-user/notification-bell.spec.ts"),
    phase=2)
row("notify.push", "Push notifications (Web Push, FCM, APNs) and device registry", "port", "partial",
    L(W("GET /api/devices", "POST /api/devices", "DELETE /api/devices/{deviceId}", "GET /api/devices/vapid-public-key",
        "POST /api/admin/notifications"), T("push_device"), RT("devices"), SR("browser-web-push")),
    H("PushDeviceScenarioTest"),
    docs=D("consumer-alerting/6-web-push.md"),
    notes="finding: no per-tenant VAPID keys; key rotation invalidates every subscription.")

# =================================================================== files
row("files.attachments", "Record attachments (presigned upload, finalize, delete)", "port", "complete",
    L(SC("attachments"), T("file_attachment"),
      W("POST /api/attachments/upload-url", "POST /api/attachments/{id}/finalize", "DELETE /api/attachments/{id}"),
      SR("notes-attachments")),
    notes="finding: zero e2e coverage of files — the e2e stack has no object store (ROADMAP gap list).")
row("files.notes", "Record notes", "port", "complete",
    L(SC("notes"), T("note")))
row("files.file-serving", "Direct file serving (range requests)", "port", "complete",
    L(W("GET /api/files/**"), RT("files"), SR("direct-file-serving")))
row("files.image-transforms", "Image transforms", "port", "complete",
    L(W("GET /api/images/**"), RT("images"), SR("image-transforms")))
row("files.media-fields", "Media fields (public-capable uploads)", "port", "complete",
    L(W("POST /api/{collectionName}/upload-url",
        "GET /api/{collectionName}/download/{keyTenant}/{keyCollection}/{objectId}/{fileName}"),
      SR("media-fields-public-capable-uploads")),
    H("MediaFieldScenarioTest"),
    notes="finding: media objects have no cleanup and no governor accounting; declared size is advisory.")

# =================================================================== ai
AI_TABLES = "finding: kelta-ai keeps its own Flyway migrations (ai_agent, ai_conversation, ai_message, ai_token_usage, ai_config, ai_agent_execution); the tables extractor reads only kelta-worker's, so these 6 tables are missing from sources/tables.json."
row("ai.chat", "AI chat assistant (SSE streaming, history)", "port", "complete",
    L(AIE("POST /api/ai/chat", "POST /api/ai/chat/stream", "GET /api/ai/conversations", "GET /api/ai/conversations/{id}",
          "GET /api/ai/conversations/{id}/messages"), RT("ai")),
    docs=D("ai-chat-length-guard-design.md"),
    notes="finding: zero e2e coverage of AI (ROADMAP gap list); acceptance needs a stub Anthropic server.\n" + AI_TABLES)
row("ai.config", "AI settings (model, enablement)", "change", "complete",
    L(AIE("GET /api/ai/config", "PUT /api/ai/config"), UR("/ai-settings")),
    why="model in env + `SystemPromptService` prompts → `providers` + `prompt-templates` catalogs + settings",
    notes="finding: `/ai-settings` has no setup-hub entry.")
row("ai.usage", "AI token usage ledger", "port", "complete",
    AIE("GET /api/ai/usage"),
    notes="Reads `aiTokensPerMonth` / `aiEnabled` quotas.")
row("ai.proposals", "AI proposals and AI page generation", "port", "complete",
    AIE("POST /api/ai/proposals/{id}/apply"),
    docs=D("app-intelligence/2-ai-page-generation.md"),
    notes="finding: the widget allow-list is duplicated between the UI and `ProposalService.ALLOWED_WIDGET_TYPES`. Page generation creates unpublished drafts only.")
row("ai.agents", "Governed AI agents", "port", "complete",
    L(AIE("GET /api/ai/agents", "POST /api/ai/agents", "GET /api/ai/agents/{id}", "PUT /api/ai/agents/{id}",
          "DELETE /api/ai/agents/{id}", "POST /api/ai/agents/{id}/run", "GET /api/ai/agents/{id}/executions"),
      UR("/ai-agents"), SR("governed-ai-agents")),
    notes="Bounded tool-use runtime, audited executions, PII masking of tool results; becomes the `AI_AGENT` flow tool too.")
row("ai.flow-generation", "AI flow generation", "port", "complete",
    AIE("POST /api/ai/flows/generate"))
row("ai.semantic-search", "Semantic search / RAG over VECTOR fields", "port", "complete",
    L(W("POST /api/{collection}/semantic-search"), SR("semantic-search-rag")),
    notes="Embeddings move to kn-ai (local fastembed default); VECTOR stays a core storage type. Prod Postgres needs pgvector.")

# =================================================================== mcp
row("mcp.transport", "MCP server endpoints and sessions", "port", "complete",
    L(["endpoint:mcp:*"], MA("ping"), MU("ping"), JOB("mcp:PatSessionStore.evictIdle"), SR("mcp-server")),
    C("ci/mcp-smoke.sh"),
    notes="Today's URLs `/{tenantSlug}/mcp/{profile}` are a black-box contract; PAT auth, stateless.")
row("mcp.admin-schema-tools", "MCP admin tools: collections, fields, picklists, rules, constraints", "change", "complete",
    MA("add_field", "update_field", "remove_field", "create_collection", "update_collection", "delete_collection",
       "apply_collection", "list_collections", "get_collection_schema", "create_picklist", "delete_picklist",
       "get_picklist", "list_picklists", "add_picklist_value", "update_picklist_value", "deactivate_picklist_value",
       "apply_picklist", "apply_field_picklist", "create_validation_rule", "update_validation_rule",
       "delete_validation_rule", "list_validation_rules", "create_unique_constraint", "delete_unique_constraint",
       "list_unique_constraints"),
    C("ci/mcp-smoke.sh", "ci/mcp-replay.sh", "ci/mcp-replay-compare.sh"),
    ["docs/authoring/mcp-admin-coverage.md"],
    why=MCPGEN)
row("mcp.admin-ui-tools", "MCP admin tools: layouts, list views, menus, pages, dashboards", "change", "complete",
    MA("apply_layout", "create_layout", "update_layout", "delete_layout", "apply_listview", "create_listview",
       "update_listview", "delete_listview", "list_listviews", "apply_menu", "apply_page", "apply_dashboard",
       "validate_dashboard", "dashboard_data"),
    C("ci/mcp-replay.sh"),
    why=MCPGEN,
    notes="`create_layout` is deprecated and delegates to `apply_layout`; keep only as an alias.")
row("mcp.admin-flow-tools", "MCP admin tools: flows", "change", "complete",
    MA("create_flow", "update_flow", "delete_flow", "list_flows"),
    why=MCPGEN)
row("mcp.admin-package-tools", "MCP admin tools: metadata export / diff / apply, seed records", "port", "complete",
    MA("export_metadata", "diff_metadata", "apply_metadata", "seed_records"),
    C("ci/mcp-replay.sh"),
    notes="Meta operations stay hand-written in kn-mcp (ROADMAP).")
row("mcp.admin-api-spec-tools", "MCP admin tools: API spec import and materialize", "change", "partial",
    MA("import_api_spec", "materialize_api_collection"),
    why=MCPGEN)
row("mcp.user-record-tools", "MCP user tools: records and schema", "change", "complete",
    MU("create_record", "update_record", "delete_record", "get_record", "query_collection", "bulk_apply",
       "list_collections", "get_collection_schema", "describe_api"),
    C("ci/mcp-smoke.sh"),
    why=MCPGEN)
row("mcp.user-automation-tools", "MCP user tools: flows, approvals, notifications", "change", "complete",
    MU("execute_flow", "get_flow_run", "submit_for_approval", "list_approvals", "list_notifications",
       "mark_notification_read"),
    why=MCPGEN + "; exposed flows and module actions (`actions[].mcp: true`) appear automatically")
row("mcp.user-search-tools", "MCP user tools: full-text and semantic search", "change", "complete",
    MU("search", "semantic_search"),
    why=MCPGEN)
row("mcp.resources", "MCP resources: authoring docs, collections, OpenAPI", "port", "complete",
    ["mcp-resource:*", "mcp-resource-template:*"],
    notes="8 `kelta://docs/<topic>` docs per toolset + collections + openapi.json.")

# =================================================================== observability
row("observability.request-log", "Request log and request detail", "port", "complete",
    L(W("GET /api/admin/observability/request-logs", "GET /api/admin/observability/request-logs/{traceId}"),
      UR("/monitoring/requests", "/monitoring/requests/:traceId"), SR("observability")),
    E("admin/monitoring/request-log.spec.ts", "admin/monitoring/request-log-detail.spec.ts"))
row("observability.log-viewer", "Log viewer", "port", "complete",
    L(W("GET /api/admin/observability/logs"), UR("/monitoring/logs")),
    E("admin/monitoring/log-viewer.spec.ts"))
row("observability.user-activity", "User activity view", "port", "complete",
    L(W("GET /api/admin/observability/audit"), UR("/monitoring/activity")),
    E("admin/monitoring/user-activity.spec.ts"))
row("observability.metrics-api", "Metrics API", "port", "complete",
    L(W("GET /api/metrics/endpoints", "GET /api/metrics/errors", "GET /api/metrics/latency", "GET /api/metrics/query",
        "GET /api/metrics/summary"), RT("metrics")),
    E("admin/monitoring/metrics.spec.ts"))
row("observability.overview", "Monitoring overview", "port", "complete",
    UR("/monitoring", "/monitoring [index]", "/monitoring/overview"),
    E("admin/monitoring/monitoring-overview.spec.ts"))
row("observability.endpoint-performance", "Endpoint performance dashboard", "port", "complete",
    UR("/monitoring/performance"),
    E("admin/monitoring/endpoint-performance.spec.ts"))
row("observability.error-dashboard", "Error dashboard", "port", "complete",
    UR("/monitoring/errors"),
    E("admin/monitoring/error-dashboard.spec.ts"))
row("observability.settings", "Observability settings", "change", "complete",
    L(W("GET /api/admin/observability-settings", "PUT /api/admin/observability-settings"), T("observability_settings"),
      UR("/monitoring/settings")),
    E("admin/monitoring/observability-settings.spec.ts"),
    why="`observability_settings` table → module settings (setting-definitions owned by kn-observability)")
row("observability.tenant-otlp-export", "Per-tenant OTLP trace export", "port", "complete",
    L(W("GET /api/admin/observability/otlp-target", "PUT /api/admin/observability/otlp-target",
        "DELETE /api/admin/observability/otlp-target"), T("tenant_otlp_target")))
row("observability.browser-traces", "Browser trace ingest proxy", "port", "complete",
    RT("otel-traces"))
row("observability.legacy-redirects", "Legacy monitoring URL redirects", "port", "complete",
    UR("/endpoint-performance", "/errors", "/logs", "/metrics", "/observability-settings", "/request-log",
       "/request-log/:traceId", "/user-activity"),
    notes="Seed as `ui-routes` rows of kind redirect so old links keep working (black-box rule 2).")
row("observability.platform-telemetry", "Platform telemetry (traces, metrics, tenant-tagged spans)", "change", "complete",
    why="OTel Java agent/Micrometer → `tracing` + OTLP for traces, logs and metrics in every Rust service",
    notes="untestable: internal telemetry; verified through the ops dashboards (Grafana/Tempo/Mimir), not black-box.")

# =================================================================== webhooks
row("webhooks.outbound", "Outbound webhooks (endpoints portal, delivery)", "change", "complete",
    L(W("GET /api/svix/portal"), RT("svix"), UR("/webhooks")),
    E("admin/integrations/webhooks.spec.ts"),
    why="Svix replaced by native Standard Webhooks signatures with JetStream retries + dead letter; endpoint + delivery-log portal as views",
    notes="finding: the e2e Add-Endpoint test calls `test.skip(true, …)` when Svix is not configured, so endpoint creation is not exercised on a stack without Svix.")

# =================================================================== billing
BILLING_WHY = "JAR runtime module → Rust `kn-billing` on protocol v2 (Phase 4, Gate 0 module); UI as declarative views"
row("billing.plans-checkout", "Billing plans, checkout and customer portal", "change", "partial",
    L(FH("billing:list-plans", "billing:me", "billing:create-checkout-session", "billing:create-portal-session"),
      ["module:kelta-billing"], SR("portal-billing")),
    docs=D("consumer-alerting/1-portal-billing.md"),
    why=BILLING_WHY,
    notes="finding: zero e2e coverage of billing (ROADMAP gap list); acceptance needs stripe-mock. Security — not auto-merged.")
row("billing.entitlements-passes", "Entitlements and passes", "change", "partial",
    FH("billing:resolve-entitlements", "billing:expire-passes"),
    why=BILLING_WHY + "; entitlements served through the `entitlements` service port",
    notes="finding: module entitlements are uncached and the billing quota hook skips `appliesTo=PORTAL` rules.")
row("billing.stripe-webhook", "Stripe webhook processing", "change", "partial",
    FH("billing:stripe-webhook"),
    why=BILLING_WHY)
row("billing.legacy-tables", "Compiled-in billing tables", "drop", "complete",
    ["table:billing_*"],
    why="dropped by migrations V207/V209 when compiled-in billing was removed (2026-10-11); the billing module owns its own collections")

# =================================================================== telehealth
row("telehealth.chat", "Chat conversations, messages, queues (staff console + portal)", "port", "partial",
    L(SC("chat-conversations", "chat-messages", "chat-participants", "chat-queues"),
      T("chat_conversation", "chat_message", "chat_participant", "chat_queue"),
      W("GET /api/chat/conversations", "POST /api/chat/conversations", "GET /api/chat/conversations/{id}",
        "GET /api/chat/conversations/{id}/messages", "POST /api/chat/conversations/{id}/messages",
        "POST /api/chat/conversations/{id}/assign", "POST /api/chat/conversations/{id}/close",
        "POST /api/chat/conversations/{id}/read-receipt", "GET /internal/chat/conversations/{conversationId}/members"),
      RT("chat"), NS("kelta.chat.message", "kelta.chat.conversation"), ST("KELTA_CHAT"), UR("/app/chat"),
      SR("telehealth-chat")),
    L(E("end-user/chat-console.spec.ts"), H("ChatBackendScenarioTest")),
    D("telehealth/2-chat-backend.md", "telehealth/3-chat-ui.md"),
    notes="Module collections adopt the existing chat tables at cutover. NATS/WS events carry ids only, never the body.")
row("telehealth.scheduling", "Appointment scheduling and visit links", "port", "partial",
    L(SC("telehealth-appointments"), T("telehealth_appointment"),
      W("GET /api/telehealth/appointments", "POST /api/telehealth/appointments",
        "POST /api/telehealth/appointments/{id}/cancel", "POST /api/telehealth/appointments/{id}/complete",
        "GET /api/telehealth/slots", "GET /api/telehealth/providers"),
      RT("telehealth"), UR("/app/appointments"), SR("telehealth-scheduling")),
    L(E("end-user/scheduling.spec.ts"), H("TelehealthSchedulingScenarioTest")),
    D("telehealth/4-scheduling.md"))
row("telehealth.provider-availability", "Provider availability rules (self-service)", "port", "partial",
    L(SC("telehealth-availability"), T("telehealth_availability"),
      W("GET /api/telehealth/availability/me", "PUT /api/telehealth/availability/me"), UR("/app/provider-availability")),
    E("end-user/provider-availability.spec.ts"))
row("telehealth.reminders", "Appointment reminder sweep", "change", "partial",
    JOB("worker:AppointmentReminderSweep.sweep"),
    why=JOBTYPE,
    notes="finding: reminder offset is not configurable per tenant.")
row("telehealth.video", "Video visits (LiveKit tokens, webhooks, consent, visit page)", "port", "partial",
    L(SC("video-sessions"), T("video_session", "livekit_webhook_event"),
      W("POST /api/telehealth/appointments/{id}/video-token", "POST /api/telehealth/conversations/{id}/video-token",
        "POST /api/telehealth/sessions/{id}/consent", "POST /api/telehealth/webhooks/livekit",
        "GET /api/telehealth/visits/{token}"),
      NS("kelta.video.session"), ST("KELTA_VIDEO_SESSION"), UR("/app/visits/:appointmentId"),
      ["sdk-export:@kelta/components/video:*"], SR("telehealth-video")),
    docs=D("telehealth/5-video-backend.md", "telehealth/6-video-ui.md"),
    notes="TURN-TLS is the patient-network release gate; recording egress not started. Acceptance needs LiveKit dev.")
row("telehealth.archival", "Encounter archival, legal hold and retention purge", "change", "partial",
    L(SC("telehealth-archives"), T("telehealth_archive"),
      W("GET /api/telehealth/archives", "POST /api/telehealth/archives", "GET /api/telehealth/archives/{id}",
        "POST /api/telehealth/archives/{id}/legal-hold", "GET /api/telehealth/retention-settings",
        "PUT /api/telehealth/retention-settings"),
      JOB("worker:AutoArchiveSweep.sweep", "worker:RetentionPurgeSweep.sweep"), UR("/telehealth-settings"),
      SR("telehealth-archival-retention")),
    docs=D("telehealth/7-archival-retention.md"),
    why="auto-archive + purge sweeps → job-type rows; retention becomes the generic retention + legal-hold policy (ROADMAP P3 foundational enhancement)",
    notes="Purge is dry-run by default and destructive when armed; arm only after backup sign-off.")

# =================================================================== alerting
row("alerting.watch-model", "Watch targets, watches and alert dedupe model", "port", "complete",
    L(SC("watch-targets", "watches"), T("watch_target", "watch", "alert", "alert_delivery", "availability_state"),
      SR("availability-watch-target-model")),
    H("WatchModelScenarioTest"),
    D("consumer-alerting/3-watch-model.md"))
row("alerting.member-watches", "Member watch API (self-scoped)", "port", "partial",
    L(W("GET /api/watches", "POST /api/watches", "GET /api/watches/{id}", "PATCH /api/watches/{id}",
        "DELETE /api/watches/{id}", "GET /api/watches/{id}/alerts"), RT("watches"),
      SR("availability-alerting-member-surface")),
    docs=D("consumer-alerting/5-portal-member-surface.md"),
    notes="Foreign id → 404. Security — not auto-merged.")
row("alerting.availability-matcher", "Availability matcher and alert fanout", "change", "partial",
    L(NS("kelta.availability.event", "kelta.availability.matched"), ST("KELTA_AVAILABILITY"),
      SR("availability-alerting-matcher-fanout")),
    docs=D("consumer-alerting/4-availability-matcher.md", "consumer-alerting/10-sms-channel.md"),
    why="queue-group consumer in the worker → module `ingest[]` subject (protocol v2); the legacy `kelta.availability.event.*` subject stays mapped for external pollers; dispatch goes through `notify.send`",
    notes="finding: per-target fanout is unbounded past ~10k watches; a tenant without the billing module gets push/email ungated and SMS never sent.")
row("alerting.alert-latency", "Alert latency metric", "port", "partial",
    L(W("GET /api/alerts/latency"), RT("alerts")))
row("alerting.synthetic-events", "Synthetic availability event injector (admin)", "port", "partial",
    W("POST /api/admin/availability/synthetic-events"))
row("alerting.wins", "Win tracking and live ticker", "port", "partial",
    L(SC("wins"), T("win"), W("GET /api/wins", "POST /api/wins", "GET /api/wins/recent", "GET /api/wins/stats",
                              "GET /api/wins/{id}"), RT("wins"), SR("win-tracking-ticker")),
    H("WinScenarioTest"),
    D("consumer-alerting/9-win-tracking.md"))
row("alerting.seo-pages", "SEO page generation", "change", "partial",
    L(SC("seo-pages"), T("seo_page"), JOB("worker:SeoPageGenerationService.generate"), SR("seo-page-generation")),
    H("SeoPageScenarioTest"),
    D("consumer-alerting/11-seo-page-generation.md"),
    why=JOBTYPE)

# =================================================================== support
row("support.mailbox-admin", "Support mailboxes: admin, access grants, secret rotation", "port", "partial",
    L(SC("mailboxes", "mailbox-access"), T("mailbox", "mailbox_access"),
      W("GET /api/support/mailboxes", "POST /api/support/mailboxes", "GET /api/support/mailboxes/{id}",
        "PATCH /api/support/mailboxes/{id}", "DELETE /api/support/mailboxes/{id}",
        "GET /api/support/mailboxes/{id}/access", "POST /api/support/mailboxes/{id}/access",
        "DELETE /api/support/mailboxes/{id}/access/{accessId}", "POST /api/support/mailboxes/{id}/rotate-secret"),
      RT("support"), UR("/mailboxes"), SR("support-mailbox")),
    [HT("SupportMailboxScenarioTest", "mailboxRoundTrip")],
    [".claude/docs/specs/support-mailbox/README.md"])
row("support.inbound-ingest", "Inbound mail ingest (SES / HMAC webhook, sanitizer)", "port", "partial",
    L(W("POST /api/webhooks/mail/{mailboxKey}"), SC("mailbox-inbound-events"), T("mailbox_inbound_event")),
    [HT("SupportMailboxScenarioTest", "inboundWebhookRefusesUnknownAndUnsigned")],
    notes="finding: no AV scanning of inbound attachments.")
row("support.console", "Support console: threads, replies, assignment", "port", "partial",
    L(SC("mailbox-threads", "mailbox-messages", "mailbox-attachments"),
      T("mailbox_thread", "mailbox_message", "mailbox_attachment", "mailbox_thread_read"),
      W("GET /api/support/threads", "GET /api/support/threads/summary", "GET /api/support/threads/{threadId}",
        "POST /api/support/threads/{threadId}/assign", "POST /api/support/threads/{threadId}/claim",
        "POST /api/support/threads/{threadId}/reply", "POST /api/support/threads/{threadId}/status",
        "GET /api/support/my-mailboxes", "GET /api/support/messages/{messageId}/attachments/{attachmentId}"),
      UR("/app/mailbox")),
    [HT("SupportMailboxScenarioTest", "mailboxRoundTrip")],
    notes="Human replies carry a VERP token; HTML rendered sandboxed.")
row("support.sla-escalation", "SLA escalation sweep and escalation contacts", "change", "partial",
    L(T("mailbox_escalation", "mailbox_escalation_contact", "mailbox_escalation_delivery"),
      W("GET /api/support/mailboxes/{id}/escalation-contacts", "POST /api/support/mailboxes/{id}/escalation-contacts",
        "DELETE /api/support/mailboxes/{id}/escalation-contacts/{contactId}"),
      JOB("worker:MailboxSlaSweep.sweep")),
    why=JOBTYPE)
row("support.auto-reply", "Reply templates and auto-reply policy", "change", "partial",
    L(SC("mailbox-templates"), T("mailbox_template", "mailbox_auto_reply_decision"),
      W("GET /api/support/mailboxes/{id}/auto-reply-report"), JOB("worker:SupportAutoReplySweep.sweep")),
    why=JOBTYPE + "; shadow mode is a setting",
    notes="Shadow mode on by default; live auto-send needs shadow-mode=false and per-mailbox autoReplyEnabled. finding: no template-authoring UI.")

# =================================================================== campaigns
row("campaigns.campaigns", "Mass-email campaigns: create, schedule, send, stats", "change", "complete",
    L(SC("campaigns", "campaign-recipients"), T("email_campaign", "email_campaign_recipient"),
      W("GET /api/admin/campaigns", "POST /api/admin/campaigns", "GET /api/admin/campaigns/{id}",
        "PATCH /api/admin/campaigns/{id}", "DELETE /api/admin/campaigns/{id}", "GET /api/admin/campaigns/{id}/recipients",
        "GET /api/admin/campaigns/{id}/stats", "POST /api/admin/campaigns/{id}/cancel",
        "POST /api/admin/campaigns/{id}/schedule", "POST /api/admin/campaigns/{id}/send",
        "POST /api/admin/campaigns/{id}/test"),
      JOB("worker:CampaignPollerConfig.pollAndRun"), UR("/campaigns"), SR("mass-email-campaigns")),
    L(E("admin/automation/campaigns.spec.ts"), H("CampaignCreateScenarioTest")),
    why="campaign poller → SKIP LOCKED job queue; sends go through `notify.send` with throttle + governor (`campaignEmailsPerDay`)",
    notes="Security — not auto-merged.")
row("campaigns.tracking", "Campaign open/click tracking and unsubscribe", "port", "complete",
    L(W("GET /api/track/click", "GET /api/track/open", "GET /api/track/unsubscribe", "POST /api/track/unsubscribe"),
      RT("track")),
    notes="Public HMAC-signed links; URLs are a black-box contract (links in sent mail).")
row("campaigns.suppressions", "Campaign suppression list admin", "port", "complete",
    W("GET /api/admin/campaigns/suppressions", "POST /api/admin/campaigns/suppressions",
      "DELETE /api/admin/campaigns/suppressions"))

# =================================================================== analytics
row("analytics.reports", "Reports: define, run, export (CSV/PDF)", "port", "partial",
    L(SC("reports", "report-folders"), T("report", "report_folder"),
      W("POST /api/reports/{reportId}/execute", "GET /api/reports/{reportId}/export"), RT("reports"),
      UR("/reports", "/app/reports/:id"), SR("reports-dashboards")),
    L(E("admin/reports/reports.spec.ts"), H("AnalyticsAuthzScenarioTest")),
    notes="finding: report `accessLevel` / folder sharing is not enforced; `/reports` has no setup-hub entry.")
row("analytics.dashboards", "Dashboards: widgets, data API, tree apply, viewer", "port", "partial",
    L(SC("dashboards", "dashboard-components"), T("dashboard", "dashboard_component"),
      W("GET /api/dashboards/{name}/tree", "PUT /api/dashboards/{name}/tree",
        "POST /api/dashboards/{dashboardId}/data", "POST /api/dashboards/{dashboardId}/components/{componentId}/data",
        "POST /api/dashboards/{dashboardId}/validate"),
      RT("dashboards"), UR("/dashboards", "/app/dashboards/:id"), ["ui-registry:dashboard-widget-types:*"]),
    L(E("admin/reports/dashboards.spec.ts"),
      [ET("agent-authoring.spec.ts", "agent authoring benchmark › dashboard renders all 6 widgets with data and no error state")],
      [HT("SystemCollectionTenantScopingScenarioTest", "systemCollectionReadsAreScopedToTheCallingTenant")]),
    ["docs/authoring/dashboards.md"],
    notes="finding: no native dashboard authoring UI (author via tree API / MCP / CLI); `/dashboards` has no setup-hub entry.")
row("analytics.analytics-hub", "Analytics hub (admin) and end-user analytics viewer", "port", "partial",
    UR("/analytics", "/app/analytics"),
    E("admin/reports/analytics.spec.ts", "end-user/analytics-viewer.spec.ts"),
    D("app-surfacing/1-analytics-authz.md", "app-surfacing/3-analytics-viewer.md"))
row("analytics.superset", "Embedded analytics (Superset)", "change", "complete",
    L(W("GET /api/superset/dashboards", "GET /api/superset/datasets", "POST /api/superset/datasets/sync",
        "POST /api/superset/guest-token"), RT("superset"), SR("embedded-analytics-superset")),
    why="Superset embed becomes an optional provider of kn-analytics instead of a built-in integration")
row("analytics.capture", "Analytics event capture and retention", "change", "partial",
    L(SC("analytics-events"), T("analytics_event"), W("POST /api/analytics/events"), RT("analytics"),
      JOB("worker:AnalyticsRetentionSweep.sweep"), SR("analytics-capture")),
    H("AnalyticsCaptureScenarioTest"),
    D("consumer-alerting/8-analytics-capture.md"),
    why=JOBTYPE,
    notes="Retention sweep is dry-run by default. Missing: rollups, anonymous ingest, member_id erasure.")

# =================================================================== documents
row("documents.pdf-rendering", "PDF rendering (report PDF export)", "change", "complete",
    why="the PDF writer behind report export → Typst document templates as metadata in kn-documents (`GENERATE_DOCUMENT` flow tool, \"Generate PDF\" record action)",
    notes="finding: no test asserts PDF output today.")

# =================================================================== scim
row("scim.users", "SCIM 2.0 Users", "port", "complete",
    L(W("GET /scim/v2/Users", "POST /scim/v2/Users", "GET /scim/v2/Users/{id}", "PUT /scim/v2/Users/{id}",
        "PATCH /scim/v2/Users/{id}", "DELETE /scim/v2/Users/{id}"), RT("scim"), SR("scim-2-0-provisioning")),
    notes="finding: zero e2e coverage of SCIM (ROADMAP gap list).")
row("scim.groups", "SCIM 2.0 Groups", "port", "complete",
    W("GET /scim/v2/Groups", "POST /scim/v2/Groups", "GET /scim/v2/Groups/{id}", "PUT /scim/v2/Groups/{id}",
      "PATCH /scim/v2/Groups/{id}", "DELETE /scim/v2/Groups/{id}"))
row("scim.discovery", "SCIM discovery and client tokens", "port", "complete",
    L(W("GET /scim/v2/ResourceTypes", "GET /scim/v2/Schemas", "GET /scim/v2/ServiceProviderConfig"), T("scim_client")),
    notes="finding: no self-service SCIM client-token API — `scim_client` rows are only read, so provisioning a SCIM client needs direct SQL.")

# =================================================================== environments
row("environments.sandboxes", "Sandbox environments: create, clone, refresh, archive", "port", "partial",
    L(W("GET /api/environments", "POST /api/environments", "GET /api/environments/{envId}",
        "PATCH /api/environments/{envId}", "DELETE /api/environments/{envId}", "POST /api/environments/{envId}/archive",
        "POST /api/environments/{envId}/refresh"),
      T("environment"), RT("environments"), UR("/environments"), SR("sandbox-environments-promotion")),
    H("SandboxAdminLoginScenarioTest", "SandboxEmptyCreateScenarioTest"),
    notes="finding: zero e2e coverage of sandboxes (ROADMAP gap list). Security — not auto-merged.")
row("environments.snapshots-diff", "Environment snapshots, diff and test", "port", "partial",
    W("GET /api/environments/{envId}/snapshots", "POST /api/environments/{envId}/snapshots",
      "GET /api/environments/{envId}/diff", "POST /api/environments/{envId}/test"))
row("environments.promotions", "Four-eyes metadata promotion", "port", "partial",
    L(W("GET /api/promotions", "POST /api/promotions", "GET /api/promotions/preview", "GET /api/promotions/{promotionId}",
        "GET /api/promotions/{promotionId}/items", "POST /api/promotions/{promotionId}/approve",
        "POST /api/promotions/{promotionId}/execute", "POST /api/promotions/{promotionId}/rollback"),
      RT("promotions"), T("environment_promotion", "promotion_item")),
    H("SandboxPromotionScenarioTest"),
    notes="finding: deletions are not propagated; scripts, record types and layout rules are outside package coverage.")

# =================================================================== dataops
row("dataops.bulk-jobs", "Bulk data jobs (insert, update, upsert, delete)", "change", "complete",
    L(SC("bulk-jobs", "bulk-job-results"), T("bulk_job", "bulk_job_result"),
      W("GET /api/bulk-jobs", "POST /api/bulk-jobs", "POST /api/bulk-jobs/upload", "GET /api/bulk-jobs/{id}",
        "POST /api/bulk-jobs/{id}/abort", "GET /api/bulk-jobs/{id}/results", "GET /api/bulk-jobs/{id}/results/download"),
      RT("bulk-jobs"), JOB("worker:BulkJobProcessorConfig.pollAndProcess"), UR("/bulk-jobs"),
      SR("bulk-data-operations")),
    E("admin/bulk-ops/bulk-jobs.spec.ts"),
    why="`SKIP LOCKED` poller → the shared job queue in core-outbox (one queue for jobs, bulk work and flow steps)",
    notes="Writes gated on MANAGE_DATA bypass per-record Cerbos and write-FLS.")
row("dataops.csv-import", "CSV import into a collection", "port", "complete",
    W("POST /api/collections/{collectionName}/import/csv"))
row("dataops.data-export", "Data export (CSV / JSON)", "port", "complete",
    L(W("GET /api/data-exports", "POST /api/data-exports", "GET /api/data-exports/{id}",
        "GET /api/data-exports/{id}/download", "POST /api/data-exports/{id}/cancel"),
      T("data_export"), RT("data-exports"), NS("kelta.data.export.completed"), SR("data-export")),
    notes="finding: zero e2e coverage of data export (ROADMAP gap list); `kelta.data.export.completed` has no in-repo subscriber.")
row("dataops.dedup-merge", "Duplicate detection and record merge", "port", "complete",
    L(W("POST /api/collections/{collectionName}/duplicates", "POST /api/collections/{collectionName}/merge"),
      UR("/dedup"), SR("duplicate-detection-merge")),
    L(E("admin/dedup/deduplication.spec.ts"), H("RecordMergeScenarioTest")),
    notes="Security — not auto-merged. Merge skips write-FLS.")
row("dataops.mass-edit", "Mass edit from lists", "port", "complete",
    docs=D("app-data-entry/4-mass-edit.md"),
    notes="UI over bulk jobs; no owned endpoint.")

# =================================================================== external-data
row("external-data.api-specs", "API spec library (import, validate, browse operations)", "port", "partial",
    L(SC("api-specs", "api-operations"), T("api_spec", "api_operation"),
      W("POST /api/api-specs/import", "POST /api/api-specs/validate", "GET /api/api-specs/library",
        "GET /api/api-specs/{id}/details", "GET /api/api-specs/{id}/operations", "GET /api/api-specs/{id}/raw",
        "GET /api/api-specs/{specId}/operations/{opId}", "DELETE /api/api-specs/{id}", "GET /api/api-operations/search"),
      UR("/api-specs", "/api-specs/:specId")))
row("external-data.materialize", "Materialize collections from OpenAPI operations", "port", "partial",
    W("POST /api/api-specs/{specId}/operations/{opId}/materialize"),
    H("ExternalCollectionMaterializeScenarioTest"))
row("external-data.call-api", "Call-API flow action (idempotent)", "port", "partial",
    L(FH("CALL_API"), T("api_call_idempotency")),
    notes="`api_call_idempotency` backs JdbcIdempotencyStore for CALL_API; API operations become `flow-tools` entries in Kelta Next.")
row("external-data.storage-adapters", "External REST / JDBC storage adapters", "change", "partial",
    SR("external-entity-storage"),
    [HT("ExternalCollectionMaterializeScenarioTest", "materializesExternalCollection")],
    why="`DispatchingStorageAdapter` → module `storageAdapters[]` served by kn-external-data over protocol v2")

# =================================================================== shell
row("shell.routing", "SPA routing shell (tenant mounts, custom-domain mount, not-found)", "change", "complete",
    ["ui-route:*", "ui-route:/", "ui-route:/* [mount]", "ui-route:/:tenantSlug", "ui-route:/:tenantSlug/* [mount]",
     "ui-route:/:tenantSlug/*"],
    [ET("journeys/permission-enforcement.spec.ts", "Permission Enforcement Journey › handles non-existent collection gracefully")],
    why="all routes hardcoded in `App.tsx` → runtime router fed by `ui-routes` (seeded with today's paths) via `GET /api/ui/manifest`, live-updated on route change",
    notes="Today has no portal-specific routes; portal users share `/app`.")
row("shell.login-pages", "SPA login, OIDC callback, unauthorized, workspace switcher", "port", "complete",
    UR("/login", "/auth/callback", "/unauthorized"),
    E("auth/login.spec.ts", "auth/unauthorized.spec.ts", "auth/workspaces.spec.ts"),
    notes="OIDC + PKCE with per-tenant tokens and cross-tab refresh (AuthContext). Never call an authenticated API during bootstrap — a 401 there loops login on every tenant.")
row("shell.setup-hub", "Setup hub", "change", "complete",
    L(UR("/setup"), ["ui-setup-entry:*"]),
    E("admin/setup/setup-home.spec.ts"),
    why="hardcoded `CATEGORIES` → setup hub + command palette generated from `ui-routes` (area setup) + `ui-setup-categories`",
    notes="finding: 8 setup routes have no hub entry (ai-settings, dashboards, email-settings, map-settings, reports, system-health, tenant-dashboard, setup itself).")
row("shell.end-user-shell", "End-user app shell: home, nav, header, overlays", "change", "complete",
    L(UR("/app", "/app [index]", "/app/home"), ["ui-registry:shell-overlays:*", "ui-registry:header-items:*"]),
    E("end-user/home.spec.ts", "end-user/navigation.spec.ts"),
    why="telehealth, mailbox, AI chat and approval/chat counts are wired into the shell today → `ui-shell-items` + slot assignments; the shell holds no feature pages")
row("shell.record-pages", "End-user record pages (list, detail, form)", "port", "complete",
    L(UR("/app/o/:collection", "/app/o/:collection/:id", "/app/o/:collection/:id/edit", "/app/o/:collection/new"),
      ["ui-registry:record-rail-blocks:*"], SR("unified-record-experience")),
    E("end-user/record-list.spec.ts", "end-user/record-crud.spec.ts", "end-user/record-section-nav.spec.ts",
      "end-user/object-detail-visual.spec.ts", "journeys/record-parity.spec.ts"),
    D("unified-record/README.md", "unified-record/1-field-control-registry.md", "unified-record/2-record-shell.md",
      "unified-record/3-record-data-grid.md", "unified-record/4-related-list-panel.md", "unified-record/8-admin-convergence.md"),
    notes="Admin and end-user pages are thin wrappers over RecordShell / RecordForm / RecordList; in Kelta Next these are catalog blocks.")
row("shell.resource-browser", "Admin resource browser (records in setup)", "port", "complete",
    L(UR("/resources", "/resources/:collection", "/resources/:collection/:id", "/resources/:collection/:id/edit",
         "/resources/:collection/new"), SR("admin-record-list-resource-browser")),
    E("admin/building/resource-browser.spec.ts", "admin/building/resource-browser-crud.spec.ts"))
row("shell.list-view-modes", "List modes: kanban, calendar, gallery, grouping, column chooser", "port", "complete",
    tests=[ET("journeys/record-parity.spec.ts", "* › the view switcher shows the records as a board"),
           ET("journeys/record-parity.spec.ts", "* › the filter builder ANDs its conditions and keeps them in the URL")],
    docs=D("app-data-entry/README.md", "app-data-entry/2-list-power.md", "app-data-entry/3-grouping.md",
           "app-data-entry/5-kanban.md", "app-data-entry/6-calendar.md", "app-data-entry/7-gallery.md"),
    phase=2,
    notes="Filter builder is AND-only.")
row("shell.activity-timeline", "Record activity timeline", "port", "complete",
    SR("activity-timeline"),
    phase=2,
    notes="Merges record create/update, approvals, sharing, notes, attachments, flow runs and emails.")
row("shell.offline-sync", "Offline data sync (IndexedDB replica + outbox)", "port", "partial",
    SR("offline-data-sync"),
    docs=D("app-intelligence/README.md", "app-intelligence/1-offline-outbox.md"),
    phase=2,
    notes="finding: no Playwright offline e2e; offline list reads are best-effort.")
row("shell.pwa-native", "PWA and native (Capacitor) shell", "port", "partial",
    SR("pwa-native-shell"),
    phase=2,
    notes="untestable: on-device native push is toolchain-bound and not in CI; installability can be smoke-tested.")
row("shell.i18n-bundles", "UI translation bundles (6 locales, RTL)", "change", "complete",
    ["i18n:*"],
    phase=2,
    why="6 JSON bundles shipped with code → base bundles seeded as data + tenant overlay; metadata labels translatable",
    notes="finding: non-English bundles miss 620–937 of the 1587 English keys (ar misses 937); zero e2e coverage of i18n.")
row("shell.system-health-page", "System health page", "drop", "stub",
    UR("/system-health"),
    why="DashboardPage fetches `/api/admin/dashboard`, which no service maps (no endpoint, no gateway route) — a UI-only stub; monitoring pages cover it",
    notes="finding: `/system-health` renders against a missing backend.")
row("shell.tenant-dashboard-page", "Tenant dashboard page", "drop", "stub",
    UR("/tenant-dashboard"),
    why="TenantDashboardPage fetches `/api/tenant-dashboard`, which no service maps — a UI-only stub; usage vs limits lives on the governor-limits page",
    notes="finding: `/tenant-dashboard` renders against a missing backend.")

# =================================================================== cli
CS = "admin/cli-smoke.spec.ts"
row("cli.auth-profiles", "CLI auth and profiles", "port", "complete",
    CLI("auth login", "auth logout", "auth status", "profile list", "profile remove", "profile rename", "profile show",
        "profile use"),
    [ET(CS, "kelta CLI smoke › missing auth fails with the machine-readable error contract and exit 3")],
    D("kelta-cli/1-foundation.md", "kelta-cli/2-browser-login.md"),
    notes="Browser login → PAT via a loopback PKCE client registered in kelta-auth.")
row("cli.schema-commands", "CLI schema commands: collections, fields, picklists, constraints, validation rules", "port", "complete",
    CLI("collections create", "collections delete", "collections describe", "collections list", "collections update",
        "fields add", "fields list", "fields remove", "fields update", "picklists create", "picklists delete",
        "picklists get", "picklists list", "picklists value-add", "picklists value-deactivate", "picklists value-update",
        "constraints create", "constraints delete", "constraints list", "validation-rules create",
        "validation-rules delete", "validation-rules list", "validation-rules update"),
    [ET(CS, "kelta CLI smoke › admin round-trip: collection → field → validation rule → rejected record → delete"),
     ET(CS, "kelta CLI smoke › collections list returns flattened JSON rows")],
    D("kelta-cli/3-admin-surface.md"))
row("cli.ui-commands", "CLI UI metadata commands: layouts, list views, menus, pages, dashboards, reports", "port", "complete",
    CLI("layouts apply", "layouts create", "layouts delete", "layouts get", "layouts list", "layouts update",
        "list-views apply", "list-views create", "list-views delete", "list-views get", "list-views list",
        "list-views update", "menus apply", "menus create", "menus delete", "menus get", "menus list", "menus update",
        "pages apply", "pages create", "pages delete", "pages get", "pages list", "pages publish", "pages update",
        "dashboards apply", "dashboards create", "dashboards data", "dashboards delete", "dashboards get",
        "dashboards list", "dashboards update", "dashboards validate", "reports get", "reports list"),
    L([ET(CS, "kelta CLI smoke › dashboards list and get --components sort widgets by row/column"),
       ET(CS, "kelta CLI smoke › list-views get retrieves a saved list view by id"),
       ET(CS, "kelta CLI smoke › menus get --tree nests items under their group"),
       ET(CS, "kelta CLI smoke › pages apply applied twice reports created then unchanged"),
       ET(CS, "kelta CLI smoke › pages list and get return UI pages"),
       ET(CS, "kelta CLI smoke › reports list and get return report definitions")],
      E("agent-authoring.spec.ts")),
    notes="agent-authoring.spec.ts benchmarks a full tenant UI build in ≤20 HTTP requests with zero 5xx.")
row("cli.flow-commands", "CLI flow commands", "port", "complete",
    CLI("flows cancel", "flows create", "flows delete", "flows describe", "flows execute", "flows list", "flows publish",
        "flows retry", "flows run", "flows runs", "flows update", "flows versions", "flows webhook-url"),
    notes="finding: no CLI smoke test covers the 13 flow commands.")
row("cli.record-commands", "CLI record commands", "port", "complete",
    CLI("records bulk", "records create", "records delete", "records get", "records list", "records search",
        "records semantic-search", "records update"),
    [ET(CS, "kelta CLI smoke › records list works against a system collection with pagination"),
     ET(CS, "kelta CLI smoke › --raw returns the JSON:API envelope"),
     ET(CS, "kelta CLI smoke › destructive command without --yes is refused off-TTY with exit 2")])
row("cli.admin-commands", "CLI admin commands: users, tokens, limits, tenants, audit, notifications", "port", "complete",
    CLI("users get", "users invite", "users list", "users logins", "users portal-invite", "users reset-password",
        "users token-create", "token create", "token list", "token revoke", "limits get", "limits set",
        "limits set-tier", "tenants bootstrap-token", "audit logins", "audit security", "audit setup",
        "notifications list"),
    notes="finding: no CLI smoke test covers users/token/limits/tenants/audit commands.")
row("cli.metadata-commands", "CLI metadata, promotion and sandbox commands", "port", "complete",
    CLI("metadata apply", "metadata diff", "metadata export", "promote approve", "promote create", "promote execute",
        "promote preview", "promote rollback", "promote status", "sandbox create", "sandbox delete", "sandbox list",
        "sandbox refresh", "sandbox status"),
    [ET(CS, "kelta CLI smoke › metadata export -> diff -> apply --dry-run round-trips against the tenant"),
     ET(CS, "kelta CLI smoke › metadata export never carries seed records and --exclude drops list views and dashboards")])
row("cli.agent-ergonomics", "CLI agent ergonomics: manifest, raw API, docs, local MCP, SDK types", "port", "partial",
    CLI("manifest", "api", "docs", "mcp install", "mcp serve", "sdk types"),
    C("ci/mcp-smoke.sh"),
    [".claude/docs/specs/kelta-cli/4-ai-ergonomics.md", ".claude/docs/specs/kelta-cli/5-local-mcp.md"],
    notes="`mcp install` only prints config; manifest has no per-command examples.")
row("cli.distribution", "CLI binaries, downloads service and self-update", "port", "partial",
    L(CLI("update", "version"), SR("kelta-cli")),
    L([ET(CS, "kelta CLI smoke › version prints and exits 0")],
      C("kelta-cli-downloads/install.sh", "kelta-cli-downloads/install.ps1")),
    [".claude/docs/specs/kelta-cli/6-distribution.md", ".claude/docs/specs/kelta-cli/README.md"],
    notes="finding: Windows binary never executed in CI; binaries are unsigned; update settings are env-only.")

# =================================================================== sdk
row("sdk.client", "TypeScript API client and type generator (`@kelta/sdk`)", "port", "complete",
    ["sdk-export:@kelta/sdk:*", "sdk-export:@kelta/sdk/cli:*"],
    docs=["docs/authoring/api-sdk.md", "docs/authoring/api-access.md"],
    notes="Ported as `@kn/sdk`, generated from kn-protocol. finding: no test of the published SDK surface outside unit tests.")
row("sdk.components", "UI component library (`@kelta/components`)", "change", "complete",
    ["sdk-export:@kelta/components:*"],
    docs=["docs/authoring/api-components.md"],
    phase=1,
    why="→ `@kn/ui` primitives + `@kn/blocks` data blocks with component descriptors; the deprecated `DataTable` / `FilterBuilder` are not ported",
    notes="untestable: library surface; covered per component by Ladle visual tests in kn-sdk-web.")
row("sdk.plugin-sdk", "Plugin SDK (`@kelta/plugin-sdk`)", "change", "complete",
    ["sdk-export:@kelta/plugin-sdk:*"],
    docs=["docs/authoring/api-plugin-sdk.md"],
    phase=4,
    why="→ `@kn/shell-api` (`registerComponent`, `useApi`, `useRealtime`, `useRoute(id)` …) for MFE custom components",
    notes="untestable: library surface; conformance is checked by kn-conformance against a stub module.")

# =================================================================== platform-ops
row("platform-ops.health-shutdown", "Health endpoints and graceful shutdown", "port", "complete",
    SR("operational"),
    phase=1,
    repo="kn-core",
    notes="untestable: actuator/health endpoints are not extracted; covered by deploy smoke and the kill-mid-write check.")
row("platform-ops.contract-gates", "Docs-vs-code contract gates (endpoint index, error codes, HTTP paths)", "change", "complete",
    tests=C("ci/endpoint-index.ts", "ci/doc-error-codes.ts", "ci/doc-http-paths.ts"),
    why="doc gates become snapshot checks of the public API in kn-protocol (captured `/api/docs`, endpoint index, error catalog)")
row("platform-ops.dependency-audit", "Dependency vulnerability audit", "change", "complete",
    tests=C("ci/dependency-audit.mjs", "ci/java-dependency-audit.mjs"),
    why="npm + Java audits → `cargo-deny` / `cargo-audit` + npm audit in the org CI templates")
row("platform-ops.deploy-rollback", "Image bump, deploy and rollback", "port", "complete",
    tests=C("ci/push-argo-bump.sh", "scripts/rollback.sh", "ci/docker-reclaim.sh"),
    notes="Gate new-image probes on the rolled tag; auto-rollback reverts the whole bump.")
row("platform-ops.upgrade-check", "Upgrade compatibility check (seed → upgrade → verify)", "port", "complete",
    tests=C("ci/upgrade-seed.sh", "ci/upgrade-verify.sh"))
row("platform-ops.quickstart", "Quickstart and first-app tutorial checks", "port", "complete",
    tests=C("ci/quickstart-check.sh", "ci/quickstart-run.sh", "ci/first-app-runnable.sh", "docker/bootstrap/seed.sh"))
row("platform-ops.ci-db-pool", "CI database pool and integration-test guard", "port", "complete",
    tests=L(C("scripts/ci/checkout-db.sh", "scripts/ci/release-db.sh", "scripts/ci/assert-integration-tests-ran.sh"),
            ["harness:KeltaStackDbConfigTest*"]))
row("platform-ops.dora-metrics", "DORA metrics collection", "port", "complete",
    tests=C("scripts/dora/bootstrap-kelta.mjs", "scripts/dora/collect.mjs", "scripts/dora/emit-deploy-event.sh",
            "scripts/dora/lib.mjs"))
row("platform-ops.visual-baselines", "Playwright visual baselines", "port", "complete",
    tests=L(C("ci/update-snapshots.sh"), E("end-user/object-detail-visual.spec.ts")))
row("platform-ops.ci-fork-guard", "CI fork-PR guard for self-hosted runners", "port", "complete",
    tests=C("ci/workflow-fork-guard.ts"))
row("platform-ops.marketing-site", "Marketing and docs site (kelta.io)", "drop", "complete",
    SR("marketing-docs-site-kelta-io"),
    E("marketing/marketing-site.spec.ts"),
    why="out of scope for Kelta Next: kelta-marketing stays where it is (ROADMAP → Modules); its e2e stays in the reference repo",
    repo=None)
row("platform-ops.ha-failover-docs", "HA / failover runbooks (RTO / RPO)", "later", "planned",
    SR("ha-failover-docs-rto-rpo"),
    why="⚪ planned; Phase 7 decision doc needs ops readiness (runbooks, alerts, backups) before cutover",
    phase=7)
row("platform-ops.scheduled-backups", "Scheduled backups", "later", "planned",
    SR("scheduled-backups-data-export-itself-ships"),
    why="⚪ planned (data export itself ships); ROADMAP Phase 7 rehearsal relies on CNPG backups",
    phase=7)


# --------------------------------------------------------------------------- emit

def q(s):
    return json.dumps(s, ensure_ascii=False)


def emit(rows):
    out = [
        "# Kelta Next feature inventory — one row per feature of today's Kelta.",
        "# Schema and check rules: inventory/README.md. Check: python3 inventory/gen/check.py",
        "# All decisions are drafts (decisionSource: draft) until Craig reviews them; usage is filled",
        "# from prod aggregates in a later pass (aggregate counts only, never identifiers).",
        "# Notes: lines starting `finding:` feed REPORT.md → Findings; `untestable:` satisfies rule 3.",
        "",
    ]
    for r in rows:
        out.append(f"- id: {r['id']}")
        out.append(f"  name: {q(r['name'])}")
        out.append(f"  area: {r['area']}")
        out.append(f"  decision: {r['decision']}")
        out.append(f"  decisionSource: {r['decisionSource']}")
        out.append(f"  why: {q(r['why'])}")
        repo = r["target"]["repo"]
        phase = r["target"]["phase"]
        out.append(f"  target: {{ repo: {repo if repo else 'null'}, phase: {phase if phase is not None else 'null'} }}")
        out.append(f"  status: {r['status']}")
        for key in ("owns",):
            if r[key]:
                out.append(f"  {key}:")
                out.extend(f"    - {q(x)}" for x in r[key])
            else:
                out.append(f"  {key}: []")
        out.append("  usage: { requests30d: null, tenantsUsing: null }")
        for key in ("docs", "tests"):
            if r[key]:
                out.append(f"  {key}:")
                out.extend(f"    - {q(x)}" for x in r[key])
            else:
                out.append(f"  {key}: []")
        if r["notes"]:
            out.append("  notes: |")
            out.extend(f"    {line}" for line in r["notes"].splitlines())
        else:
            out.append('  notes: ""')
        out.append("")
    return "\n".join(out)


if __name__ == "__main__":
    ids = [r["id"] for r in ROWS]
    dup = {i for i in ids if ids.count(i) > 1}
    if dup:
        sys.exit(f"duplicate ids: {dup}")
    OUT.write_text(emit(ROWS))
    print(f"wrote {len(ROWS)} rows to {OUT}")
