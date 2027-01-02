//! Source scans of spec p2/24 N8 and N11: who owns each writer, and every direct read of stored
//! rows outside the read scope. A failure here is a review prompt: add a new consumer to the
//! contract's §2 first, then to these lists.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn is_test(relative: &str) -> bool {
    let name = relative.rsplit('/').next().unwrap_or_default();
    ["tests.rs", "it.rs", "testing.rs", "scans.rs"].contains(&name)
        || name.ends_with("_it.rs")
        || relative.contains("_it/")
        || relative.contains("/it/")
        || relative.contains("/tests/")
}

/// The production sources as `<crate>/src/<path>` and their text, without a unit test module.
fn sources() -> Vec<(String, String)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").canonicalize().unwrap();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            walk(&src, &mut found);
        }
    }
    found
        .into_iter()
        .map(|path| {
            let relative = path.strip_prefix(&crates).unwrap().display().to_string();
            let text = std::fs::read_to_string(&path).unwrap();
            let text = text
                .split("#[cfg(test)]\nmod tests {")
                .next()
                .unwrap_or_default()
                .to_owned();
            (relative, text)
        })
        .filter(|(relative, _)| !is_test(relative))
        .collect()
}

pub(crate) fn users_of(needles: &[&str]) -> BTreeSet<String> {
    sources()
        .into_iter()
        .filter(|(_, text)| needles.iter().any(|needle| text.contains(needle)))
        .map(|(relative, _)| relative)
        .collect()
}

pub(crate) fn set(files: &[&str]) -> BTreeSet<String> {
    files.iter().map(|file| (*file).to_owned()).collect()
}

/// Kn-dev spec p3/06 C5: only a record tool's call builds a workflow request, and only the
/// pipeline names the source it records.
#[test]
fn workflow_source_is_set_only_by_its_constructor() {
    assert_eq!(
        users_of(&[concat!("Request::", "workflow(")]),
        set(&["core-api/src/records.rs"])
    );
    // `history.rs` only names it as its column value.
    assert_eq!(
        users_of(&[concat!("ChangeSource::", "Workflow")]),
        // `extensions.rs` only classifies it: which change sources run module bindings (kn-dev
        // spec p4/11 C16).
        set(&[
            "core-metadata/src/extensions.rs",
            "core-metadata/src/history.rs",
            "core-metadata/src/pipeline.rs",
        ])
    );
}

/// Kn-dev spec p7/03 R12, C3: import mode takes no writer, so it is always the converter's; and only
/// the converter's import builds such a request.
#[test]
fn only_the_converter_can_use_import_mode() {
    assert_eq!(
        users_of(&[concat!("Request::", "import(")]),
        set(&[
            "core-tenancy/src/migration/configured.rs",
            "core-tenancy/src/migration/identity.rs",
        ])
    );
    assert_eq!(
        users_of(&[concat!("imported: ", "Some(")]),
        set(&["core-metadata/src/pipeline.rs"])
    );
}

#[test]
fn public_media_record_authority_has_one_owner() {
    for (method, owners) in [
        (
            concat!(".media_", "authorization("),
            &["kn-core/src/internal/public_media/mod.rs"][..],
        ),
        (
            concat!(".media_guest_", "identity("),
            &["kn-core/src/internal/public_media/mod.rs"][..],
        ),
        (
            concat!(".delete_public_media_", "pristine("),
            &["kn-core/src/internal/public_media/mod.rs"][..],
        ),
    ] {
        assert_eq!(users_of(&[method]), set(owners));
    }
}

#[test]
fn platform_writers_are_used_only_by_their_owners() {
    for (writer, owners) in [
        (
            concat!("PlatformWriter::", "PUBLIC_MEDIA_COMPENSATION"),
            &["core-metadata/src/pipeline.rs"][..],
        ),
        (
            concat!("PlatformWriter::", "DEFINITIONS"),
            &[
                "core-metadata/src/collections.rs",
                "core-metadata/src/definitions.rs",
                "core-metadata/src/guards/references.rs",
                // Kn-dev spec p10/04 R4: a ledger's six system fields are written as definitions.
                "core-metadata/src/ledger.rs",
            ][..],
        ),
        (
            concat!("PlatformWriter::", "GRANT_CLEANUP"),
            // Kn-dev spec p9/02 R34: the node suspension's PAT revocations when no writer is
            // known.
            &["core-authz/src/profiles.rs", "core-org-tree/src/node_events.rs"],
        ),
        (concat!("PlatformWriter::", "BOOTSTRAP"), &["core-authz/src/grant.rs"]),
        (
            concat!("PlatformWriter::", "MIGRATE"),
            // Kn-dev spec p4/16 C8: the rewrite of retired module placements is migrate's write;
            // kn-dev spec p8/14 C2: so is the removal of unknown icon names.
            &[
                "core-metadata/src/actor.rs",
                "kn-core/src/migrate/retired_module_ui.rs",
                "kn-core/src/migrate/unknown_icons.rs",
            ],
        ),
        (
            concat!("PlatformWriter::", "PACKAGE_INSTALL"),
            &["core-metadata/src/actor.rs"],
        ),
        (
            concat!("PlatformWriter::", "CONVERTER"),
            &[
                "core-metadata/src/actor.rs",
                // Kn-dev spec p7/03 C3: import mode names its writer itself.
                "core-metadata/src/pipeline.rs",
                "core-tenancy/src/provision.rs",
                "core-tenancy/src/migration.rs",
                "core-tenancy/src/migration/identity.rs",
            ],
        ),
        (concat!("PlatformWriter::", "UI_RESET"), &["core-metadata/src/reset.rs"]),
        // Kn-dev spec p3/11 C9: the approvals engine's outcome writes; the pipeline names it for
        // the maintained fields it may set.
        (
            concat!("PlatformWriter::", "APPROVALS"),
            // Kn-dev spec p8/16 R16: an approval's field update derives, as a flow's does.
            &[
                "core-approvals/src/lib.rs",
                "core-metadata/src/derive.rs",
                "core-metadata/src/pipeline.rs",
            ],
        ),
        // Kn-dev spec p4/02 C14, C15: the service principals' lifecycle, and the two guards that
        // admit only it on a SERVICE user and a service profile. Kn-dev spec p4/03 C7, C22: a
        // package's `moduleWrite: host` rows, the pipeline's guard that closes its scope, and the
        // lifecycle notices' audit actor. Kn-dev spec p4/04 C31: the breaker's audit actor
        // (`tenant-module.degraded`, `.recovered`).
        (
            concat!("PlatformWriter::", "MODULE_HOST"),
            &[
                "core-authz/src/package_apply.rs",
                "core-identity-data/src/users.rs",
                "core-metadata/src/pipeline.rs",
                "core-modules/src/health.rs",
                "core-modules/src/installs/notices.rs",
                "core-modules/src/principals.rs",
            ],
        ),
        // Kn-dev spec p5/13 C24: the internal module-record routes' writes, and the pipeline's
        // guard that closes its scope and admits its collection's `nativeWrite` fields.
        (
            concat!("PlatformWriter::", "NATIVE_MODULE"),
            &[
                "core-metadata/src/pipeline.rs",
                "kn-core/src/internal/module_records.rs",
            ],
        ),
        // Kn-dev spec p5/08 C14: an app principal's lifecycle and its grant pruning, the guard
        // that admits only it on an app's SERVICE user, and the pipeline's maintained fields.
        // core-authz's service-profile guard names no writer: it asks `PrincipalOwner`.
        // Kn-dev spec p5/06 C4: the discovery job's write of a provider's discovered fields, and
        // the pipeline's guard that closes its scope to `oidc-providers`.
        (
            concat!("PlatformWriter::", "OIDC_DISCOVERY"),
            &["core-metadata/src/pipeline.rs", "kn-core/src/federation/job.rs"],
        ),
        // Kn-dev spec p5/07: the federated-users route's creates and reapplies, and the pipeline's
        // guard that closes its scope to `users`.
        (
            concat!("PlatformWriter::", "FEDERATION"),
            &[
                "core-authz/src/users.rs",
                "core-metadata/src/pipeline.rs",
                "kn-core/src/federation/provision.rs",
                // Kn-dev spec p9/09 R16, R17: provisioning at a node.
                "kn-core/src/federation/provision/node.rs",
            ],
        ),
        // Kn-dev spec p5/11: the portal-signup routes' writes, the pipeline's guard that closes its
        // scope to `users`, and the grant-holder stage that leaves signup users to the routes.
        (
            concat!("PlatformWriter::", "PORTAL_SIGNUP"),
            &[
                "core-authz/src/users.rs",
                "core-metadata/src/pipeline.rs",
                "kn-core/src/internal/portal_signups.rs",
            ],
        ),
        // Kn-dev spec p9/07 R20: a node invitation's new user and assignment, and the guard that
        // closes its scope to `users` and `org-assignments`.
        (
            concat!("PlatformWriter::", "ORG_INVITATIONS"),
            &["core-authz/src/org_invitations.rs", "core-metadata/src/pipeline.rs"],
        ),
        // Kn-dev spec p9/12 R10: a provision's node values, and the guard closing its scope.
        (
            concat!("PlatformWriter::", "ORG_NODE_PROVISION"),
            &[
                "core-metadata/src/pipeline.rs",
                "kn-core/src/org_lifecycle/provision.rs",
            ],
        ),
        // Kn-dev spec p9/12 R49: a purge's anonymized users, and the guard closing its scope.
        (
            concat!("PlatformWriter::", "ORG_NODE_PURGE"),
            &[
                "core-authz/src/users.rs",
                "core-metadata/src/pipeline.rs",
                "kn-core/src/org_lifecycle/purge.rs",
            ],
        ),
        // Kn-dev spec p10/08 R11: the erase operation's writer, held by the erasure jobs only.
        (
            concat!("PlatformWriter::", "ERASURE"),
            // R18: the grant-holder hook admits the erasure's user anonymization beside the purge's.
            &["core-authz/src/users.rs", "kn-core/src/erasure_jobs.rs"],
        ),
        // Kn-dev spec p10/12 R17, R31: the LLM step's call rows and recordings, and the guard closing its scope.
        (
            concat!("PlatformWriter::", "LLM_CALLS"),
            &["core-metadata/src/pipeline.rs", "kn-core/src/llm/calls.rs"],
        ),
        // Kn-dev spec p6/09 C9: a bulk record job's progress, and the guard closing its scope.
        (
            concat!("PlatformWriter::", "BULK_JOBS"),
            &["core-metadata/src/pipeline.rs", "kn-core/src/bulk_jobs/progress.rs"],
        ),
        (
            concat!("PlatformWriter::", "CONNECTED_APPS"),
            &[
                "core-identity-data/src/users.rs",
                "core-metadata/src/pipeline.rs",
                "core-modules/src/connected_apps.rs",
                "core-modules/src/principals.rs",
            ],
        ),
    ] {
        assert_eq!(users_of(&[writer]), set(owners), "{writer}");
    }
}

/// Kn-dev spec p6/09 C19: only the record entry's bulk row builds a bulk request, and only the
/// pipeline names the source it records.
#[test]
fn bulk_source_is_set_only_by_its_constructor() {
    assert_eq!(
        users_of(&[concat!("Request::", "bulk(")]),
        set(&["core-api/src/records.rs"])
    );
    // `history.rs` names it as its column value; `extensions.rs` classifies it (kn-dev spec
    // p4/11 C16: a bulk row runs module bindings as the API does).
    assert_eq!(
        users_of(&[concat!("ChangeSource::", "Bulk")]),
        set(&[
            "core-metadata/src/extensions.rs",
            "core-metadata/src/history.rs",
            "core-metadata/src/pipeline.rs",
        ])
    );
}

/// Kn-dev spec p10/06 R10: only the record entry's calculation row builds a calculation request,
/// and only the pipeline, its history and the bindings classifier name the source it records.
#[test]
fn calculation_source_is_set_only_by_its_constructor() {
    assert_eq!(
        users_of(&[concat!("Request::", "calculation(")]),
        set(&["core-api/src/records.rs"])
    );
    assert_eq!(
        users_of(&[concat!("ChangeSource::", "Calculation")]),
        set(&[
            "core-metadata/src/extensions.rs",
            "core-metadata/src/history.rs",
            "core-metadata/src/pipeline.rs",
        ])
    );
}

/// A writer is never read from a request: no `Deserialize` on the type or its purpose.
#[test]
fn a_platform_writer_has_no_deserialize() {
    let (_, actor) = sources()
        .into_iter()
        .find(|(relative, _)| relative == "core-metadata/src/actor.rs")
        .unwrap();
    let code = actor.lines().filter(|line| !line.trim_start().starts_with("//"));
    assert!(!code.into_iter().any(|line| line.contains("Deserialize")));
}

/// Kn-dev spec p3/11 C9: only the approvals engine builds an outcome write.
#[test]
fn approvals_writer_is_used_only_by_its_owner() {
    assert_eq!(
        users_of(&[concat!("Request::", "approval_outcome(")]),
        set(&["core-approvals/src/lib.rs"])
    );
}

#[test]
fn request_caller_is_used_only_by_the_access_stage() {
    assert_eq!(
        users_of(&[concat!("Request::", "caller(")]),
        set(&[
            // Kn-dev spec p10/11 R33: the revalidate job writes each record back as the caller, through
            // the access stage's gate.
            "kn-core/src/defined_fields/revalidate.rs",
            "core-api/src/records.rs",
            "core-authz/src/collections.rs",
            "core-authz/src/config_plan.rs",
            "core-authz/src/config_reset.rs",
            // Kn-dev spec p4/03 C7: a module package's `user` rows are written as the consenting
            // admin with the admin's request evidence, as a config apply's are.
            "core-authz/src/package_apply.rs",
            "core-authz/src/personal.rs",
            "core-settings/src/service.rs",
            // Kn-dev spec p10/11 R39: the re-validation run writes each record as the caller, with
            // the caller's admissions, a savepoint per record.
            "kn-core/src/defined_fields/revalidate.rs",
            // Kn-dev spec p11/02 R14: a transfer's write, decided by its route.
            "kn-core/src/reports/transfers.rs",
        ])
    );
}

/// Kn-dev spec p11/02 R14: a write that skips the sharing rule is made by the transfer route alone.
#[test]
fn only_the_transfer_route_writes_as_a_transfer() {
    assert_eq!(
        users_of(&[concat!(".trans", "ferring()")]),
        set(&["kn-core/src/reports/transfers.rs"])
    );
}

#[test]
fn closed_routes_and_cascades_have_one_owner_each() {
    assert_eq!(
        users_of(&[concat!("Admissions::", "closed_route(")]),
        set(&["core-authz/src/personal.rs", "core-settings/src/service.rs"])
    );
    assert_eq!(
        users_of(&[concat!(".with_", "cascade(")]),
        set(&["core-query/src/cascade.rs"])
    );
}

/// N11: every production file that reads stored rows with `store::`, each named by the contract's
/// §2 as a scoped, closed or definition path.
#[test]
fn direct_store_reads_are_the_checked_list() {
    let reads = [
        concat!("store::", "find("),
        concat!("store::", "find_by("),
        concat!("store::", "list("),
    ];
    assert_eq!(
        users_of(&reads),
        set(&[
            // Kn-dev spec p11/05 R10: the address of the report page, for a file's About sheet: the
            // `ui-routes` row, no record.
            "kn-core/src/reports/contents.rs",
            // Kn-dev spec p10/13 R13: the template save validator reads the channel and category
            // rows it checks parts against; it serves none of them.
            "core-metadata/src/message_templates.rs",
            // Kn-dev spec p10/08 R8, R9: the erasure jobs read the record they erase or anonymize,
            // through the erase operation; they serve none of its fields.
            "kn-core/src/erasure_jobs.rs",
            // Kn-dev spec p10/08 R40: `kn erasure reapply` reads the tombstones and the restored row
            // it clears again; it prints counts only.
            "kn-core/src/erasure_cli.rs",
            "core-api/src/formula_checks.rs",
            // Kn-dev spec p8/40 R42, R51: the definition rows a change to a field would break; it
            // names them by key and serves no record.
            "core-metadata/src/related/guard.rs",
            // Kn-dev spec p8/40 R48, R49: the related rows a rule or a derivation of a write reads,
            // each after the writer's own access to it was asked; only the judgement leaves.
            "core-metadata/src/related/read.rs",
            // Kn-dev spec p3/11: the approvals engine reads the record it locks and decides on,
            // its process's users and the references a pin holds; it serves none of them (§2).
            "core-approvals/src/decide.rs",
            "core-approvals/src/process.rs",
            // Kn-dev spec p10/10 R4: a reach relation's rows are read to name approvers; none is served.
            "core-approvals/src/reach.rs",
            "core-approvals/src/steps.rs",
            "core-approvals/src/submit.rs",
            // Kn-dev spec p8/10 R8, R18: the route and slot rows the manifest reads, for an agent's
            // record page and links; no record data.
            "core-authz/src/agent_views.rs",
            "core-authz/src/api.rs",
            // Kn-dev spec p3/11: the submit gate reads the record its submitter must update.
            "core-authz/src/approvals.rs",
            "core-authz/src/profiles.rs",
            // Kn-dev spec p8/25 R3, R10-R12: the entry's stored row and the record it is on, read to
            // judge a write; nothing of either is served from here.
            "core-authz/src/record_entries.rs",
            "core-authz/src/records.rs",
            "core-authz/src/routes.rs",
            "core-authz/src/run_as.rs",
            // Kn-dev spec p6/03: the written sandbox row, answered through `sandboxes`' read
            // projection.
            "core-authz/src/sandboxes.rs",
            "core-authz/src/safe_mode.rs",
            "core-authz/src/slots.rs",
            // Spec p3/09 C3: the trigger type, the row it names and the writer's profile, read to
            // check a flow's trigger; nothing is served.
            "core-authz/src/trigger_permission.rs",
            // Kn-dev spec p9/13 R2: the route and component rows the manifest's route filter
            // reads, to decide which setup views a binding below the root renders; nothing is
            // served.
            "core-authz/src/views.rs",
            "core-config/src/run.rs",
            // Kn-dev spec p6/12 C6, C9: a template's save reads its assets' sizes and the fields
            // delete guard reads the templates; nothing is served.
            "core-documents/src/assets.rs",
            // Kn-dev spec p6/17 R23: the user a form template's `runAs` names, read for its
            // status when the template is saved; nothing of the row is served.
            "core-documents/src/forms/hook.rs",
            "core-documents/src/templates.rs",
            // Spec p3/01: run now reads its scheduled job (C17).
            "core-jobs/src/hooks.rs",
            "core-metadata/src/collection_schema.rs",
            "core-metadata/src/collections.rs",
            "core-metadata/src/config.rs",
            // Kn-dev spec p10/03 R13: an fx-rates write finds its two currencies by code.
            "core-metadata/src/currencies.rs",
            "core-metadata/src/define.rs",
            "core-metadata/src/definitions.rs",
            // Kn-dev spec p8/16 R12: a lookup reads its target row after the writer's read
            // decision on it (`LookupScope::readable`); the row feeds the derivation, never an
            // answer, and R14 refuses a source field the writer may not read.
            "core-metadata/src/derive.rs",
            "core-metadata/src/fields.rs",
            "core-metadata/src/flows.rs",
            "core-metadata/src/guards.rs",
            "core-metadata/src/guards/references.rs",
            "core-metadata/src/history.rs",
            // Kn-dev spec p10/01 R10, R2: the in-use check counts the records that hold a state
            // and the picklist check reads the lifecycles of a field; nothing is served.
            "core-metadata/src/lifecycles.rs",
            "core-metadata/src/loader.rs",
            "core-metadata/src/menus.rs",
            "core-metadata/src/picklists.rs",
            "core-metadata/src/pipeline.rs",
            // Kn-dev spec p8/25 R5: a create copies its record's org node; no field of it is served.
            "core-metadata/src/record_entry_rules.rs",
            // Kn-dev spec p8/23 R1, R8: the save check of a collection's related lists and key
            // fields reads the field rows (names, types, targets) to check what the author named;
            // no record field is served.
            "core-metadata/src/related_lists.rs",
            // Kn-dev spec ops/tenant-provisioning A5: a shared package row is copied into its tenant
            // inside the write that edits it; the file serves no field.
            "core-metadata/src/shared_rows.rs",
            // Kn-dev spec p5/08 C4, C13: an app's merged item for its lifecycle and grant rules,
            // and the internal read's rows, which never hold `permissions` or a secret.
            "core-modules/src/connected_apps.rs",
            // Kn-dev spec p4/02 C16: a principal's profile, user and grants, and the catalog names
            // its grants resolve; nothing is served.
            "core-modules/src/principals.rs",
            "core-query/src/cascade.rs",
            "core-query/src/engine.rs",
            "core-settings/src/service.rs",
            "core-tenancy/src/provision.rs",
            // P7.01: private synthetic importer readback, scoped to its PROVISIONING tenant.
            "core-tenancy/src/migration.rs",
            // Kn-dev spec p7/03: the operator-only data import; it answers counts and codes only.
            "core-tenancy/src/migration/configured.rs",
            // Kn-dev spec p3/06 C12: a flow's save reads the literal collection's definition rows.
            "kn-core/src/record_tools/literals.rs",
            // Spec p3/07 C4: a slim record event's record, read again to match a record trigger's
            // condition over the whole stored record; a run's state holds only what its actor
            // reads (C6), projected by `core_api::records::tool_projection`.
            "kn-core/src/flow_records.rs",
            // Kn-dev spec p8/09 R7, R14: the `metrics` rows (served only as the caller's projected
            // `metric-definitions`, never a filter), the caller's own `users.locale`, and the
            // ui-messages and global picklist texts of labels; every record value is read through
            // `read_decision_in` and `Engine::aggregate`/`labels`.
            "kn-core/src/metric_definitions.rs",
            // Kn-dev spec p4/16 C8: migrate reads each tenant's views and slot assignments to
            // rewrite a retired module component; it serves no record field.
            "kn-core/src/migrate/retired_module_ui.rs",
            // Kn-dev spec p8/14 C2: migrate reads each tenant's rows of the types that mark an icon
            // member to clear unknown names; it serves no record field.
            "kn-core/src/migrate/unknown_icons.rs",
            // Kn-dev spec p8/45 R20: migrate reads each tenant's document and form templates to
            // rewrite their formats; it serves no record field.
            "kn-core/src/migrate/value_formats.rs",
            // Kn-dev spec p2/18 → Contracts: `kn rate-admission clear --tenant` reads the one
            // `setting-values` row it writes, before and after, for its `record_version`; an operator
            // command that serves no record field.
            "kn-core/src/admission/operator.rs",
            // Kn-dev spec p10/07 R15–R17: the snapshot list reads its own table (`store::list`),
            // never a record field; each item's content is read again through the record API as
            // the caller before it is served.
            // Kn-dev spec p6/12 Generate step 3: a generation reads its template, theme and assets,
            // config rows no caller reads through it; the record itself is read through the record
            // API (`core_api::records::documents_read`).
            "kn-core/src/data_snapshots/read.rs",
            "kn-core/src/documents/generate.rs",
            // Kn-dev spec p6/12 C30: template options list the collection's active templates,
            // config rows the caller does not read through it (key, label, description only).
            "kn-core/src/documents/preview.rs",
            // Kn-dev spec p6/12 C29: a flow's save reads a literal template's collection and
            // paths to check their flow access; the template is config no caller reads through it.
            "kn-core/src/record_tools/documents.rs",
            // P6/15: digest the just-committed Guest row and compare the exact locked pristine
            // row during compensation. No field or digest is returned to a native module.
            "kn-core/src/internal/public_media/mod.rs",
            // Kn-dev spec p6/17 R8, R29: a start and a flow's save read the form template, config no
            // caller reads through it; the record is read through the record API as its caller.
            "kn-core/src/form_documents/start.rs",
            "kn-core/src/record_tools/forms.rs",
            // Kn-dev spec p6/17 R9: the walk along the template's signer path keeps user ids only.
            "kn-core/src/form_documents/resolve.rs",
            // Kn-dev spec p10/08: the delete of a signed document matches its record against the
            // legal holds; the answer names the hold, never a field.
            "kn-core/src/documents/read.rs",
            // Kn-dev spec p4/05 C12: a record event's record, read again for a module delivery
            // and projected as the install's principal reads it now
            // (`record_tools::principal_projection`).
            "kn-core/src/module_deliveries.rs",
            // Kn-dev spec p6/14 A3, A7: `web_push_store::list`, the signed member's own browsers of
            // the signed app, read back in the enrollment's transaction for its answer (id, key
            // version, locale, times). It reads no record.
            "kn-core/src/vault/web_enrollment.rs",
        ])
    );
}

/// N11: every production file with raw SQL. None of them serves a field through `/api` outside
/// the rows of §2; a new file is a new consumer to review.
#[test]
fn raw_sql_reads_are_the_checked_list() {
    let raw = [
        concat!("sqlx::", "query"),
        concat!("query_", "as("),
        concat!("query_", "scalar("),
    ];
    assert_eq!(
        users_of(&raw),
        set(&[
            // P7.01: isolated source contract inspection reads only the approved legacy schema
            // and resolved tenant census/references. Target catalog checks are read-only; no
            // Kelta Next user-facing record fields are served by the converter.
            "kn-migrate-from-kelta/src/connection.rs",
            "kn-migrate-from-kelta/src/connection/target.rs",
            "kn-migrate-from-kelta/src/source.rs",
            // The synthetic-only partial artifact streams scoped rows into a private authenticated
            // file; it exposes no Kelta Next API field and has no real-source export path.
            "kn-migrate-from-kelta/src/source/export.rs",
            "kn-migrate-from-kelta/src/source/physical.rs",
            "kn-migrate-from-kelta/src/source/plan.rs",
            "kn-migrate-from-kelta/src/source/schema.rs",
            // Kn-dev spec p10/17 R28, R33: the analytics health checks read the published objects
            // and the applied contracts' names; no record field.
            "core-analytics/src/health.rs",
            "kn-core/src/analytics/health.rs",
            // Kn-dev spec p10/08: the erase operation's hold, edge, version and search probes and
            // the erasure jobs' request ledger. Ids, counts and statuses; no record field is served.
            "core-metadata/src/erasure.rs",
            "core-metadata/src/erasure/hooks.rs",
            "core-metadata/src/pipeline.rs",
            "kn-core/src/erasure_jobs.rs",
            // Kn-dev spec p10/15 R9: the connected-apps `meta.warnings` reads the app's redirect
            // addresses and the tenant's CORS setting for the app's own owner; no record field is served.
            "kn-core/src/app_origin_warnings.rs",
            // Kn-dev spec p10/15 R13, R16: the registry's refresh reads each tenant's connected apps
            // into memory for the realtime and budget checks; no record field is served.
            "kn-core/src/app_registry.rs",
            // Kn-dev spec p10/16 R26: the run-cancel hook reads the connector run's own rows; no record
            // field is served.
            "kn-core/src/connectors/run_cancel.rs",
            // Kn-dev spec p10/08 R33, R40: the history job's held-collection lookup and the reapply
            // command's tombstone read: ids, names and counts.
            "core-jobs/src/retention/history.rs",
            "kn-core/src/erasure_cli.rs",
            // Kn-dev spec p10/11 R33: the revalidate job's set-to-field lookup.
            "kn-core/src/defined_fields/revalidate.rs",
            // Kn-dev spec p9/09: the email domains' store (the only Rust that names
            // `org_node_email_domain*`), the ceiling's profile facts, the node-bound name rule,
            // the lookup's node path and JIT provisioning at a node. None serves a field through
            // `/api`: the domains through their collection, the rest only decide or answer
            // internal routes.
            "kn-core/src/email_domains/store.rs",
            // Kn-dev spec p10/03 R20: the `fx-rates` rows a derive expression's CONVERT freezes.
            "core-metadata/src/money.rs",
            "core-metadata/src/ceiling.rs",
            "core-metadata/src/node_bound.rs",
            // Kn-dev spec p10/19 R10-R11: the touch hook reads the writer's `profile.touch_mode` and
            // org-node closure; `audit.record` reads a tenant's `audit_custom_type` row; neither
            // serves a record field.
            "core-metadata/src/touch.rs",
            // Kn-dev spec p10/11 R11, R17: the definition sets and items a write resolves.
            "core-metadata/src/defined_write.rs",
            "core-metadata/src/defined_sets.rs",
            "core-metadata/src/defined_serve.rs",
            "core-metadata/src/tombstone.rs",
            "kn-core/src/protection/keys.rs",
            "kn-core/src/record_tools/audit_record.rs",
            // Kn-dev spec p10/01 R17: the lifecycle engine appends the `record_transition` row of a
            // firing and looks a collection's id up by name; it serves no record field (the rows
            // are read through the collection's generic routes).
            "core-metadata/src/lifecycles.rs",
            // Kn-dev spec p10/12 R2, R5: the model and prompt rules read the protocol catalog, the
            // newest version of a prompt and a model's name; they serve no record field.
            "core-metadata/src/llm.rs",
            // Kn-dev spec p10/05 R19: the decision-table loader reads a table's row and its
            // version (`record_version`) by name for an evaluation; the definition is config the
            // route's `VIEW_SETUP` check and the flow tool's own check already gate, and no field
            // of a record is served through it.
            "core-metadata/src/decisions.rs",
            "core-authz/src/internal/sign_in_policy.rs",
            "kn-core/src/federation/provision/node.rs",
            // Kn-dev spec p9/11: node quotas read their own rows, the closure, the counters and
            // the user's type and status; the meters write `meter_table`; reconcile reads the
            // catalog's triggers and the active quotas' tables; the usage route serves counts only.
            "core-metadata/src/quota/node.rs",
            "core-metadata/src/quota/node/meters.rs",
            "core-metadata/src/quota/node/rules.rs",
            "core-storage/src/reconcile.rs",
            "kn-core/src/node_usage/api.rs",
            // Kn-dev spec p3/11: the pending request of a record, a request's assignments and a
            // process's pending count; `/api` serves the rows only through the three collections.
            "core-approvals/src/store.rs",
            // Kn-dev spec p10/10: the count of a tenant's reach relations (R2).
            "core-approvals/src/reach.rs",
            // Kn-dev spec p10/10 R11: the extra-node rows' own checks (assignment, node, count).
            "core-org-tree/src/extras.rs",
            // Kn-dev spec p3/12 C1: a record read's `meta.approval` serves the pending request's
            // id, submitter and step (which the record's readers read anyway, p3/11 C13) and the
            // caller's own assignment id; nothing else of either row.
            "core-approvals/src/meta.rs",
            // Kn-dev spec p10/02 R16: the idempotency key row (claim, replay, complete). It holds
            // the principal's stored answer, which is the answer that principal already got; it is
            // read only under the caller's own key and serves no collection.
            // Kn-dev spec p10/20: the calendar store reads the five calendar tables (config rows
            // the caller reads through `read` on `calendars`, checked before any evaluation), the
            // hooks lock and count them, and the rescan reads scheduled jobs' slots; none serves
            // a record field.
            "core-calendars/src/hooks.rs",
            "core-calendars/src/pg.rs",
            "core-calendars/src/rescan.rs",
            // Its slots, and kn-dev spec p11/06 R5's: the one clock of two tables, times alone.
            "core-jobs/src/clock.rs",
            // Kn-dev spec p10/11 R40: after a publish, one read of the set's field and collection
            // names and whether it revalidates onPublish: config rows, never record data.
            "kn-core/src/defined_fields/revalidate.rs",
            // Kn-dev spec p10/17 R29, R32: the applier reads the declarations and the grants (config
            // items and a platform table, no classified field), and the guards read the declarations
            // a field, a collection or a node is named by.
            "core-analytics/src/apply.rs",
            "core-analytics/src/rules.rs",
            "kn-core/src/analytics/grants.rs",
            "kn-core/src/analytics/jobs.rs",
            "core-api/src/atomic/keys.rs",
            // Kn-dev spec p10/04 R14: the replay lookup of a posting key reads the entry id and the
            // group and hash stamps of the caller's own node, by the key the caller sent; the
            // entries themselves are read through the record entry, as the caller.
            "core-api/src/atomic/ledger.rs",
            // Kn-dev spec p10/04: the ledger attribute's checks read the collection's own
            // definition rows, whether it holds records and its seal rules (never a record
            // field), and the group check sums the amounts of one posting key; neither serves
            // a field through `/api`.
            "core-metadata/src/ledger.rs",
            "core-metadata/src/ledger_group.rs",
            "core-authz/src/access.rs",
            // Kn-dev spec p8/10 R8: the component versions of the default record page.
            "core-authz/src/agent_views.rs",
            "core-authz/src/api.rs",
            // The approval projection exposes a name for each visible submitter relationship.
            // The lookup selects names by tenant and by the IDs in those projected relationships.
            "core-authz/src/approvals.rs",
            // Kn-dev spec p9/06 R57: the closure rows strictly below the binding's node, by node
            // id only; no field of a record is read.
            "core-authz/src/audit.rs",
            "core-authz/src/audit_log.rs",
            "core-authz/src/author.rs",
            "core-authz/src/caller.rs",
            // Kn-dev spec p10/11 R25: the definition rows' read permissions, never a record's field.
            "core-authz/src/defined_read.rs",
            "core-authz/src/config_export.rs",
            "core-authz/src/config_plan.rs",
            // Kn-dev spec p8/19 R7, R12, R14: a launch's flow row (under `FOR SHARE`) and the
            // caller's active runs, read for the launch's decision; the launchable flows, served to
            // the profiles a flow's `launchers` name with five reviewed attributes (R14).
            "core-authz/src/flow_launch.rs",
            "core-authz/src/grant.rs",
            "core-authz/src/identity_policy.rs",
            "core-authz/src/identity_security.rs",
            // Kn-dev spec p5/02 C7, C16, C17: the internal sign-in data and the mail brand read
            // `auth-methods`, `ui-messages` and `ui-themes` rows for kn-identity and kn-notify;
            // `/api` never serves them.
            "core-authz/src/internal/sign_in.rs",
            "core-authz/src/internal/template_variants.rs",
            "core-authz/src/list_views.rs",
            "core-authz/src/loader.rs",
            // Kn-dev spec p9/07 R3, R6: a node admin's bound profile, the ceiling's facts and the
            // tree's reach; nothing is served.
            "core-authz/src/node_admin.rs",
            // Kn-dev spec p9/07 R8, R20–R23: R8 serves a profile's `name` and `description` only;
            // an invitation's rate count, user lookup and row; nothing else is served.
            "core-authz/src/org_invitations.rs",
            // Kn-dev spec p4/03 C14: an install apply's tenant and installs guards and the record
            // counts of its delete steps; nothing is served.
            "core-authz/src/package_apply.rs",
            "core-authz/src/pats.rs",
            // Kn-dev spec ops/ui-portability R7: one platform setting value, read for a write's
            // check; nothing is served.
            "core-authz/src/portability.rs",
            "core-authz/src/principal.rs",
            "core-authz/src/profiles.rs",
            // Kn-dev spec p8/25 R17: the ids of the records of the caller's own assignments.
            "core-authz/src/record_entries.rs",
            "core-authz/src/records.rs",
            // Kn-dev spec p3/12 C6: the flow versions a record's runs pinned, whose triggers decide
            // which runs its reader may see; it serves no field.
            "core-authz/src/run_scope.rs",
            // Kn-dev spec p11/02 R4, R10: the grantee rows and the owner of the one report or folder a
            // write names; it serves no field.
            "core-authz/src/sharing.rs",
            // Kn-dev spec p11/02: the statements about reports themselves: a name taken, whom a
            // share or a transfer may name, a run and its sealed result, who is found by name, the
            // registrations (R17, no definition) and what retention deletes. A record's figures
            // are read through the report engine, as the reader.
            "kn-core/src/reports.rs",
            "kn-core/src/reports/background.rs",
            "kn-core/src/reports/extension.rs",
            "kn-core/src/reports/grantees.rs",
            "kn-core/src/reports/registrations.rs",
            "kn-core/src/reports/rules.rs",
            "kn-core/src/reports/runs.rs",
            "kn-core/src/reports/transfers.rs",
            // Kn-dev spec p11/03: a person's own questions and summaries (`report_draft`,
            // `report_summary`, always with their user id, the content sealed), how often they asked,
            // whether they are assigned at the root, the name of the report they opened and the
            // chosen model's output limit. A record's figures are read through the report engine.
            "kn-core/src/reports/ai.rs",
            "kn-core/src/reports/drafting.rs",
            "kn-core/src/reports/drafts.rs",
            "kn-core/src/reports/summaries.rs",
            "kn-core/src/reports/summarizing.rs",
            // Kn-dev spec p11/07 R10: the routes the caller may open and one fact about the page their
            // Home opens, whether it holds the block of reports. Configuration, no record.
            "kn-core/src/reports/home.rs",
            // Kn-dev spec p11/05: a person's own files of reports (`report_file`, always with their
            // user id, the bytes sealed), the name of the report one is of, and the messages its
            // words come from. A record's figures are read through the report engine.
            "kn-core/src/reports/contents.rs",
            "kn-core/src/reports/files.rs",
            "kn-core/src/reports/filing.rs",
            "kn-core/src/reports/mailing.rs",
            // Kn-dev spec p11/06: a person's own schedules, runs and messages (always with the owner's or
            // the recipient's id; a message sealed), the names of whom they go to and of the node one
            // works at. A record's figures are read through the report engine.
            "kn-core/src/reports/schedules.rs",
            "kn-core/src/reports/schedules/admin.rs",
            "kn-core/src/reports/schedules/api.rs",
            "kn-core/src/reports/schedules/clock.rs",
            "kn-core/src/reports/schedules/files.rs",
            "kn-core/src/reports/schedules/opening.rs",
            "kn-core/src/reports/schedules/reading.rs",
            "kn-core/src/reports/schedules/recipients.rs",
            "kn-core/src/reports/schedules/runs.rs",
            "kn-core/src/reports/schedules/sending.rs",
            "kn-core/src/reports/schedules/settling.rs",
            // Kn-dev spec p11/07: a kept result of the same person's own run (and the epoch an erasure
            // moves), what runs cost for administrators (never who ran them), the flow's sender row and
            // its run, a flow's report by its name (the figures themselves come from the engine, as
            // the run's person), and the names a package's reports take. No record field is served.
            "kn-core/src/reports/packaged.rs",
            "kn-core/src/reports/report_tools.rs",
            "kn-core/src/reports/reuse.rs",
            "kn-core/src/reports/schedules/flow_sends.rs",
            "kn-core/src/reports/usage.rs",
            "kn-core/src/reports/schedules/store.rs",
            "kn-core/src/reports/schedules/subscriptions.rs",
            "kn-core/src/reports/schedules/turns.rs",
            // Kn-dev spec p11/04 R6 to R8: what a report said before, to its owner alone or, a
            // workspace report's, to a publisher at the root; it holds no record's figure.
            "kn-core/src/reports/versions.rs",
            // Kn-dev spec p6/03: the sandbox routes and runs read the sandbox tenant's first
            // user, its edition and its inherited values; nothing is served but the row.
            "core-authz/src/sandboxes.rs",
            "core-authz/src/runtime.rs",
            // P6/15: policy fingerprints and durable generations; the Guest parent and
            // media records flow exclusively through their normal record authorization gate.
            "core-authz/src/runtime/public_media.rs",
            // Kn-dev spec p10/01 R28: the subject of one transition row, read to decide the row's
            // read as its record's; nothing is served.
            "core-authz/src/transition_scope.rs",
            // Spec p2/41: the message catalog, served whole to the caller its area admits.
            "core-authz/src/ui_messages.rs",
            "core-authz/src/users.rs",
            "core-authz/src/views.rs",
            "core-events/src/authz.rs",
            "core-events/src/invitations.rs",
            // Spec p3/03: the flow engine's run state and step log; `/api` serves the rows only
            // through the `flow-runs` and `flow-run-steps` collections (`MANAGE_WORKFLOWS`, C15).
            // Spec p3/09 C6: an event's entry and flows, read to start its runs; nothing is served.
            "core-flow-runs/src/events.rs",
            // Kn-dev spec p9/06 R23, R24: a fan-out pages the type's node ids and checks the tick's
            // runs by node; nothing is served.
            "core-flow-runs/src/job.rs",
            // Kn-dev spec p4/04 C10: the module task rows; `/api` serves a task as the `module-tasks`
            // resource, which holds the module's output and no record field.
            "core-flow-runs/src/module_tasks.rs",
            // Spec p3/07 C3: a collection's record flows, read to start their runs; nothing is
            // served.
            "core-flow-runs/src/records.rs",
            "core-flow-runs/src/signals.rs",
            "core-flow-runs/src/store.rs",
            // Kn-dev spec p10/09 R37: the id prefixes of the collections an event names, for its run's
            // input; no record field.
            "core-flow-runs/src/wire_input.rs",
            // Kn-dev spec p9/02: a user's live assignments (`/api/me/org-assignments` serves the
            // caller's own, ids and names only) and the binding's liveness checks.
            "core-identity-data/src/assignments.rs",
            // Kn-dev spec p6/14 A6: the member lock of a browser enrollment and the live grant,
            // app and assignment behind its token, compared in SQL. It reads no token, password
            // or record field, and none of it is served.
            "core-identity-data/src/browser_enrollment.rs",
            // Kn-dev spec p5/11: whether a named profile may be a signup profile (its id only);
            // nothing is served.
            "core-identity-data/src/connected_apps.rs",
            "core-identity-data/src/pats.rs",
            "core-identity-data/src/security.rs",
            "core-identity-data/src/signin.rs",
            "core-identity-data/src/users.rs",
            // Spec p3/01: the scheduler, the run log and its retention; no field reaches `/api`.
            "core-jobs/src/catalog.rs",
            "core-jobs/src/hooks.rs",
            "core-jobs/src/retention/mod.rs",
            "core-jobs/src/run.rs",
            "core-jobs/src/scheduler.rs",
            // Kn-dev spec p5/02 C3: the lockout guard's count and the duplicate check's name.
            "core-metadata/src/apis.rs",
            "core-metadata/src/auth_methods.rs",
            "core-metadata/src/auto_number.rs",
            "core-metadata/src/checks.rs",
            "core-metadata/src/config.rs",
            // Kn-dev spec p10/16 R2: the save rules read the API and credential items; no field reaches `/api`.
            "core-metadata/src/connectors.rs",
            // Kn-dev spec p10/16 R26, R40: the awaited request's signal row, the flow tool's request
            // rows and the refused-delivery audit window; none serves a field through `/api`.
            "core-flow-runs/src/signals.rs",
            "kn-core/src/connectors/flow_tool.rs",
            "kn-core/src/connectors/refused.rs",
            "core-metadata/src/defined_serve.rs",
            "core-metadata/src/definitions.rs",
            "core-metadata/src/defined_sets.rs",
            "core-metadata/src/field_types.rs",
            "core-metadata/src/fields.rs",
            // Kn-dev spec p9/06 R5, R15, R16: a `runAs` user's assignment profiles and root
            // assignment, a run's stored assignment's profile; ids only, nothing served.
            "core-metadata/src/flows.rs",
            "core-metadata/src/history.rs",
            "core-metadata/src/history/data.rs",
            "core-metadata/src/loader.rs",
            "core-metadata/src/menus.rs",
            "core-metadata/src/message_templates.rs",
            // Kn-dev spec p5/06 C1: `oidc-providers`' rules read a credential's type and another
            // provider's name by issuer; they serve no field.
            "core-metadata/src/oidc_providers.rs",
            "core-metadata/src/owner_rules.rs",
            // Kn-dev spec p9/03 R24–R29: a write's placement reads the target node's row lock,
            // the master's and a reference target's `org_node_id`, and both collections' tree
            // settings; an id or a setting, never a field the caller is served.
            "core-metadata/src/placement.rs",
            "core-metadata/src/provenance.rs",
            // Kn-dev spec p4/13 C5: the member-quota write checks read the collection's definition
            // row and its active quotas; they serve no field.
            "core-metadata/src/quota/member.rs",
            // Kn-dev spec p8/25 R7, R9, R15: the composer, the count and the assignee's state.
            "core-metadata/src/record_entry_rules.rs",
            "core-metadata/src/reset.rs",
            "core-metadata/src/rollups.rs",
            "core-metadata/src/search_index.rs",
            // Kn-dev spec ops/tenant-provisioning A5: a shared package row is copied into its tenant
            // inside the write that edits it; the file serves no field.
            "core-metadata/src/shared_rows.rs",
            "core-metadata/src/store.rs",
            "core-metadata/src/tombstone.rs",
            "core-metadata/src/touch.rs",
            "core-metadata/src/unique_constraints.rs",
            // Spec p4/02 C2: the module signing key rows, a platform table no `/api` route serves.
            // Kn-dev spec p4/03 C1, C22: the installs, applies and notices; `/api` serves them only
            // through the `tenant-modules` and `tenant-module-applies` collections' generic
            // reads.
            // Kn-dev spec p4/04 C28, C31: the breaker's rows, and the computed `health` and
            // `resolvedSettings` of `tenant-modules`: the install's own state, no record field.
            // Kn-dev spec p4/04 C3, C7: the run's actor type, profile and source for an action call.
            "core-modules/src/actions.rs",
            // Kn-dev spec p5/08 C4, C13, C15: the grant catalog, the apps naming a dropped row and
            // the internal read's rows (no `permissions`, no secret); `/api` serves none of them.
            "core-modules/src/connected_apps.rs",
            // Kn-dev spec p4/05 C3, C20: an install's subscription rows and a package's own
            // `event-types` rows' owners and triggers; `/api` serves no field of a record here.
            "core-modules/src/contributors/event_types.rs",
            "core-modules/src/contributors/subscriptions.rs",
            // Kn-dev spec p4/05 C16–C18, C22: a dead letter's install, key and stored message
            // (`/api` serves the rows only through `tenant-module-dead-letters`), the deliveries'
            // admission row, and a publish's catalog entry and named run.
            "core-modules/src/dead.rs",
            "core-modules/src/deliveries.rs",
            // Kn-dev spec p5/16 C3, C4: the `flow-tools` rows of direct actions (their schemas,
            // names and errors, a platform catalog of the module's own); no record field.
            "core-modules/src/direct.rs",
            // Kn-dev spec p4/13 C1 and C3: the writer's module by its principal, and the count and
            // delete of a provider's `user-entitlements` rows at uninstall; nothing is served.
            "core-modules/src/entitlements.rs",
            "core-modules/src/publish.rs",
            // Kn-dev spec p6/08 C16: the upsert of a registered version's derived quota
            // definitions and the owner of a key it would take; platform setting definitions,
            // never a record field.
            "core-modules/src/quotas.rs",
            "core-modules/src/health.rs",
            "core-modules/src/health_api.rs",
            "core-modules/src/installs/store.rs",
            "core-modules/src/keys.rs",
            // Spec p4/01 C15: the module stores; `/api` serves a version only as the
            // `module-versions` resource, which holds no tenant record field.
            // Kn-dev spec p4/06 C7: an install's derived routes, never a field of a record.
            "core-modules/src/routes.rs",
            "core-modules/src/store.rs",
            // Kn-dev spec p4/03 C27: whether a delete step's collection holds records or history;
            // a yes or no, never a row.
            "core-modules/src/uninstall.rs",
            // Kn-dev spec p9/01 C3, C4: the closure table's rows (written beside a node write,
            // read for a cycle, the depth cap and `effectively_suspended`) and the root's insert;
            // `/api` serves nodes only as `org-nodes` records, and `org_node_closure` is no
            // collection.
            // Kn-dev spec p9/02: the `org-assignments` hooks' own rows (the user's status, the
            // node's liveness, the PATs a suspend or delete revokes, the root writer) and the node
            // events' cutoff stamp and PAT batches; `/api` serves assignments only as
            // `org-assignments` records.
            "core-org-tree/src/assignments.rs",
            "core-org-tree/src/closure.rs",
            // Kn-dev spec p9/06 R3, R14: the hop check's liveness reads (node, ancestors,
            // assignment, user) and `runAs`'s covering assignment; ids and statuses only, nothing
            // served.
            "core-org-tree/src/hop.rs",
            // Kn-dev spec p9/12 R23, R24, R57: the offboarding row, the frozen neighbours and the
            // node's status by id, and the compare-and-set of a step; ids and statuses only.
            "core-org-tree/src/lifecycle.rs",
            // Kn-dev spec p9/03 R20, R30: the binding's reach (closure ids, never a record) and
            // the node guard's dependants (each node collection's ids at the node, served only as
            // `meta.dependants` keys to a caller deleting the node).
            "core-org-tree/src/lib.rs",
            "core-org-tree/src/node_events.rs",
            "core-org-tree/src/records.rs",
            "core-org-tree/src/root.rs",
            // Kn-dev spec p9/12 R2, R5: a template's seed collections' tree scope and its admin
            // profile's flags, read in the template save's transaction.
            "core-org-tree/src/templates.rs",
            // Kn-dev spec p9/06 R38: the emitter's reach probe of an event's node (closure ids).
            "core-outbox/src/lib.rs",
            "core-query/src/engine.rs",
            "core-search/src/api.rs",
            "core-search/src/backend.rs",
            "core-search/src/consumer.rs",
            "core-search/src/database.rs",
            "core-search/src/indexer.rs",
            "core-search/src/jobs.rs",
            "core-settings/src/hooks.rs",
            "core-settings/src/layers.rs",
            // Kn-dev spec p9/08: the node-value delete guards and the caller's node path.
            "core-settings/src/node_guards.rs",
            "core-settings/src/nodes.rs",
            "core-settings/src/quota.rs",
            "core-settings/src/service.rs",
            "core-settings/src/tiers.rs",
            // Kn-dev spec ops/ui-portability R31: the `rich-text-ast` step reads a codec field's
            // legacy text and writes its document back, in the tenant's own transaction; it serves
            // nothing.
            "core-storage/src/codec_columns.rs",
            "core-storage/src/definition.rs",
            "core-storage/src/engine.rs",
            "core-storage/src/registry.rs",
            "core-storage/src/search.rs",
            // Kn-dev spec p9/10 R12, R18: the platform table `custom_host`, no tenant row; the
            // internal registry serves its five ids.
            "core-tenancy/src/domains/claim.rs",
            "core-tenancy/src/provision.rs",
            // P7.01: private synthetic importer readback, scoped to its PROVISIONING tenant.
            // Whether an import holds the tenant (kn-dev spec p7/03 R20).
            "core-tenancy/src/lifecycle.rs",
            "core-tenancy/src/migration.rs",
            // Kn-dev spec p7/03: the operator-only data import; it answers counts and codes only.
            "core-tenancy/src/migration/configured.rs",
            // P7.01: isolated target identity rehearsal reads its own root grants, users,
            // credentials, history and PAT receipts; no credential or record field is served.
            "core-tenancy/src/migration/identity.rs",
            // P7.01: the synthetic root transaction reconciles its own guarded setting rows.
            "core-tenancy/src/migration/password_policy.rs",
            "core-tenancy/src/registry.rs",
            // Kn-dev spec p6/03: the sandbox rows of the parent (served only through
            // `sandboxes`, whose server-only fields are `runToken` and `initiator`) and the
            // inherited keys; the provision and archive runs read their own row by its token.
            "core-tenancy/src/sandboxes.rs",
            "kn-core/src/admission/ledger.rs",
            "kn-core/src/admission/operator.rs",
            "kn-core/src/admission/recovery.rs",
            "kn-core/src/api_calls/caller.rs",
            // Kn-dev spec p10/15 R13, R17: core's view of the connected apps (active, realtime,
            // per-minute budget) loaded for the config registry; no record field is served.
            // Kn-dev spec p10/15 R9, R10: a connected app's redirect origins and the tenant's
            // effective CORS patterns, read for the item's `meta.warnings`; no record field.
            "kn-core/src/app_origin_warnings.rs",
            "kn-core/src/app_registry.rs",
            "kn-core/src/audit/capacity.rs",
            "kn-core/src/audit/intake.rs",
            "kn-core/src/audit/receipts.rs",
            "kn-core/src/audit_chain/api.rs",
            "kn-core/src/audit_chain/cli.rs",
            "kn-core/src/audit_chain/export.rs",
            "kn-core/src/audit_chain/keys.rs",
            "kn-core/src/audit_chain/platform.rs",
            "kn-core/src/audit_chain/port.rs",
            "kn-core/src/audit_chain/record.rs",
            "kn-core/src/audit_chain/retention.rs",
            "kn-core/src/audit_chain/seal.rs",
            "kn-core/src/audit_chain/verify.rs",
            "kn-core/src/audit_chain/verify_job.rs",
            "kn-core/src/audit_writer.rs",
            "kn-core/src/audit_writer/dead.rs",
            // Kn-dev spec p6/09 C9: the bulk job's own tables, its active count and the queue.
            "kn-core/src/bulk_jobs/batch.rs",
            "kn-core/src/bulk_jobs/hooks.rs",
            "kn-core/src/bulk_jobs/selection.rs",
            "kn-core/src/bulk_jobs/store.rs",
            // Kn-dev spec p10/06: the calculation run tables' own SQL, and the create, plan and route
            // reads of the run's kind, subjects and permissions, each under the caller's or owner's tx.
            "kn-core/src/calculations/create.rs",
            "kn-core/src/calculations/plan.rs",
            "kn-core/src/calculations/routes.rs",
            "kn-core/src/calculations/store.rs",
            // Kn-dev spec p9/10 R15, R16: a host's certificate and its key's vault reference
            // (platform tables); served only to kn-edge's system call.
            "kn-core/src/certificates/store.rs",
            "kn-core/src/cli.rs",
            // Spec p3/15: the git connector's push rows, save-branch ownership, the PAT re-admission
            // and the commit texts; `config-git-pushes` is served by the generic record routes.
            "kn-core/src/config_git.rs",
            "kn-core/src/config_git/connection.rs",
            "kn-core/src/config_git/push.rs",
            "kn-core/src/config_git/store.rs",
            // Kn-dev spec p10/16: the connector request store and the inbound decision (system collections).
            // Spec p10/16: the attempt, poll, expiry and retention jobs, the token store, the
            // inbound registry and the connector loader read `connector*` tables, config and logs
            // no caller reads through them; each answer is the allowlisted record (R17).
            "kn-core/src/connectors/flow_tool.rs",
            "kn-core/src/connectors/inbound.rs",
            "kn-core/src/connectors/jobs.rs",
            "kn-core/src/connectors/oauth2.rs",
            "kn-core/src/connectors/receiver.rs",
            "kn-core/src/connectors/refused.rs",
            "kn-core/src/connectors/registry.rs",
            "kn-core/src/connectors/runtime.rs",
            "kn-core/src/connectors/store.rs",
            // Kn-dev spec p6/12 C22–C24, C27, Generate steps 8 and 9: the document tables (no
            // collection maps them); every route checks C24 before it answers a row.
            "kn-core/src/documents/store.rs",
            // Kn-dev spec p6/17: the form tables (no collection maps them); every route checks R28
            // before it answers a row. `resolve` reads one reference column of the signer path (R9);
            // `protection::documents` counts and rewraps sealed columns, never opens one for a caller.
            "kn-core/src/form_documents/store.rs",
            "kn-core/src/form_documents/resolve.rs",
            "kn-core/src/protection/documents.rs",
            // Kn-dev spec p10/07 R16, R17: the snapshot tables (no collection maps their
            // columns); `data_snapshots::read` checks the row's visibility and re-reads every
            // item as the caller before it serves content.
            "kn-core/src/data_snapshots/store.rs",
            // Kn-dev spec p9/10: the server columns of `org_node_domain` (the proof, the check
            // clock, the mirrored certificate) and its check log; `org-node-domains` serves only
            // its computed `verification`, `routing` and `certificate`, and the token never.
            "kn-core/src/domains/store.rs",
            "kn-core/src/edge.rs",
            "kn-core/src/edge/internal.rs",
            // Kn-dev spec p10/14 R38-R58: the impersonation checks read the grant, the target's
            // status and type and the assignments; they answer a verdict, never a record field.
            "kn-core/src/federation/impersonation.rs",
            // Kn-dev spec p5/06 C4: the discovery cooldown (`oidc_provider_state`, no collection)
            // and the job's lock of the provider's issuer; the result is written through the
            // pipeline.
            "kn-core/src/federation.rs",
            "kn-core/src/federation/job.rs",
            // Kn-dev spec p5/07: the provider row, the receipt and the stored user of a JIT
            // provisioning, all in the URL's tenant; the route answers no `/api` field.
            "kn-core/src/federation/provision.rs",
            // Kn-dev spec p5/11: kn-identity's portal signups read the app's signup profile, the
            // user by email and the user's last version; the routes answer ids and the subject
            // generation only.
            "kn-core/src/internal/portal_signups.rs",
            // Kn-dev spec p9/12 R36: the purged-record ledger of a live export, which answers
            // record access for a purged record (ids only).
            "kn-core/src/internal/record_access.rs",
            // P6/15: isolated receipt identities, policy heads and compensation history digest.
            // Every parent read and media mutation uses the normal record gate and pipeline.
            "kn-core/src/internal/public_media/mod.rs",
            "kn-core/src/internal/public_media/store.rs",
            // Kn-dev spec p10/12 R12: the model call reads the prompt and the model rows it runs
            // and counts the run tree's calls; its answer is a model's text, never a record field.
            "kn-core/src/llm/client.rs",
            // Kn-dev spec p10/12 R27: the flow worker reads its admitted model result and the
            // attached approval decision for the pending step.
            "kn-core/src/llm/review.rs",
            // Kn-dev spec p9/02 C8: migrate reads each tenant's users without a root assignment
            // and its unbound PATs; it serves no record field.
            "kn-core/src/migrate/org_tree.rs",
            // Kn-dev spec p8/45 R20: migrate reads each tenant's document and form templates to
            // rewrite their formats; it serves no record field.
            "kn-core/src/migrate/value_formats.rs",
            // Kn-dev spec p4/16 C7, C8: migrate's rewrite of retired module placements and its
            // delete of a module's `components` rows, per tenant; it serves no record field.
            "kn-core/src/migrate/retired_module_ui.rs",
            // Kn-dev spec p4/05 C6, C10, C16: the subscription rows the fan-out matches, the
            // installs the supervisor keeps durables for and a delivery's dead-letter insert;
            // none serves a record field.
            "kn-core/src/module_deliveries.rs",
            "kn-core/src/module_fanout.rs",
            // Spec p4/02 C3, C4: the key list and the rotation lock; neither serves a record field.
            "kn-core/src/module_signing.rs",
            // Kn-dev spec p8/06 R9–R12: the `operation_plan` table, which is no system collection
            // and serves no record field; its routes render the plan resource themselves.
            "kn-core/src/operation_plans/store.rs",
            // Kn-dev spec p9/12 R17, R41: the subtree's unfinished runs and bulk jobs by id and
            // node, and their contexts, read in the end-work batch's transaction.
            // Kn-dev spec p9/12 R39: the purge's blockers, counts of references into the
            // subtree and its domains' ids; no record field is served.
            "kn-core/src/org_lifecycle/blockers.rs",
            // Kn-dev spec p9/12 R35, R37: the export's own parts and the offboarding row, served
            // only to its requester.
            "kn-core/src/org_lifecycle/download.rs",
            "kn-core/src/org_lifecycle/end_work.rs",
            // Kn-dev spec p9/12 R37: the offboarding rows due for expiry and the ledger's ids.
            "kn-core/src/org_lifecycle/erase.rs",
            // Kn-dev spec p9/12 R30–R34: the ids and counts a page reads under the root label
            // (records themselves go through the record entry as the requester), and the parts.
            "kn-core/src/org_lifecycle/export.rs",
            // Kn-dev spec p9/12 R22, R23: the requester's root assignment id for a start, read in
            // the start's transaction.
            "kn-core/src/org_lifecycle/offboardings.rs",
            // Kn-dev spec p9/12 R8, R12: the template row `FOR SHARE` and its admin profile's id,
            // read in the provision's transaction.
            "kn-core/src/org_lifecycle/provision.rs",
            // Kn-dev spec p9/12 R40–R51: the purge's ids at the subtree (records, assignments,
            // users, nodes) and its offboarding row, read under its root label; it serves nothing.
            "kn-core/src/org_lifecycle/purge.rs",
            // Kn-dev spec p9/12 R20: a template's id by name and the root run's `actor_source`,
            // read in the step's transaction; neither serves a record field.
            "kn-core/src/org_lifecycle/tools.rs",
            "kn-core/src/protection.rs",
            "kn-core/src/protection/keys.rs",
            "kn-core/src/quota.rs",
            // Kn-dev spec p8/25 R6: the ids of the records that have entries.
            "kn-core/src/record_entries.rs",
            // Kn-dev spec p3/11 C15: `approval.submit` resolves a process name to its id; the
            // answer is only the id the request names.
            "kn-core/src/record_tools.rs",
            "kn-core/src/record_tools/audit_record.rs",
            // Kn-dev spec p4/16 C4: migrate deletes the stored values of the retired
            // `modules.ui.*` settings; it serves no record field.
            "kn-core/src/settings.rs",
            "kn-core/src/startup.rs",
            // Kn-dev spec p4/06 C9: migrate's warning reads each `ui-routes` row's name and path.
            "kn-core/src/tenancy.rs",
            // Spec p3/15 C1: the `vault-connected` delete guard reads the tenant's setting values.
            "kn-core/src/vault.rs",
            // Spec p3/05: the vault's side tables, which no collection maps and no `/api` read serves.
            // The capability reads `platform_credential` (no tenant field); `platform` is the
            // platform admin's own CRUD over the platform tables (C11), which hold no tenant field.
            "kn-core/src/vault/capability.rs",
            // Kn-dev spec p8/02 R52: the `apns` platform credential bound to an app id (no tenant
            // field), opened for kn-notify's APNs send (`notify.apns`).
            "kn-core/src/vault/apns.rs",
            // Kn-dev spec p10/13 R40: the `fcm-service-account` platform credential bound to an app
            // id (no tenant field), opened for kn-notify's FCM send (`notify.fcm`).
            "kn-core/src/vault/fcm.rs",
            // Spec p3/15 C12: the `config.git` capability and its read windows.
            "kn-core/src/vault/config_git.rs",
            // Kn-dev spec p5/17 C18: a distribution module's platform credential of its own type.
            "kn-core/src/vault/module_platform.rs",
            // Kn-dev spec p4/04 C24: the credential a module's consent lists, opened for its install.
            "kn-core/src/vault/module_read.rs",
            // Kn-dev spec p5/06 C3: the provider row and its credential, opened for kn-identity's
            // token request (`identity.oidc-client`).
            "kn-core/src/vault/oidc_client.rs",
            "kn-core/src/vault/platform.rs",
            // Kn-dev spec p5/12 C7: the tenant credential `notify.relay.credential` names, opened
            // for kn-notify's relay login.
            "kn-core/src/vault/relay.rs",
            // Kn-dev spec p6/14 R1, R7: tenant-scoped public connected-app redirect metadata
            // and the app-bound VAPID credential id/name/properties. The audited capability
            // returns current public key metadata to its own app or opens the exact delivery
            // key version internally. No connected-app secret or record field is served.
            "kn-core/src/vault/web_push.rs",
            // Kn-dev spec p6/14 A1-A8: the enrollment authority: its receipts (nonce, commitment,
            // expiry), the database clock, the tenant's routability and the push service policy.
            // Its answer is the member's own device, never subscription material.
            "kn-core/src/vault/web_enrollment.rs",
            // Kn-dev spec p6/14 R2/R3/R7: the existing notification device registry, exact
            // tenant/member/app and enrollment revision, protected opaque envelope and DEK
            // count. No browser subscription material leaves this storage owner.
            "kn-core/src/vault/web_push_store.rs",
            "kn-core/src/vault/store.rs",
            // Spec p3/14: the receiver's registry reads each active webhook flow's name and
            // trigger into memory to route deliveries; it answers no field to anyone.
            "kn-core/src/webhooks.rs",
            // Kn-dev spec p4/11: the wasm contributor's `module_wasm_binding` rows and the ids of
            // the collections they bind; the runtime's read of an install's principal status and
            // its probe of the write's transaction after a failed read. Nothing is served.
            "core-modules/src/contributors/wasm.rs",
            "kn-core/src/extensions.rs",
            "kn-core/src/extensions/reads.rs",
        ])
    );
}

/// Kn-dev spec p5/15 C7 (d): an apply hook on a type opened to a delegated caller decides on the
/// permissions pinned at admission (the meet), never on the caller's own profile. The production
/// sources that read a user's raw profile are this list; of those, the only apply hook is
/// `author.rs`, and it reads the pinned evidence first. `run_as.rs` compares the writer's own
/// profile and is exempt: a delegated flow is saved inactive (C10), and activation is the
/// person's own write, which re-runs the run-as check on that person's profile.
#[test]
fn apply_hooks_on_opened_types_read_the_pinned_principal() {
    assert_eq!(
        users_of(&["= u.profile_id"]),
        set(&[
            // Kn-dev spec p10/17 R42: the analytics declaration's readability check. A delegated or
            // pinned write holds nothing there (it publishes no `pii` or `sensitive` column), so it
            // never decides on the caller's raw profile.
            "core-analytics/src/rules.rs",
            "core-authz/src/author.rs",
            "core-authz/src/records.rs",
            "core-authz/src/views.rs",
            "core-identity-data/src/signin.rs",
            "kn-core/src/federation/provision.rs",
        ]),
        "a new raw-profile read: an apply hook must read pinned_permissions instead",
    );
    let author = sources()
        .into_iter()
        .find(|(relative, _)| relative == "core-authz/src/author.rs")
        .map(|(_, text)| text)
        .unwrap();
    let held = author.split("async fn held(").nth(1).unwrap();
    let pinned = held.find("pinned_permissions()").unwrap();
    let delegated = held.find("is_delegated_write(context)").unwrap();
    let raw = held.find("held_by(").unwrap();
    assert!(
        pinned < delegated && delegated < raw,
        "author.rs decides on the pinned meet first"
    );
    assert!(
        users_of(&["pinned_permissions()"]).contains("core-authz/src/trigger_permission.rs"),
        "trigger_permission.rs decides on the pinned permissions",
    );
}
