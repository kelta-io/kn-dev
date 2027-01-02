//! Kn-dev spec p5/01 C11: the two-sided decision, on compiled bundles.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};

use core_identity_data::me::{Delegation, MANAGE_TENANTS, Principal};
use kn_db::TenantId;
use uuid::Uuid;

use super::*;
use crate::access::{Action, CatalogEntry, CollectionAccess, Crud, Visibility};
use crate::compiler::{CollectionInput, Compiled, Decision, Input, OwnerRule, ProfileInput, Subject};
use crate::field_access::FieldAccess;
use crate::snapshot::Generation;
use core_model::OwnerScope;

fn crud(create: bool, read: bool, edit: bool, delete: bool) -> Crud {
    Crud {
        create,
        read,
        edit,
        delete,
    }
}

fn profile(permissions: &[&str], objects: &[(Uuid, Crud)]) -> ProfileInput {
    ProfileInput {
        permissions: permissions.iter().map(|name| (*name).to_owned()).collect(),
        objects: objects.iter().copied().collect(),
        ..ProfileInput::default()
    }
}

fn collection(id: Uuid, owner: Option<OwnerRule>) -> CollectionInput {
    CollectionInput {
        id,
        access: CollectionAccess {
            name: format!("items_{}", id.simple()),
            system: false,
            read_only: false,
            read_permission: None,
            write_permission: None,
            create_permission: None,
            writers: None,
        },
        owner,
        config: false,
        closed: false,
    }
}

fn input(collections: Vec<CollectionInput>, profiles: BTreeMap<Uuid, ProfileInput>) -> Input {
    Input {
        tenant: TenantId::generate(),
        generation: Generation::new(1).unwrap(),
        profiles,
        catalog: [
            ("VIEW_ALL_DATA", BTreeSet::from([Action::Read])),
            ("API_ACCESS", BTreeSet::new()),
            ("VIEW_SETUP", BTreeSet::new()),
            ("MANAGE_WORKFLOWS", BTreeSet::new()),
            ("MANAGE_USERS", BTreeSet::new()),
        ]
        .into_iter()
        .map(|(name, data_actions)| CatalogEntry {
            name: name.into(),
            platform_only: false,
            data_actions,
            copies: Vec::new(),
        })
        .collect(),
        collections,
        fields: BTreeMap::new(),
        field_rows: Vec::new(),
        guest_profile: None,
        module_routes: Vec::new(),
    }
}

fn caller(tenant: TenantId, profile: Uuid, delegation: Option<Uuid>) -> Principal {
    Principal {
        tenant_id: tenant,
        user_id: Uuid::now_v7(),
        email: Some("caller@example.test".into()),
        user_type: "INTERNAL".into(),
        status: "ACTIVE".into(),
        status_changed_at: jiff::Timestamp::UNIX_EPOCH,
        retired_at: None,
        email_verified_at: None,
        profile_id: Some(profile),
        profile_name: None,
        display_name: "Caller".into(),
        system_permissions: BTreeMap::new(),
        platform_admin: false,
        delegation: delegation.map(|profile_id| Delegation {
            principal_id: Uuid::now_v7(),
            profile_id,
        }),
        read_only_system: std::collections::BTreeSet::new(),
        read_intent: false,
        staff: None,
        credential: None,
        assignment: None,
    }
}

/// C11: a collection action and a held permission need both sides: the caller's grant and the
/// delegation profile's. `API_ACCESS` always holds on the delegation side.
#[test]
fn both_sides_must_permit_a_route_and_an_action() {
    let id = Uuid::now_v7();
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        vec![collection(id, None)],
        BTreeMap::from([
            (
                own,
                profile(
                    &["API_ACCESS", "VIEW_SETUP", "MANAGE_WORKFLOWS"],
                    &[(id, crud(true, true, false, true))],
                ),
            ),
            (
                delegated,
                profile(&["VIEW_SETUP"], &[(id, crud(false, true, true, true))]),
            ),
        ]),
    );
    let compiled = Compiled::compile(&input).unwrap();
    let alone = caller(input.tenant, own, None);
    let acting = caller(input.tenant, own, Some(delegated));
    let decide =
        |principal: &Principal, action| compiled.decide(Subject::User(principal), id, action).unwrap().allows();
    // The caller alone: create, read and delete.
    assert!(decide(&alone, Action::Create) && decide(&alone, Action::Read) && !decide(&alone, Action::Edit));
    // Delegated: only what both grant. Create is the caller's alone; edit the module's alone.
    assert!(!decide(&acting, Action::Create), "the delegation side lacks create");
    assert!(decide(&acting, Action::Read));
    assert!(!decide(&acting, Action::Edit), "the caller lacks edit");
    assert!(decide(&acting, Action::Delete));
    assert_eq!(
        held(&input, &acting),
        BTreeSet::from(["API_ACCESS".to_owned(), "VIEW_SETUP".to_owned()]),
        "MANAGE_WORKFLOWS is the caller's alone; API_ACCESS always holds on the delegation side"
    );
    assert!(holds(&input, &acting, "VIEW_SETUP") && !holds(&input, &acting, "MANAGE_WORKFLOWS"));
    // The admission's own intersection agrees.
    let caller_held: BTreeMap<String, bool> = ["API_ACCESS", "VIEW_SETUP", "MANAGE_WORKFLOWS"]
        .iter()
        .map(|name| ((*name).to_owned(), true))
        .collect();
    let intersected = crate::principal::intersect(&caller_held, &BTreeSet::from(["VIEW_SETUP".to_owned()]));
    assert_eq!(
        intersected.keys().cloned().collect::<BTreeSet<_>>(),
        held(&input, &acting)
    );
}

fn owned(reads: bool) -> OwnerRule {
    OwnerRule {
        field: "createdBy".into(),
        scope: OwnerScope::All,
        reads,
        ownerless_readable: false,
        custodians: BTreeSet::new(),
    }
}

/// C11: on an owner-scoped collection the row predicate is the caller's, conjoined with the
/// delegation side's grant of the action: a grant the module lacks denies every row.
#[test]
fn row_predicates_are_conjoined() {
    let id = Uuid::now_v7();
    let (own, reads, none) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        vec![collection(id, Some(owned(true)))],
        BTreeMap::from([
            (own, profile(&[], &[(id, crud(true, true, true, true))])),
            (reads, profile(&[], &[(id, crud(false, true, false, false))])),
            (none, profile(&[], &[])),
        ]),
    );
    let compiled = Compiled::compile(&input).unwrap();
    let acting = caller(input.tenant, own, Some(reads));
    match compiled.decide(Subject::User(&acting), id, Action::Read).unwrap() {
        Decision::Conditions(condition) => assert_eq!(condition.owner, acting.user_id, "the caller's rows"),
        other => panic!("expected the caller's owner scope, got {other:?}"),
    }
    assert_eq!(
        compiled.decide(Subject::User(&acting), id, Action::Edit).unwrap(),
        Decision::Deny
    );
    let blocked = caller(input.tenant, own, Some(none));
    assert_eq!(
        compiled.decide(Subject::User(&blocked), id, Action::Read).unwrap(),
        Decision::Deny
    );
}

/// C11: rows, owner scope and the exemptions are the caller's alone. A caller exempt by
/// `VIEW_ALL_DATA` reads every row through a module whose delegation profile only reads the
/// collection; a caller who is not reads their own, whatever the delegation profile holds.
#[test]
fn rows_and_owner_scope_are_the_callers() {
    let id = Uuid::now_v7();
    let (exempt, plain, reads) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        vec![collection(id, Some(owned(true)))],
        BTreeMap::from([
            (
                exempt,
                profile(&["VIEW_ALL_DATA"], &[(id, crud(false, true, false, false))]),
            ),
            (plain, profile(&[], &[(id, crud(false, true, false, false))])),
            (
                reads,
                profile(&["VIEW_ALL_DATA"], &[(id, crud(false, true, false, false))]),
            ),
        ]),
    );
    let compiled = Compiled::compile(&input).unwrap();
    let all = caller(input.tenant, exempt, Some(plain));
    assert!(matches!(
        compiled.decide(Subject::User(&all), id, Action::Read).unwrap(),
        Decision::All(_)
    ));
    let own = caller(input.tenant, plain, Some(reads));
    assert!(matches!(
        compiled.decide(Subject::User(&own), id, Action::Read).unwrap(),
        Decision::Conditions(_)
    ));
    assert!(
        compiled.owner_exempt(Subject::User(&all), Action::Read)
            == compiled.owner_exempt(Subject::User(&caller(input.tenant, exempt, None)), Action::Read),
        "the exemption is the caller's"
    );
}

/// C11: each field's visibility is the stricter of both sides, and a write closed by either side
/// is closed.
#[test]
fn field_visibility_is_the_stricter() {
    let own = FieldAccess::of(&[("salary", Visibility::Hidden), ("notes", Visibility::ReadOnly)]);
    let side = FieldAccess::of(&[("notes", Visibility::Hidden), ("title", Visibility::ReadOnly)]);
    let met = own.meet(&side);
    assert_eq!(met.visibility("salary"), Visibility::Hidden);
    assert_eq!(met.visibility("notes"), Visibility::Hidden);
    assert_eq!(met.visibility("title"), Visibility::ReadOnly);
    assert_eq!(met.visibility("name"), Visibility::Visible);
    assert_eq!(met, side.meet(&own), "the meet is symmetric");
    assert_eq!(own.meet(&FieldAccess::default()), own, "an open side changes nothing");
}

/// C11 (B2): a delegated request is never a platform admin, whatever the caller holds.
#[test]
fn never_platform_admin() {
    let id = Uuid::now_v7();
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        vec![collection(id, None)],
        BTreeMap::from([(own, profile(&[], &[])), (delegated, profile(&[], &[]))]),
    );
    let mut acting = caller(input.tenant, own, Some(delegated));
    acting.platform_admin = true;
    assert!(!holds(&input, &acting, MANAGE_TENANTS));
    assert!(!side(&acting).unwrap().platform_admin);
    let caller_held = BTreeMap::from([(MANAGE_TENANTS.to_owned(), true), ("API_ACCESS".to_owned(), true)]);
    let delegated_held = BTreeSet::from([MANAGE_TENANTS.to_owned()]);
    assert!(!crate::principal::intersect(&caller_held, &delegated_held).contains_key(MANAGE_TENANTS));
}

/// C11: guest admission never applies. A delegated assertion always names a user (the verifier's
/// check 11), one without `act` fails closed, and a guest's decision ignores delegation.
#[test]
fn guest_admission_never_applies() {
    let assertion = |amr, actor| kn_service::assertion::Assertion {
        tenant: Uuid::now_v7(),
        subject: Some(Uuid::now_v7()),
        amr: Some(amr),
        actor,
        read_only: false,
        issued_at: 0,
        expires_at: 0,
        credential: None,
        client_ip: None,
        host_node: None,
        web_enrollment: None,
        guest_media_admission: None,
        resource: None,
        app: None,
        binding: None,
    };
    use kn_service::assertion::Amr;
    let principal = Uuid::now_v7();
    assert_eq!(
        crate::caller::delegated_via(&assertion(Amr::Delegated, Some(principal))).unwrap(),
        Some(principal)
    );
    assert!(
        crate::caller::delegated_via(&assertion(Amr::Delegated, None)).is_err(),
        "fails closed"
    );
    assert_eq!(crate::caller::delegated_via(&assertion(Amr::Oidc, None)).unwrap(), None);
    // A guest has no principal, so there is nothing to delegate.
    let id = Uuid::now_v7();
    let mut guest_input = input(vec![collection(id, None)], BTreeMap::new());
    let guest = Uuid::now_v7();
    guest_input
        .profiles
        .insert(guest, profile(&[], &[(id, crud(false, true, false, false))]));
    guest_input.guest_profile = Some(guest);
    let compiled = Compiled::compile(&guest_input).unwrap();
    assert!(compiled.decide(Subject::Guest, id, Action::Read).unwrap().allows());
    // A delegated caller on the guest profile (no user holds it) is refused like any user.
    let on_guest = caller(guest_input.tenant, guest, Some(guest));
    assert_eq!(
        compiled.decide(Subject::User(&on_guest), id, Action::Read).unwrap(),
        Decision::Deny
    );
}

/// C11, C5: the decision reads both profiles from the compiled bundle, so a change of either
/// recompiles into the next decision; a delegation profile the bundle lacks denies.
#[test]
fn either_profile_change_recompiles() {
    let id = Uuid::now_v7();
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let read = crud(false, true, false, false);
    let build = |own_grant: Crud, delegated_grant: Option<Crud>| {
        let mut profiles = BTreeMap::from([(own, profile(&[], &[(id, own_grant)]))]);
        if let Some(grant) = delegated_grant {
            profiles.insert(delegated, profile(&[], &[(id, grant)]));
        }
        input(vec![collection(id, None)], profiles)
    };
    let reads = |input: &Input| {
        let compiled = Compiled::compile(input).unwrap();
        let acting = caller(input.tenant, own, Some(delegated));
        compiled
            .decide(Subject::User(&acting), id, Action::Read)
            .unwrap()
            .allows()
    };
    assert!(reads(&build(read, Some(read))));
    assert!(
        !reads(&build(read, Some(Crud::default()))),
        "the delegation profile narrowed"
    );
    assert!(
        !reads(&build(Crud::default(), Some(read))),
        "the caller's profile narrowed"
    );
    assert!(
        !reads(&build(read, None)),
        "a delegation profile the bundle lacks denies"
    );
}

/// A delegation profile with `userCollections` (kn-dev spec p5/14 C5) and nothing else.
fn user_collections(actions: Crud) -> ProfileInput {
    ProfileInput {
        user_collections: actions,
        ..ProfileInput::default()
    }
}

fn system_collection(id: Uuid, name: &str) -> CollectionInput {
    let mut collection = collection(id, None);
    collection.access.name = name.into();
    collection.access.system = true;
    // A permission list no profile holds, so only an object grant opens it.
    collection.access.read_permission = Some(vec!["MANAGE_WORKFLOWS".into()]);
    collection.access.write_permission = Some(vec!["MANAGE_WORKFLOWS".into()]);
    collection
}

/// Kn-dev spec p5/14 C5: `userCollections` grants its actions on every user collection, a
/// collection created after the install included (the next compile sees it); the caller's side
/// still decides each one.
#[test]
fn user_collections_covers_a_new_collection() {
    let (first, later) = (Uuid::now_v7(), Uuid::now_v7());
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let caller_grants =
        |ids: &[Uuid]| -> Vec<(Uuid, Crud)> { ids.iter().map(|id| (*id, crud(true, true, true, true))).collect() };
    let before = input(
        vec![collection(first, None)],
        BTreeMap::from([
            (own, profile(&[], &caller_grants(&[first]))),
            (delegated, user_collections(crud(false, true, true, false))),
        ]),
    );
    let compiled = Compiled::compile(&before).unwrap();
    let acting = caller(before.tenant, own, Some(delegated));
    let decide =
        |compiled: &Compiled, id, action| compiled.decide(Subject::User(&acting), id, action).unwrap().allows();
    assert!(decide(&compiled, first, Action::Read) && decide(&compiled, first, Action::Edit));
    assert!(
        !decide(&compiled, first, Action::Create) && !decide(&compiled, first, Action::Delete),
        "only the declared actions"
    );
    // A collection the tenant adds later: the recompiled bundle covers it with no new consent.
    let mut after = input(
        vec![collection(first, None), collection(later, None)],
        BTreeMap::from([
            (own, profile(&[], &caller_grants(&[first, later]))),
            (delegated, user_collections(crud(false, true, true, false))),
        ]),
    );
    after.tenant = before.tenant;
    let compiled = Compiled::compile(&after).unwrap();
    assert!(decide(&compiled, later, Action::Read) && decide(&compiled, later, Action::Edit));
    assert!(!decide(&compiled, later, Action::Delete));
    // The caller still decides: a collection the caller cannot read stays closed.
    let mut narrow = after.clone();
    narrow.profiles.insert(own, profile(&[], &caller_grants(&[first])));
    let compiled = Compiled::compile(&narrow).unwrap();
    assert!(!decide(&compiled, later, Action::Read), "never beyond the caller");
    // A caller who reads every data collection by a catalog permission reaches it too.
    let mut wide = after.clone();
    wide.profiles.insert(own, profile(&["VIEW_ALL_DATA"], &[]));
    let compiled = Compiled::compile(&wide).unwrap();
    assert!(decide(&compiled, later, Action::Read) && !decide(&compiled, later, Action::Edit));
    // Without it, the delegation side grants nothing there.
    let mut without = after;
    without.profiles.insert(delegated, profile(&[], &[]));
    let compiled = Compiled::compile(&without).unwrap();
    assert!(!decide(&compiled, later, Action::Read));
}

/// Kn-dev spec p5/14 C5: `userCollections` never covers a system collection; that keeps needing
/// its own `objects` entry on the delegation side.
#[test]
fn never_a_system_collection() {
    let (users, items) = (Uuid::now_v7(), Uuid::now_v7());
    let (own, delegated, listed) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let mut with_object = user_collections(crud(true, true, true, true));
    with_object.objects.insert(users, crud(false, true, false, false));
    let input = input(
        vec![system_collection(users, "users"), collection(items, None)],
        BTreeMap::from([
            (
                own,
                profile(
                    &[],
                    &[
                        (users, crud(true, true, true, true)),
                        (items, crud(true, true, true, true)),
                    ],
                ),
            ),
            (delegated, user_collections(crud(true, true, true, true))),
            (listed, with_object),
        ]),
    );
    let compiled = Compiled::compile(&input).unwrap();
    let acting = caller(input.tenant, own, Some(delegated));
    let decide =
        |principal: &Principal, id, action| compiled.decide(Subject::User(principal), id, action).unwrap().allows();
    for action in Action::ALL {
        assert!(decide(&acting, items, action), "{action:?} on a user collection");
        assert!(!decide(&acting, users, action), "{action:?} on a system collection");
    }
    let with = caller(input.tenant, own, Some(listed));
    assert!(decide(&with, users, Action::Read), "its objects entry grants the read");
    assert!(!decide(&with, users, Action::Edit), "and nothing more");
}

/// Kn-dev spec p5/14 C5: `userCollections` makes every field `VISIBLE` on the delegation side, so
/// each field's visibility is the caller's: a field hidden or read-only for the caller stays so.
#[test]
fn caller_side_still_decides_fields() {
    // The users definition's fields, served as a user collection's (the field compile reads a
    // collection's fields from its definition).
    let files: Vec<(&str, &str)> = core_model::package::CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    let package = core_model::Package::parse(
        &files,
        &core_model::kernel::collections(),
        core_model::package::CORE_VERSION,
    )
    .unwrap();
    let registry = core_model::SystemCollectionRegistry::build(
        package,
        Vec::new(),
        &[],
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap();
    let definition = registry.get("users").unwrap().clone();
    let id = Uuid::now_v7();
    let mut data = collection(id, None);
    data.access.name = "users".into();
    let ids: BTreeMap<String, Uuid> = definition
        .fields
        .iter()
        .map(|field| (field.name().to_owned(), Uuid::now_v7()))
        .collect();
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let mut caller_profile = profile(&[], &[(id, crud(true, true, true, true))]);
    caller_profile.field_grants.insert(ids["email"], Visibility::Hidden);
    caller_profile
        .field_grants
        .insert(ids["firstName"], Visibility::ReadOnly);
    let mut input = input(
        vec![data],
        BTreeMap::from([
            (own, caller_profile),
            (delegated, user_collections(crud(false, true, true, false))),
        ]),
    );
    input.field_rows = ids
        .iter()
        .map(|(name, field)| crate::compiler::FieldRow {
            id: *field,
            collection: id,
            name: name.clone(),
            active: true,
        })
        .collect();
    let served = BTreeMap::from([(id, definition)]);
    let table = crate::field_access::compile(&mut input, &served, &BTreeMap::new()).unwrap();
    let side_fields = table.profile(delegated).unwrap();
    assert!(
        side_fields.reads("users"),
        "the delegation side reads the user collection"
    );
    assert!(
        side_fields.access("users").is_open(),
        "every field VISIBLE on the delegation side"
    );
    let acting = caller(input.tenant, own, Some(delegated));
    let met = fields(&table, &acting).unwrap();
    assert!(met.reads("users"));
    let access = met.access("users");
    assert_eq!(access.visibility("email"), Visibility::Hidden);
    assert_eq!(access.visibility("firstName"), Visibility::ReadOnly);
    assert_eq!(access.visibility("lastName"), Visibility::Visible);
    assert_eq!(
        *met,
        *table.profile(own).unwrap(),
        "the caller's own decisions, unchanged"
    );
}

/// C11: one choke point. Every raw read of a caller's profile in a source file is either the
/// delegated read itself, a read of someone who is not the request's caller, or a path a
/// delegated request never reaches; a new one fails here until it is reviewed and listed.
#[test]
fn no_raw_profile_read_for_delegated() {
    let reviewed = [
        // `signed_in`: delegates right after the read.
        "core-authz/src/caller.rs",
        // The record gate's `caller()` delegates right after the read.
        "core-authz/src/records.rs",
        // `get_principal`: the internal route reads a named user for a system caller.
        "core-authz/src/internal.rs",
        // `available`: an approver other than the writer, judged on their own.
        "core-authz/src/approvals.rs",
        // `may_export`: a queued push's requester; a delegated request queues none (C12).
        "core-authz/src/config_export.rs",
        // The approver of a destructive plan, rechecked; approving needs a session (C12).
        "core-authz/src/config_plan.rs",
        // The compiled input: the decision meets both sides in `decide` and `fields`.
        "core-authz/src/compiler.rs",
        "core-authz/src/field_access.rs",
        "core-authz/src/runtime.rs",
        // `RUN_AS`: a named run-as user, never the request's caller.
        "core-authz/src/run_as.rs",
        // The edge's guest bundle.
        "core-authz/src/tenant_edge.rs",
        // A trigger's writer without pinned permissions; a delegated write is always pinned.
        "core-authz/src/trigger_permission.rs",
        // Kn-dev spec p5/08 C13: the writer's bound on an app's `permissions`, a change that
        // needs an `oidc` session first (C3a), so a delegated request never reaches it; and
        // `covers`, a named user for kn-identity's internal read.
        "core-modules/src/connected_apps.rs",
        // `may_call_direct`: the one exception (kn-dev spec p5/16 C6). A direct action's caller
        // side is the caller's own profile, read without the intersection, and its delegation
        // side is the delegation profile's permissions or `delegatedDirectActions`.
        "core-authz/src/delegated.rs",
        // Kn-dev spec p6/03 C7: every sandbox write refuses a delegated caller first
        // (`sandboxes::session`); the provision run reads its requester, a stored user.
        "core-authz/src/sandboxes.rs",
        // Kn-dev spec p8/07 C9: `GET /internal/oauth-resources/{tenantId}` behind
        // `KN_INTERNAL_TOKEN` reads the user kn-identity names in `caller=` (its consent's
        // `callerHolds`), a named user for a system caller as `get_principal` does; no edge
        // request, delegated or not, reaches an `/internal/**` route.
        "kn-core/src/oauth_resources.rs",
        // Kn-dev spec p8/10 R5: the one named exception for the agent views. Their proof
        // statement (`views::AgentSession::admit`) reads a delegated caller's own profile for
        // `API_ACCESS` and a view's `requiredPermission`, since `offeredToAgents` is the admin's
        // consent for that view; the grant and the setup bit are `false`. `renderUiView` keeps
        // refusing a delegated request.
        "core-authz/src/agent_views.rs",
        // Kn-dev spec p10/14 R50: `GET /me` on an impersonation token names the staff actor by
        // display name; the read is the actor's own row, never a permission decision.
        "core-authz/src/api.rs",
        // P6/15: policy validation reads the compiled Guest profile and uses Subject::Guest
        // for every access decision. It never reads or authorizes the request caller.
        "core-authz/src/runtime/public_media.rs",
        // Kn-dev spec p6/14 A3: a browser enrollment's member, read under the member lock. The
        // signed enrollment proof is accepted only with `amr` `app`, so a delegated or
        // impersonated request is refused before this read (DB test `authz_it::web_push`).
        "kn-core/src/vault/web_enrollment.rs",
    ];
    let found = crate::field_access::scans::users_of(&[
        "principal::read(",
        // Kn-dev spec p9/02: the bound read, the caller's profile from its assignment.
        "principal::read_bound(",
        "input.profiles.get(",
        "bundle.input.profiles.get(",
        "bundle.fields.profile(",
        "self.profiles.get(",
    ]);
    assert!(
        found.contains("core-authz/src/caller.rs"),
        "the scan reads the sources: {found:?}"
    );
    let unreviewed: Vec<&String> = found.iter().filter(|path| !reviewed.contains(&path.as_str())).collect();
    // Kn-dev spec p8/10 K3, R5: the shell's render still refuses a delegated request, and the
    // agent reads take the grant as false for one.
    let source = |file: &str| std::fs::read_to_string(format!("{}/src/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    assert!(
        source("views.rs").contains("if caller.principal.delegation.is_some() {\n        return Err(not_found());")
    );
    assert!(source("views.rs").contains("let granted = observation.granted && !delegated;"));
    assert!(source("agent_views.rs").contains("let delegated = caller.principal.delegation.is_some();"));
    assert!(
        unreviewed.is_empty(),
        "review each raw profile read for delegated requests: {unreviewed:?}"
    );
}

/// Kn-dev spec p5/15 C7 (c): the types each delegated refusal covers are one constant, which the
/// record gate, the config plan and the types list read. `setting-values` and `apis` (kn-dev spec
/// p6/10 C15) are refused on every path; the profile-proof types only on the record routes.
#[test]
fn one_refused_types_constant() {
    assert_eq!(REFUSED_TYPES, &["setting-values", "apis"]);
    assert_eq!(PROFILE_PROOF_TYPES, &["ui-views", "ui-slot-assignments"]);
    for name in REFUSED_TYPES.iter().chain(PROFILE_PROOF_TYPES) {
        assert!(record_route_refuses(name), "{name}");
    }
    assert!(!record_route_refuses("ui-routes"));
    assert!(!record_route_refuses("collections"));
    // Each reader names the constant, never its own list.
    let source = |file: &str| std::fs::read_to_string(format!("{}/src/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    assert!(source("records.rs").contains("delegated::record_route_refuses(collection)"));
    assert!(source("config_plan.rs").contains("delegated::REFUSED_TYPES"));
    assert!(source("config_api.rs").contains("delegated::REFUSED_TYPES"));
}

/// Kn-dev spec p5/15 C9: the draft types are one list, read by the hook's binding, the plan's
/// activation rule and its deactivation rule.
#[test]
fn draft_types_are_one_list() {
    assert_eq!(
        DRAFT_TYPES,
        &[core_metadata::flows::FLOWS, "scheduled-jobs", "form-templates"]
    );
    let wiring = std::fs::read_to_string(format!("{}/../kn-core/src/wiring.rs", env!("CARGO_MANIFEST_DIR"))).unwrap();
    assert!(wiring.contains("DelegatedDraft::bind(builder, core_authz::delegated::DRAFT_TYPES)"));
    let plan = std::fs::read_to_string(format!("{}/src/config_plan.rs", env!("CARGO_MANIFEST_DIR"))).unwrap();
    assert!(
        plan.matches("delegated::DRAFT_TYPES").count() >= 2,
        "activation and deactivation read the list"
    );
}

/// A delegation profile with `delegatedDirectActions` (kn-dev spec p5/16 C6) over `catalog`'s
/// grantable names, and nothing else, as the loader builds it.
fn direct_actions(granted: &[&str]) -> ProfileInput {
    ProfileInput {
        direct_actions: granted.iter().map(|name| (*name).to_owned()).collect(),
        ..ProfileInput::default()
    }
}

const ACTION_PERMISSION: &str = "ACME_ASSIST__USE";

/// Kn-dev spec p5/16 C6: `delegatedDirectActions` passes the delegation side of a direct action's
/// permission check, and only that: the same permission is not held for a route, a setting or a
/// data action.
#[test]
fn direct_actions_pass_only_direct_permission_checks() {
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        Vec::new(),
        BTreeMap::from([
            (own, profile(&["API_ACCESS", ACTION_PERMISSION], &[])),
            (delegated, direct_actions(&[ACTION_PERMISSION])),
        ]),
    );
    let acting = caller(input.tenant, own, Some(delegated));
    assert!(may_call_direct(&input, &acting, ACTION_PERMISSION));
    assert!(!holds(&input, &acting, ACTION_PERMISSION), "not a held permission");
    assert!(!held(&input, &acting).contains(ACTION_PERMISSION));
    // Without the grant, the delegation side refuses.
    let bare = input_with(&input, delegated, ProfileInput::default());
    assert!(!may_call_direct(&bare, &acting, ACTION_PERMISSION));
    // A delegation profile that holds the permission itself passes too.
    let held_there = input_with(&input, delegated, profile(&[ACTION_PERMISSION], &[]));
    assert!(may_call_direct(&held_there, &acting, ACTION_PERMISSION));
    // A request that is not delegated needs the caller's permission only.
    let direct = caller(input.tenant, own, None);
    assert!(may_call_direct(&input, &direct, ACTION_PERMISSION));
}

fn input_with(input: &Input, id: Uuid, profile: ProfileInput) -> Input {
    let mut changed = input.clone();
    changed.profiles.insert(id, profile);
    changed
}

/// Kn-dev spec p5/16 C6: the caller's side still needs the action's permission, read from the
/// caller's own profile, whatever the delegation side grants.
#[test]
fn caller_side_still_needs_the_permission() {
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        Vec::new(),
        BTreeMap::from([
            (own, profile(&["API_ACCESS"], &[])),
            (delegated, profile(&[ACTION_PERMISSION], &[])),
        ]),
    );
    let mut with_grant = input.clone();
    with_grant
        .profiles
        .get_mut(&delegated)
        .unwrap()
        .direct_actions
        .insert(ACTION_PERMISSION.to_owned());
    for input in [&input, &with_grant] {
        assert!(!may_call_direct(
            input,
            &caller(input.tenant, own, Some(delegated)),
            ACTION_PERMISSION
        ));
        assert!(!may_call_direct(
            input,
            &caller(input.tenant, own, None),
            ACTION_PERMISSION
        ));
    }
    // No profile at all refuses.
    let mut nobody = caller(input.tenant, own, None);
    nobody.profile_id = None;
    assert!(!may_call_direct(&input, &nobody, ACTION_PERMISSION));
}

/// Kn-dev spec p5/16 C6: `delegatedDirectActions` passes no flow's module task. A run's identity
/// is checked with the held permissions (spec p4/04 C7, the run's two sides per spec p5/01 C21),
/// which never hold it; and the delegation side read as a profile holds nothing.
#[test]
fn not_a_flow_module_task() {
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        Vec::new(),
        BTreeMap::from([
            (own, profile(&["API_ACCESS", ACTION_PERMISSION], &[])),
            (delegated, direct_actions(&[ACTION_PERMISSION])),
        ]),
    );
    let acting = caller(input.tenant, own, Some(delegated));
    assert!(!holds(&input, &acting, ACTION_PERMISSION));
    let side = side(&acting).unwrap();
    assert!(
        !holds(&input, &side, ACTION_PERMISSION),
        "the delegation side alone holds nothing"
    );
    assert!(input.profiles[&delegated].permissions.is_empty());
}

/// Kn-dev spec p5/16 C6: a permission whose `delegationGrantable` is false, a `platformOnly` one
/// and `MANAGE_TENANTS` never pass through `delegatedDirectActions`.
#[test]
fn direct_actions_never_pass_non_grantable() {
    let entry = |name: &str, platform_only: bool| CatalogEntry {
        name: name.into(),
        platform_only,
        data_actions: BTreeSet::new(),
        copies: Vec::new(),
    };
    let catalog = [
        entry(ACTION_PERMISSION, false),
        entry("ACME_ASSIST__ADMIN", false),
        entry("ACME_ASSIST__PLATFORM", true),
        entry(MANAGE_TENANTS, false),
    ];
    let not_delegable = BTreeSet::from(["ACME_ASSIST__ADMIN".to_owned()]);
    let grants = direct_action_grants(&catalog, &not_delegable);
    assert_eq!(grants, BTreeSet::from([ACTION_PERMISSION.to_owned()]));

    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let every = [
        "API_ACCESS",
        ACTION_PERMISSION,
        "ACME_ASSIST__ADMIN",
        "ACME_ASSIST__PLATFORM",
        MANAGE_TENANTS,
    ];
    let input = input(
        Vec::new(),
        BTreeMap::from([
            (own, profile(&every, &[])),
            (
                delegated,
                ProfileInput {
                    direct_actions: grants,
                    ..ProfileInput::default()
                },
            ),
        ]),
    );
    let acting = caller(input.tenant, own, Some(delegated));
    assert!(may_call_direct(&input, &acting, ACTION_PERMISSION));
    for name in ["ACME_ASSIST__ADMIN", "ACME_ASSIST__PLATFORM", MANAGE_TENANTS] {
        assert!(!may_call_direct(&input, &acting, name), "{name}");
    }
    let mut admin = caller(input.tenant, own, None);
    admin.platform_admin = true;
    assert!(
        !may_call_direct(&input, &admin, MANAGE_TENANTS),
        "no profile holds MANAGE_TENANTS"
    );
}

/// Kn-dev spec p5/16 C6: `delegatedDirectActions` never enters the delegation profile's
/// `permissions`: the delegation rule's withholding leaves it apart, and the compiled bundle's
/// permission names are the profile's own.
#[test]
fn direct_actions_never_enter_permissions() {
    let mut delegation = direct_actions(&[ACTION_PERMISSION, "VIEW_SETUP"]);
    let not_delegable = BTreeSet::new();
    crate::service_grants::Grantable::delegation(&not_delegable).withhold(&mut delegation);
    assert!(delegation.permissions.is_empty());
    assert_eq!(delegation.direct_actions.len(), 2);

    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        Vec::new(),
        BTreeMap::from([
            (own, profile(&["API_ACCESS", "VIEW_SETUP"], &[])),
            (delegated, delegation),
        ]),
    );
    let acting = caller(input.tenant, own, Some(delegated));
    assert_eq!(held(&input, &acting), BTreeSet::from(["API_ACCESS".to_owned()]));
    assert!(!holds(&input, &acting, "VIEW_SETUP"));
    assert!(Compiled::compile(&input).is_ok());
}

/// A system collection read by `MANAGE_USERS` and written by it too.
fn admin_collection(id: Uuid) -> CollectionInput {
    let mut collection = system_collection(id, "users");
    collection.access.read_permission = Some(vec!["MANAGE_USERS".into()]);
    collection.access.write_permission = Some(vec!["MANAGE_USERS".into()]);
    collection
}

fn read_only(names: &[&str]) -> ProfileInput {
    ProfileInput {
        read_only: names.iter().map(|name| (*name).to_owned()).collect(),
        ..ProfileInput::default()
    }
}

/// The principal admission builds for a caller holding `MANAGE_USERS` through a delegation profile
/// that reads it only, with the request's intent.
fn read_only_caller(tenant: TenantId, own: Uuid, delegated: Uuid, read_intent: bool) -> Principal {
    let mut principal = caller(tenant, own, Some(delegated));
    principal.read_only_system = BTreeSet::from(["MANAGE_USERS".to_owned()]);
    principal.read_intent = read_intent;
    principal
}

/// Kn-dev spec p8/06 R4: a read-only grant passes a `GET`: the principal's check, the bundle's read
/// permission and the system collection's read all pass.
#[test]
fn read_only_passes_a_get() {
    let users = Uuid::now_v7();
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        vec![admin_collection(users)],
        BTreeMap::from([
            (own, profile(&["MANAGE_USERS"], &[])),
            (delegated, read_only(&["MANAGE_USERS"])),
        ]),
    );
    let acting = read_only_caller(
        input.tenant,
        own,
        delegated,
        read_intent(&axum::http::Method::GET, "/api/users"),
    );
    assert!(acting.read_intent);
    assert!(acting.has("MANAGE_USERS"), "a read passes the principal's check");
    assert!(holds_for_read(&input, &acting, "MANAGE_USERS"));
    let compiled = Compiled::compile(&input).unwrap();
    assert!(
        compiled
            .decide(Subject::User(&acting), users, Action::Read)
            .unwrap()
            .allows()
    );
    let head = read_only_caller(
        input.tenant,
        own,
        delegated,
        read_intent(&axum::http::Method::HEAD, "/api/users"),
    );
    assert!(head.has("MANAGE_USERS"), "HEAD is a read");
}

/// Kn-dev spec p8/06 R4: a write check never passes on a read-only grant, whatever the method.
#[test]
fn read_only_never_passes_a_write_check() {
    let users = Uuid::now_v7();
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let input = input(
        vec![admin_collection(users)],
        BTreeMap::from([
            (own, profile(&["MANAGE_USERS"], &[])),
            (delegated, read_only(&["MANAGE_USERS"])),
        ]),
    );
    let acting = read_only_caller(input.tenant, own, delegated, true);
    assert!(!acting.has_write("MANAGE_USERS"), "even with read intent");
    assert!(!holds(&input, &acting, "MANAGE_USERS"), "the bundle's write check");
    assert!(
        acting.granted().all(|name| name != "MANAGE_USERS"),
        "never listed as held"
    );
    let compiled = Compiled::compile(&input).unwrap();
    for action in [Action::Create, Action::Edit, Action::Delete] {
        assert!(
            !compiled.decide(Subject::User(&acting), users, action).unwrap().allows(),
            "{action:?} needs the write permission in full"
        );
    }
    // The caller's own side holds nothing read-only: without the caller's grant there is no read.
    let mut narrow = input.clone();
    narrow.profiles.insert(own, profile(&[], &[]));
    assert!(
        !holds_for_read(&narrow, &acting, "MANAGE_USERS"),
        "never beyond the caller"
    );
    let compiled = Compiled::compile(&narrow).unwrap();
    assert!(
        !compiled
            .decide(Subject::User(&acting), users, Action::Read)
            .unwrap()
            .allows()
    );
}

/// Kn-dev spec p8/06 R4: a `POST` has read intent only on the `COMPUTE_ONLY` list; every other
/// method or path is a write.
#[test]
fn read_only_never_passes_a_post_outside_the_compute_only_list() {
    use axum::http::Method;
    for path in COMPUTE_ONLY {
        assert!(read_intent(&Method::POST, path), "{path}");
    }
    for (method, path) in [
        (Method::POST, "/api/users"),
        (Method::POST, "/api/user-invitations"),
        (Method::POST, "/api/admin/sandboxes/0193/refresh-plans"),
        (Method::POST, "/api/tenant-module-applies"),
        (Method::POST, "/api/admin/config/applies"),
        (Method::PATCH, "/api/users/0193"),
        (Method::PUT, "/api/users/0193"),
        (Method::DELETE, "/api/users/0193"),
        (Method::PATCH, "/api/admin/config/plans"),
    ] {
        assert!(!read_intent(&method, path), "{method} {path}");
        let mut principal = read_only_caller(TenantId::generate(), Uuid::now_v7(), Uuid::now_v7(), false);
        principal.read_intent = read_intent(&method, path);
        assert!(!principal.has("MANAGE_USERS"), "{method} {path} needs the full grant");
    }
}

/// Kn-dev spec p11/01 R46: checking and running a report keeps nothing, so both are on the list,
/// and nothing below them or beside them is.
#[test]
fn compute_only_paths() {
    use axum::http::Method;
    for path in [
        "/api/report-checks",
        "/api/report-previews",
        "/api/report-runs",
        "/api/report-drills",
        // Kn-dev spec p11/03 R38.
        "/api/report-drivers",
    ] {
        assert!(COMPUTE_ONLY.contains(&path), "{path}");
        assert!(read_intent(&Method::POST, path), "{path}");
        assert!(!read_intent(&Method::PATCH, path), "{path}");
        assert!(!read_intent(&Method::POST, &format!("{path}/x")), "{path}/x");
    }
    for path in [
        "/api/reports",
        "/api/report-shares",
        "/api/report-transfers",
        "/api/report-drafts",
    ] {
        assert!(!read_intent(&Method::POST, path), "{path}");
    }
}

/// Kn-dev spec p8/06 R4: a record list's `readPermission` is a read: the read-only grant opens the
/// list of a system collection and no other action on it.
#[test]
fn read_permission_of_a_record_list_is_read() {
    let users = Uuid::now_v7();
    let (own, delegated) = (Uuid::now_v7(), Uuid::now_v7());
    let mut collection = admin_collection(users);
    collection.access.write_permission = Some(vec!["MANAGE_WORKFLOWS".into()]);
    let input = input(
        vec![collection],
        BTreeMap::from([
            (own, profile(&["MANAGE_USERS", "MANAGE_WORKFLOWS"], &[])),
            (delegated, read_only(&["MANAGE_USERS", "MANAGE_WORKFLOWS"])),
        ]),
    );
    let acting = read_only_caller(input.tenant, own, delegated, true);
    let compiled = Compiled::compile(&input).unwrap();
    let decide = |action| compiled.decide(Subject::User(&acting), users, action).unwrap().allows();
    assert!(decide(Action::Read));
    assert!(
        !decide(Action::Edit),
        "a read-only name on the write list opens no write"
    );
}

/// Kn-dev spec p8/06 R4: the read-only set is read only by the sanctioned sources, so no reader
/// merges it into the full grants.
#[test]
fn no_reader_merges_the_sets() {
    let sanctioned = [
        // The admission's read and the internal principal document.
        "core-authz/src/principal.rs",
        // `read_intent`, set once in `signed_in`.
        "core-authz/src/caller.rs",
        // `holds_for_read` and `side`, which clears it.
        "core-authz/src/delegated.rs",
        // The bundle: the loader fills `ProfileInput::read_only`, the compiler reads it on a read.
        "core-authz/src/loader.rs",
        "core-authz/src/compiler.rs",
        // `/api/me/permissions`' `readOnlySystemPermissions`.
        "core-authz/src/access.rs",
        // The `Principal` type itself.
        "core-identity-data/src/me.rs",
        // R9's plan-creation gate: the one sanctioned union (drafting performs nothing).
        "kn-core/src/operation_plans/gate.rs",
        // The manifest's declared grant: its check, bound, consent and widening, and the stored
        // attribute. They write `delegatedReadOnlySystem`; no access decision reads them.
        "core-modules/src/installs/grants.rs",
        "core-modules/src/plan.rs",
        "core-modules/src/principals.rs",
    ];
    let found = crate::field_access::scans::users_of(&[
        "read_only_system",
        "profile.read_only.",
        "input.read_only",
        "grants.read_only",
    ]);
    let unsanctioned: Vec<&String> = found
        .iter()
        .filter(|path| !sanctioned.contains(&path.as_str()))
        .collect();
    assert!(
        unsanctioned.is_empty(),
        "a new reader of the read-only grants needs review: {unsanctioned:?}"
    );
}
