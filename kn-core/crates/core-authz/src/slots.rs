//! The rules of `ui-slot-assignments` (spec p2/34 R14–R16, a security path: a row decides what code
//! and which view a member's page loads).
//!
//! kn-protocol's `ui-slot-target.v1` states a target's shape, and the reference guards keep the
//! `ref`, `collection` and `profile` edges. These rules check what the shape cannot: which slot
//! takes which target, that a page's view is a record page of the row's collection, that a row of
//! area `app` names no setup code, and that a view stays usable while an active row names it.

use std::sync::Arc;

use core_metadata::hooks::{HookContext, HooksBuilder, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Actor, FieldError, WriteError};
use core_model::Collection;
use core_views::{RECORD_DETAIL, RECORD_FORM, is_record_page};
use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::{Value, json};

use crate::views::UI_VIEWS;
use core_views::portability::{self, Refusal};

/// The authors' collection.
pub const UI_SLOT_ASSIGNMENTS: &str = "ui-slot-assignments";

const COMPONENTS: &str = "components";
/// A tenant's own rows; the rest of the namespace belongs to packages.
const TENANT_PREFIX: &str = "tenant.";

const SCOPE: &str = "slotScope";
const MISMATCH: &str = "slotViewMismatch";
const SETUP_CODE: &str = "slotSetupCode";
const RENDERER_MISSING: &str = "slotRendererMissing";
const DUPLICATE: &str = "slotDuplicate";
const INACTIVE: &str = "slotTargetInactive";

/// The block a page slot's view holds at its root.
fn page_block(slot: &str) -> Option<&'static str> {
    match slot {
        "detail.page" => Some(RECORD_DETAIL),
        "form.page" => Some(RECORD_FORM),
        _ => None,
    }
}

fn shell_slot(slot: &str) -> bool {
    matches!(slot, "shell.header" | "shell.overlay")
}

fn takes_view(slot: &str) -> bool {
    !matches!(slot, "detail.actions" | "list.toolbar")
}

fn takes_component(slot: &str) -> bool {
    page_block(slot).is_none()
}

fn text<'a>(row: &'a Record, field: &str) -> Option<&'a str> {
    row.get(field).and_then(Value::as_str).filter(|value| !value.is_empty())
}

fn flag(row: &Record, field: &str, default: bool) -> bool {
    row.get(field).and_then(Value::as_bool).unwrap_or(default)
}

/// `ui-slot-assignments.area` and `ui-views.area`: any value but exactly `app` reads as setup.
fn is_app(row: &Record) -> bool {
    text(row, "area").unwrap_or("app") == "app"
}

/// Whether `value` holds, at any depth, an object that is a binding other than `$route`.
fn other_binding(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(other_binding),
        Value::Object(members) => members
            .iter()
            .any(|(name, item)| (name.starts_with('$') && name != "$route") || other_binding(item)),
        _ => false,
    }
}

fn error(field: &str, code: &str, message: &str) -> FieldError {
    FieldError::new(field, code, message.to_owned())
}

/// R15 and the shape of R16: what needs no read. Kn-dev spec p4/08 C13: module `<id>`'s own
/// package apply (`module`) also takes names under `<id>.`.
fn scope_errors(row: &Record, actor: &Actor, module: Option<&str>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    let slot = text(row, "slot").unwrap_or_default();
    let name = text(row, "name").unwrap_or_default();
    if matches!(actor, Actor::User { .. } | Actor::PlatformAdmin { .. })
        && !name.starts_with(TENANT_PREFIX)
        && !crate::routes::module_name(name, module)
    {
        errors.push(error(
            "name",
            "VALIDATION_FAILED",
            "A tenant's slot assignment name starts tenant.",
        ));
    }
    match (shell_slot(slot), text(row, "collection").is_some()) {
        (true, true) => errors.push(error("collection", SCOPE, "A shell slot has no collection")),
        (false, false) => errors.push(error("collection", SCOPE, "This slot needs a collection")),
        _ => {}
    }
    if slot == "detail.tab" && text(row, "title").is_none() {
        errors.push(error("title", SCOPE, "A tab needs a title"));
    }
    let target = row.get("target").unwrap_or(&Value::Null);
    match target.get("kind").and_then(Value::as_str) {
        Some("view") if !takes_view(slot) => errors.push(error("target", SCOPE, "This slot takes components only")),
        Some("component") if !takes_component(slot) => {
            errors.push(error("target", SCOPE, "This slot takes views only"))
        }
        _ => {}
    }
    if target.get("params").is_some_and(other_binding) {
        errors.push(error("target", SCOPE, "A slot's params bind only $route"));
    }
    errors
}

/// R16: a component target. A row of area `app` names no authoring code (kn-dev spec
/// ops/ui-portability R6) and no runtime component a required renderer cannot draw (R8); both are
/// checked before the placement, setup code first, since it is the sharper refusal (R9).
fn component_errors(row: &Record, component: Option<&Record>, required: &[String]) -> Vec<FieldError> {
    let Some(component) = component else {
        return Vec::new(); // The reference guard reports a key that does not exist.
    };
    if is_app(row) {
        match portability::refusal(component, required) {
            Some(Refusal::SetupCode) => {
                return vec![error("target", SETUP_CODE, "An app slot may not name setup code")];
            }
            Some(Refusal::RendererMissing(missing)) => {
                return vec![error(
                    "target",
                    RENDERER_MISSING,
                    &portability::missing_message(&missing),
                )];
            }
            None => {}
        }
    }
    let placed = component
        .get("placements")
        .and_then(Value::as_array)
        .is_some_and(|list| list.contains(&json!("slot")));
    if placed {
        Vec::new()
    } else {
        vec![error("target", SCOPE, "This component cannot be placed in a slot")]
    }
}

/// R3, R16: a view target.
fn view_errors(row: &Record, view: Option<&Record>) -> Vec<FieldError> {
    let Some(view) = view else {
        return Vec::new(); // The reference guard reports a name that does not exist.
    };
    if is_app(row) && !is_app(view) {
        return vec![error("target", SETUP_CODE, "An app slot may not name a setup view")];
    }
    let mut errors = Vec::new();
    if flag(row, "active", true) && !(flag(view, "published", false) && flag(view, "active", true)) {
        errors.push(error(
            "target",
            INACTIVE,
            "An active row needs a published, active view",
        ));
    }
    if !fits(row, view) {
        errors.push(error(
            "target",
            MISMATCH,
            "A page's view is a record page of the row's collection",
        ));
    }
    errors
}

/// Whether `view` can stand in `row`'s page slot; true for every other slot.
fn fits(row: &Record, view: &Record) -> bool {
    let Some(block) = page_block(text(row, "slot").unwrap_or_default()) else {
        return true;
    };
    let definition = view.get("definition").unwrap_or(&Value::Null);
    is_record_page(definition, block, text(row, "collection").unwrap_or_default())
}

/// The row of `collection` whose natural key is `key`.
pub(crate) async fn by_key(
    context: &HookContext<'_>,
    tx: &mut Tx<'_, '_>,
    collection: &str,
    field: &str,
    key: &str,
) -> Result<Option<Record>, WriteError> {
    let collection = context
        .registry
        .get(collection)
        .ok_or_else(|| WriteError::Internal(format!("the {collection} collection is missing")))?;
    Ok(store::find_by(tx, collection, field, &json!(key))
        .await?
        .into_iter()
        .next())
}

/// R17: a page slot's other active row of the same area, collection and profile.
async fn duplicate(context: &HookContext<'_>, tx: &mut Tx<'_, '_>, row: &Record) -> Result<bool, WriteError> {
    let slot = text(row, "slot").unwrap_or_default();
    if page_block(slot).is_none() || !flag(row, "active", true) {
        return Ok(false);
    }
    let rows = store::list(tx, context.collection).await?;
    let same = |other: &Record, field: &str| text(other, field) == text(row, field);
    Ok(rows.iter().any(|other| {
        other.get("id") != row.get("id")
            && flag(other, "active", true)
            && ["slot", "collection", "profile"].iter().all(|field| same(other, field))
            && is_app(other) == is_app(row)
    }))
}

/// `ui-slot-assignments`: every rule of a row.
#[derive(Debug, Default)]
pub struct SlotAssignment;

impl ValidatorHook for SlotAssignment {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            let module = context
                .pipeline
                .apply()
                .and_then(core_metadata::apply::ApplyContext::module);
            let mut errors = scope_errors(after, context.actor, module);
            if !errors.is_empty() {
                return Ok(errors);
            }
            let target = after.get("target").unwrap_or(&Value::Null);
            let reference = target.get("ref").and_then(Value::as_str).unwrap_or_default();
            match target.get("kind").and_then(Value::as_str) {
                Some("view") => {
                    let view = by_key(&context, tx, UI_VIEWS, "name", reference).await?;
                    errors.extend(view_errors(after, view.as_ref()));
                }
                Some("component") => {
                    let component = by_key(&context, tx, COMPONENTS, "key", reference).await?;
                    let required = crate::portability::required(tx).await?;
                    errors.extend(component_errors(after, component.as_ref(), &required));
                }
                _ => {}
            }
            if duplicate(&context, tx, after).await? {
                errors.push(error("slot", DUPLICATE, "This page already has an active row"));
            }
            Ok(errors)
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored row on an update, and the rules read the target and the rows
        // beside this one. The answers name each field.
        [Trigger::AnyCreate, Trigger::AnyUpdate]
            .iter()
            .flat_map(|trigger| {
                [
                    StoredRead::each(
                        trigger,
                        UI_VIEWS,
                        &["name", "area", "published", "active", "definition"],
                    ),
                    StoredRead::each(
                        trigger,
                        COMPONENTS,
                        &["key", "bundle", "surface", "renderers", "placements"],
                    ),
                    StoredRead::each(
                        trigger,
                        UI_SLOT_ASSIGNMENTS,
                        &["area", "slot", "collection", "profile", "active", "target"],
                    ),
                ]
                .concat()
            })
            .collect()
    }
}

/// A view an active slot assignment of `rows` names stays published, active and fit for its page
/// (kn-dev spec p8/17 C3: the save's hook and a config plan share it). Only an update is judged: a
/// new view has no assignment yet.
pub(crate) fn assigned_problems(rows: &[Record], before: Option<&Record>, after: &Record) -> Vec<FieldError> {
    if before.is_none() {
        return Vec::new();
    }
    let name = text(after, "name").unwrap_or_default();
    let assigned = rows.iter().filter(|row| {
        let target = row.get("target").unwrap_or(&Value::Null);
        flag(row, "active", true)
            && target.get("kind") == Some(&json!("view"))
            && target.get("ref") == Some(&json!(name))
    });
    let mut errors = Vec::new();
    for row in assigned {
        if !flag(after, "published", false) {
            errors.push(error(
                "published",
                INACTIVE,
                "An active slot assignment names this view",
            ));
        } else if !flag(after, "active", true) {
            errors.push(error("active", INACTIVE, "An active slot assignment names this view"));
        } else if !fits(row, after) {
            errors.push(error(
                "definition",
                MISMATCH,
                "A slot assignment needs this view as a record page",
            ));
        }
        if !errors.is_empty() {
            break;
        }
    }
    errors
}

/// `ui-views`: a view an active row names stays published, active and fit for its page.
#[derive(Debug, Default)]
pub struct AssignedView;

impl ValidatorHook for AssignedView {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if before.is_none() {
                return Ok(Vec::new());
            }
            let slots = context
                .registry
                .get(UI_SLOT_ASSIGNMENTS)
                .ok_or_else(|| WriteError::Internal("the ui-slot-assignments collection is missing".into()))?;
            let rows = store::list(tx, slots).await?;
            Ok(assigned_problems(&rows, before, after))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored view on an update, and every active row naming it is judged.
        [
            StoredRead::each(
                &Trigger::AnyUpdate,
                UI_VIEWS,
                &["name", "published", "active", "definition"],
            ),
            StoredRead::each(
                &Trigger::AnyUpdate,
                UI_SLOT_ASSIGNMENTS,
                &["active", "target", "slot", "collection"],
            ),
        ]
        .concat()
    }
}

/// This module's hooks.
pub fn hooks(builder: HooksBuilder) -> HooksBuilder {
    builder
        .validator(UI_SLOT_ASSIGNMENTS, "slot-assignment", Arc::new(SlotAssignment))
        .validator(UI_VIEWS, "assigned-view", Arc::new(AssignedView))
}

#[cfg(test)]
mod tests {
    use serde_json::Map;
    use uuid::Uuid;

    use super::*;

    fn record(value: Value) -> Record {
        let Value::Object(map) = value else { unreachable!() };
        map
    }

    fn user() -> Actor {
        Actor::User {
            tenant_id: kn_db::TenantId::from_uuid(Uuid::now_v7()).unwrap(),
            user_id: Uuid::nil(),
            via: None,
            credential: Default::default(),
        }
    }

    fn codes(errors: &[FieldError]) -> Vec<&str> {
        errors.iter().map(FieldError::code).collect()
    }

    fn view_target() -> Value {
        json!({"kind": "view", "ref": "tenant.page"})
    }

    #[test]
    fn record_slots_need_a_collection_and_shell_slots_refuse_one() {
        let row = record(json!({"name": "tenant.a", "slot": "detail.tab", "title": "T", "target": view_target()}));
        assert_eq!(codes(&scope_errors(&row, &user(), None)), [SCOPE]);
        let row =
            record(json!({"name": "tenant.a", "slot": "shell.header", "collection": "c", "target": view_target()}));
        assert_eq!(codes(&scope_errors(&row, &user(), None)), [SCOPE]);
        let row = record(json!({"name": "tenant.a", "slot": "shell.overlay", "target": view_target()}));
        assert!(scope_errors(&row, &user(), None).is_empty());
    }

    #[test]
    fn a_tab_needs_a_title() {
        let row = record(json!({"name": "tenant.a", "slot": "detail.tab", "collection": "c", "target": view_target()}));
        assert_eq!(scope_errors(&row, &user(), None)[0].code(), SCOPE);
        assert_eq!(scope_errors(&row, &user(), None)[0].field.as_deref(), Some("title"));
    }

    #[test]
    fn pages_take_views_and_actions_take_components() {
        let component = json!({"kind": "component", "ref": "kn.action-button"});
        let row = record(json!({"name": "tenant.a", "slot": "detail.page", "collection": "c", "target": component}));
        assert_eq!(codes(&scope_errors(&row, &user(), None)), [SCOPE]);
        for slot in ["detail.actions", "list.toolbar"] {
            let row = record(json!({"name": "tenant.a", "slot": slot, "collection": "c", "target": view_target()}));
            assert_eq!(codes(&scope_errors(&row, &user(), None)), [SCOPE]);
        }
    }

    #[test]
    fn only_a_route_binding_may_stand_in_params() {
        let target = |params: Value| json!({"kind": "component", "ref": "kn.action-button", "params": params});
        let bound = target(json!({"params": {"id": {"$route": "id"}}}));
        let row = record(json!({"name": "tenant.a", "slot": "shell.header", "target": bound}));
        assert!(scope_errors(&row, &user(), None).is_empty());
        let row = record(
            json!({"name": "tenant.a", "slot": "shell.header", "target": target(json!({"label": {"$state": "x"}}))}),
        );
        assert_eq!(codes(&scope_errors(&row, &user(), None)), [SCOPE]);
    }

    #[test]
    fn a_tenant_row_starts_tenant_but_a_package_row_need_not() {
        let row = record(json!({"name": "core.a", "slot": "shell.overlay", "target": view_target()}));
        assert_eq!(codes(&scope_errors(&row, &user(), None)), ["VALIDATION_FAILED"]);
        assert!(scope_errors(&row, &Actor::PACKAGE_INSTALL, None).is_empty());
    }

    /// Kn-dev spec p4/08 C13: a name under `<id>.` only in module `<id>`'s own apply; another
    /// module's apply and a tenant's own write keep the refusal.
    #[test]
    fn module_names_only_in_their_own_apply() {
        let row = record(json!({"name": "acc-plans.tab", "slot": "shell.overlay", "target": view_target()}));
        assert!(scope_errors(&row, &user(), Some("acc-plans")).is_empty());
        assert_eq!(
            codes(&scope_errors(&row, &user(), Some("acc-other"))),
            ["VALIDATION_FAILED"]
        );
        assert_eq!(codes(&scope_errors(&row, &user(), Some("acc"))), ["VALIDATION_FAILED"]);
        assert_eq!(codes(&scope_errors(&row, &user(), None)), ["VALIDATION_FAILED"]);
        let bare = record(json!({"name": "acc-plans.", "slot": "shell.overlay", "target": view_target()}));
        assert_eq!(
            codes(&scope_errors(&bare, &user(), Some("acc-plans"))),
            ["VALIDATION_FAILED"]
        );
    }

    #[test]
    fn an_app_row_names_no_setup_code_and_a_setup_row_may() {
        let web = ["web".to_owned()];
        let setup = record(json!({"surface": "authoring", "renderers": ["web"], "placements": ["slot"]}));
        let row = record(json!({"area": "app"}));
        assert_eq!(codes(&component_errors(&row, Some(&setup), &web)), [SETUP_CODE]);
        let row = record(json!({"area": "setup"}));
        assert!(component_errors(&row, Some(&setup), &web).is_empty());
        // Kn-dev spec ops/ui-portability R6: `surface` decides, not `bundle`.
        let runtime = record(json!({"surface": "runtime", "bundle": "setup", "placements": ["slot"]}));
        assert!(component_errors(&record(json!({"area": "app"})), Some(&runtime), &web).is_empty());
        let view = record(json!({"area": "setup", "published": true, "active": true}));
        let row = record(json!({"area": "app", "slot": "detail.tab"}));
        assert_eq!(codes(&view_errors(&row, Some(&view))), [SETUP_CODE]);
        let row = record(json!({"area": "setup", "slot": "detail.tab"}));
        assert!(view_errors(&row, Some(&view)).is_empty());
    }

    #[test]
    fn a_component_opts_into_slots() {
        let route_only = record(json!({"placements": ["route", "view"]}));
        assert_eq!(codes(&component_errors(&Map::new(), Some(&route_only), &[])), [SCOPE]);
    }

    /// Kn-dev spec ops/ui-portability R8, R9: an app row's component needs every required renderer,
    /// a setup row is exempt, and authoring code gets only the setup-code refusal.
    #[test]
    fn an_app_row_names_only_components_the_required_renderers_draw() {
        let required = ["web".to_owned(), "apple".to_owned()];
        let web = record(json!({"surface": "runtime", "renderers": ["web"], "placements": ["slot"]}));
        let both = record(json!({"surface": "runtime", "renderers": ["web", "apple"], "placements": ["slot"]}));
        let authoring = record(json!({"surface": "authoring", "renderers": ["web"], "placements": ["slot"]}));
        let app = record(json!({"area": "app"}));
        assert_eq!(
            codes(&component_errors(&app, Some(&web), &required)),
            [RENDERER_MISSING]
        );
        assert!(component_errors(&app, Some(&both), &required).is_empty());
        assert_eq!(
            codes(&component_errors(&app, Some(&authoring), &required)),
            [SETUP_CODE]
        );
        let setup = record(json!({"area": "setup"}));
        assert!(component_errors(&setup, Some(&web), &required).is_empty());
    }

    #[test]
    fn an_active_row_needs_a_published_active_view() {
        let row = record(json!({"slot": "detail.tab"}));
        let draft = record(json!({"published": false, "active": true}));
        assert_eq!(codes(&view_errors(&row, Some(&draft))), [INACTIVE]);
        let row = record(json!({"slot": "detail.tab", "active": false}));
        assert!(
            view_errors(&row, Some(&draft)).is_empty(),
            "an inactive row may wait for its view"
        );
    }

    #[test]
    fn a_page_view_must_be_a_record_page_of_the_rows_collection() {
        let node = json!({"kind": "component", "id": "p", "type": RECORD_DETAIL,
            "props": {"collection": "tickets", "id": {"$route": "id"}}});
        let view = record(json!({"published": true, "active": true, "definition": {"nodes": [node]}}));
        let row = record(json!({"slot": "detail.page", "collection": "tickets"}));
        assert!(view_errors(&row, Some(&view)).is_empty());
        let row = record(json!({"slot": "detail.page", "collection": "users"}));
        assert_eq!(codes(&view_errors(&row, Some(&view))), [MISMATCH]);
        let row = record(json!({"slot": "form.page", "collection": "tickets"}));
        assert_eq!(codes(&view_errors(&row, Some(&view))), [MISMATCH]);
    }
}
