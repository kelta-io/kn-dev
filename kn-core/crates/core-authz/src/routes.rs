//! The rules of `ui-routes` (spec p2/33, a security path: a row decides what code and which view a
//! browser loads).
//!
//! kn-protocol's `ui-route-target.v1` states a target's shape, and the reference guards keep the
//! `ref` and `setupCategory` edges: a redirect cycle (G5) and a delete of a named row (G2). These
//! rules check the rest, for an API writer only: a package is checked by `ui_routes::check`, and
//! its rows may name a view of the same install. The write holds the tenant's security fence
//! (`Tx::security_fence`), so the rows read here are every committed row and two colliding writes
//! leave one winner (R10, R21).

use std::collections::BTreeSet;
use std::sync::Arc;

use core_api::ui_manifest;
use core_catalogs::document_schema::{Resources, validate};
use core_metadata::guards::references::IN_USE;
use core_metadata::hooks::{HookContext, HooksBuilder, NormalizeHook, StoredRead, Trigger, ValidatorHook};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{FieldError, WriteError};
use core_model::Collection;
use core_model::ui_routes::{
    Area, PathProblem, Target, TargetKind, UI_ROUTES, UI_SETUP_CATEGORIES, bound_parameters, check_external,
    check_path, pattern_of,
};
use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};

use crate::slots::by_key;
use crate::views::UI_VIEWS;

const PERMISSIONS: &str = "permissions";
/// A tenant's own rows; the rest of the namespace belongs to packages (R18).
const TENANT_PREFIX: &str = "tenant.";

const PATH_RESERVED: &str = "routePathReserved";
const PATH_COLLISION: &str = "routePathCollision";
const NAME_RESERVED: &str = "routeNameReserved";
const TARGET_UNAVAILABLE: &str = "routeTargetUnavailable";
const TARGET_INVALID: &str = "routeTargetInvalid";
const PARAM_UNBOUND: &str = "routeParamUnbound";
const PERMISSION_UNKNOWN: &str = "routePermissionUnknown";
const EXTERNAL_INVALID: &str = "routeExternalInvalid";
const AREA_UNKNOWN: &str = "routeAreaUnknown";
const SETUP_CODE: &str = "routeSetupCode";
const RENDERER_MISSING: &str = "routeRendererMissing";
const SETUP_PERMISSION: &str = "routeSetupPermission";

fn text<'a>(row: &'a Record, field: &str) -> &'a str {
    row.get(field).and_then(Value::as_str).unwrap_or_default()
}

fn enabled(row: &Record) -> bool {
    row.get("enabled").and_then(Value::as_bool).unwrap_or(true)
}

fn flag(row: &Record, field: &str) -> bool {
    row.get(field).and_then(Value::as_bool).unwrap_or(false)
}

fn error(field: &str, code: &str, message: impl Into<String>) -> FieldError {
    FieldError::new(field, code, message.into())
}

fn area_of(row: &Record) -> Option<Area> {
    match text(row, "area") {
        "setup" => Some(Area::Setup),
        "app" => Some(Area::App),
        "portal" => Some(Area::Portal),
        _ => None,
    }
}

fn parameters(path: &str) -> BTreeSet<&str> {
    path.split('/')
        .filter_map(|segment| segment.strip_prefix(':'))
        .collect()
}

fn redirect_to(row: &Record) -> Option<&str> {
    let target = row.get("target")?;
    (target.get("kind")?.as_str()? == "redirect")
        .then(|| target.get("ref")?.as_str())
        .flatten()
}

/// The rows of the tenant a write is checked against.
struct Facts<'a> {
    /// Every `ui-routes` row but the one written.
    others: &'a [Record],
    /// The `components` row the target names.
    component: Option<&'a Record>,
    /// The `ui-views` row the target names.
    view: Option<&'a Record>,
    /// The keys of authoring code (kn-dev spec ops/ui-portability R6).
    setup_keys: &'a BTreeSet<&'a str>,
    /// `ui.portability.required-renderers` (kn-dev spec ops/ui-portability R7).
    required_renderers: &'a [String],
    /// The tenant's permission names.
    permissions: &'a BTreeSet<&'a str>,
    /// The setup-grade names: core's and the distribution modules' (the registry's).
    setup_grade: &'a [String],
    /// Whether the package provenance of this tenant records the row's name: a re-created
    /// package row (spec p2/41 → Reset), not a tenant taking the package's namespace.
    recorded: bool,
    /// The module whose package apply this write is (kn-dev spec p4/08 C13), if any.
    module: Option<&'a str>,
}

/// R8, R9, R10: the path's reservation, and no enabled row matching the same URLs.
fn path_errors(after: &Record, facts: &Facts<'_>) -> Vec<FieldError> {
    let path = text(after, "path");
    match check_path(path) {
        Err(PathProblem::Reserved) => {
            return vec![error("path", PATH_RESERVED, PathProblem::Reserved.to_string())];
        }
        Err(problem) => return vec![error("path", "pattern", problem.to_string())],
        Ok(()) => {}
    }
    let pattern = pattern_of(path);
    let taken = enabled(after)
        && facts
            .others
            .iter()
            .any(|row| enabled(row) && pattern_of(text(row, "path")) == pattern);
    if taken {
        return vec![error(
            "path",
            PATH_COLLISION,
            "Another enabled route matches the same URLs",
        )];
    }
    Vec::new()
}

/// The literal `params` against the component's `propsSchema`: a bound value is known only when a
/// page opens, so its prop is left out.
fn props_errors(params: &Map<String, Value>, component: &Record) -> Vec<FieldError> {
    let schema = component.get("propsSchema").unwrap_or(&Value::Null);
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    let closed = schema.get("additionalProperties") == Some(&Value::Bool(false));
    let resources = Resources::new([schema]);
    for (name, value) in params {
        let literal = Map::from_iter([(name.clone(), value.clone())]);
        if !bound_parameters(&literal).is_empty() {
            continue;
        }
        let refused = match properties.get(name) {
            Some(prop) => !validate(&resources, "", prop, value).is_empty(),
            None => closed,
        };
        if refused {
            return vec![error(
                "target",
                TARGET_INVALID,
                format!("Param '{name}' does not fit the component"),
            )];
        }
    }
    Vec::new()
}

/// R11: a redirect's target opens, and this row can fill its parameters.
fn redirect_errors(after: &Record, reference: &str, facts: &Facts<'_>) -> Vec<FieldError> {
    if reference == text(after, "name") {
        return vec![error("target", TARGET_UNAVAILABLE, "A route cannot redirect to itself")];
    }
    // A missing route is G1's `reference` error at the same pointer; this code replaces it.
    let Some(target) = facts.others.iter().find(|row| text(row, "name") == reference) else {
        return vec![error("target", TARGET_UNAVAILABLE, format!("No route '{reference}'"))];
    };
    if enabled(after) && !enabled(target) {
        return vec![error(
            "target",
            TARGET_UNAVAILABLE,
            format!("Route '{reference}' is disabled"),
        )];
    }
    let own = parameters(text(after, "path"));
    if !parameters(text(target, "path")).is_subset(&own) {
        return vec![error(
            "target",
            PARAM_UNBOUND,
            format!("Route '{reference}' needs a parameter this path lacks"),
        )];
    }
    Vec::new()
}

/// R11, R13: what the target's kind asks of its row. `changed` is false when a write leaves
/// `target` as it was, so a stored row's own params never refuse a change of its title.
fn target_errors(after: &Record, target: &Target, changed: bool, facts: &Facts<'_>) -> Vec<FieldError> {
    let params = target.params.as_ref();
    let own = parameters(text(after, "path"));
    if let Some(unbound) = params
        .map(bound_parameters)
        .unwrap_or_default()
        .into_iter()
        .find(|p| !own.contains(p))
    {
        return vec![error(
            "target",
            PARAM_UNBOUND,
            format!("Params bind :{unbound}, which the path lacks"),
        )];
    }
    match target.kind {
        TargetKind::Component => {
            let placed = facts.component.is_some_and(|component| {
                component
                    .get("placements")
                    .and_then(Value::as_array)
                    .is_some_and(|list| list.iter().any(|p| p == "route"))
            });
            if !placed {
                let message = format!("No routable component '{}'", target.reference);
                return vec![error("target", TARGET_UNAVAILABLE, message)];
            }
            match (changed, params, facts.component) {
                (true, Some(params), Some(component)) => props_errors(params, component),
                _ => Vec::new(),
            }
        }
        TargetKind::Redirect => redirect_errors(after, &target.reference, facts),
        TargetKind::View => {
            let usable = facts
                .view
                .is_some_and(|view| !enabled(after) || (flag(view, "active") && flag(view, "published")));
            if !usable {
                let message = format!("View '{}' is not available", target.reference);
                return vec![error("target", TARGET_UNAVAILABLE, message)];
            }
            // Kn-dev spec p5/10 C16: a portal route shows a portal view, the only area a PORTAL
            // caller renders.
            let portal_view = facts
                .view
                .is_some_and(|view| view.get("area").and_then(Value::as_str) == Some("portal"));
            if area_of(after) == Some(Area::Portal) && !portal_view {
                let message = format!("View '{}' is not a portal view", target.reference);
                return vec![error("target", TARGET_UNAVAILABLE, message)];
            }
            if params.is_some_and(|params| params.keys().any(|name| own.contains(name.as_str()))) {
                return vec![error(
                    "target",
                    TARGET_INVALID,
                    "A view param may not share a path parameter's name",
                )];
            }
            Vec::new()
        }
        TargetKind::External => {
            let area = area_of(after).unwrap_or(Area::App);
            match check_external(target, text(after, "path"), area) {
                Ok(()) => Vec::new(),
                Err(why) => vec![error("target", EXTERNAL_INVALID, why)],
            }
        }
    }
}

/// R8, R20: every permission is known, and a setup row keeps one. Spec p2/41 R6 (X13): a setup
/// row lists at least one setup-grade permission and only those, read from the embedded catalog,
/// so no write can open setup code to a member's permission.
fn permission_errors(after: &Record, facts: &Facts<'_>) -> Vec<FieldError> {
    let list = after.get("permissions").and_then(Value::as_array);
    let names: Vec<&str> = list.into_iter().flatten().filter_map(Value::as_str).collect();
    if let Some(name) = names.iter().find(|name| !facts.permissions.contains(*name)) {
        let unknown = error(
            "permissions",
            PERMISSION_UNKNOWN,
            format!("Unknown permission '{name}'"),
        );
        return vec![unknown];
    }
    if area_of(after) != Some(Area::Setup) {
        return Vec::new();
    }
    if names.is_empty() {
        return vec![error(
            "permissions",
            SETUP_PERMISSION,
            "A setup route needs at least one permission",
        )];
    }
    match names.iter().find(|name| {
        facts
            .setup_grade
            .binary_search_by(|held| held.as_str().cmp(name))
            .is_err()
    }) {
        Some(name) => vec![error(
            "permissions",
            SETUP_PERMISSION,
            format!("A setup route lists only setup-grade permissions; '{name}' is not one"),
        )],
        None => Vec::new(),
    }
}

/// R18: a tenant takes names under `tenant.`, on a create and on a rename. Kn-dev spec p4/08 C13:
/// module `<id>`'s own package apply also takes names under `<id>.`; nothing else does.
fn name_errors(before: Option<&Record>, after: &Record, recorded: bool, module: Option<&str>) -> Vec<FieldError> {
    let name = text(after, "name");
    let kept = before.is_some_and(|row| text(row, "name") == name);
    if kept || recorded || name.starts_with(TENANT_PREFIX) || module_name(name, module) {
        return Vec::new();
    }
    vec![error(
        "name",
        NAME_RESERVED,
        format!("A tenant's route name starts {TENANT_PREFIX}"),
    )]
}

/// Whether `name` is in the namespace of `module`, the module whose install the write applies.
pub fn module_name(name: &str, module: Option<&str>) -> bool {
    module.is_some_and(|id| {
        name.strip_prefix(id)
            .is_some_and(|rest| rest.starts_with('.') && rest.len() > 1)
    })
}

/// R20, for a row of another area: the view's own area, and the setup bundle's keys.
fn setup_code_errors(after: &Record, facts: &Facts<'_>) -> Vec<FieldError> {
    let view_is_setup = facts
        .view
        .is_some_and(|view| !matches!(view.get("area").and_then(Value::as_str), Some("app" | "portal")));
    let views: BTreeSet<&str> = view_is_setup
        .then(|| after.get("target").and_then(|t| t.get("ref")).and_then(Value::as_str))
        .flatten()
        .into_iter()
        .collect();
    ui_manifest::setup_code_at(after, facts.setup_keys, &views)
        .map(|field| error(field, SETUP_CODE, "This route may not name setup code"))
        .into_iter()
        .collect()
}

/// Kn-dev spec ops/ui-portability R8: a route of area `app` or `portal` whose `component` target
/// names a runtime component a required renderer cannot draw. An authoring target is
/// [`setup_code_errors`]' (R9), which runs first.
fn renderer_errors(after: &Record, facts: &Facts<'_>) -> Vec<FieldError> {
    let component_target = after.get("target").and_then(|t| t.get("kind")).and_then(Value::as_str) == Some("component");
    let (true, true, Some(component)) = (
        matches!(text(after, "area"), "app" | "portal"),
        component_target,
        facts.component,
    ) else {
        return Vec::new();
    };
    match core_views::portability::refusal(component, facts.required_renderers) {
        Some(core_views::portability::Refusal::RendererMissing(missing)) => vec![error(
            "target",
            RENDERER_MISSING,
            core_views::portability::missing_message(&missing),
        )],
        _ => Vec::new(),
    }
}

/// A route whose redirects, once its path changed, could not fill its parameters.
fn dependant_errors(before: Option<&Record>, after: &Record, facts: &Facts<'_>) -> Vec<FieldError> {
    if before.is_none_or(|row| text(row, "path") == text(after, "path")) {
        return Vec::new();
    }
    let own = parameters(text(after, "path"));
    let name = text(after, "name");
    let stuck = facts
        .others
        .iter()
        .filter(|row| enabled(row) && redirect_to(row) == Some(name))
        .find(|row| !own.is_subset(&parameters(text(row, "path"))));
    stuck
        .map(|row| {
            error(
                "path",
                PARAM_UNBOUND,
                format!("Route '{}' redirects here without that parameter", text(row, "name")),
            )
        })
        .into_iter()
        .collect()
}

/// R15: disabling a route an enabled redirect names leaves that redirect without a page.
fn disable_refusal(before: Option<&Record>, after: &Record, others: &[Record]) -> Option<WriteError> {
    if enabled(after) || !before.is_some_and(enabled) {
        return None;
    }
    let name = text(after, "name");
    let mut dependants: Vec<&str> = others
        .iter()
        .filter(|row| enabled(row) && redirect_to(row) == Some(name))
        .map(|row| text(row, "name"))
        .collect();
    dependants.sort_unstable();
    let first = *dependants.first()?;
    let mut meta = Map::new();
    let listed = dependants
        .iter()
        .map(|key| json!({"type": UI_ROUTES, "key": key, "path": "/target/ref"}))
        .collect();
    meta.insert("dependants".into(), Value::Array(listed));
    meta.insert("dependantCount".into(), json!(dependants.len()));
    Some(WriteError::Conflict {
        code: IN_USE,
        detail: format!("{UI_ROUTES} '{name}' is used by {UI_ROUTES} '{first}'; change or delete them first"),
        meta,
    })
}

fn row_errors(before: Option<&Record>, after: &Record, target: &Target, facts: &Facts<'_>) -> Vec<FieldError> {
    let changed = before.is_none_or(|row| row.get("target") != after.get("target"));
    let mut errors = name_errors(before, after, facts.recorded, facts.module);
    errors.extend(path_errors(after, facts));
    errors.extend(setup_code_errors(after, facts));
    if !errors.iter().any(|e| e.pointer() == "/data/attributes/target") {
        errors.extend(renderer_errors(after, facts));
    }
    if !errors.iter().any(|e| e.pointer() == "/data/attributes/target") {
        errors.extend(target_errors(after, target, changed, facts));
    }
    errors.extend(permission_errors(after, facts));
    errors.extend(dependant_errors(before, after, facts));
    errors
}

async fn rows(context: &HookContext<'_>, tx: &mut Tx<'_, '_>, name: &str) -> Result<Vec<Record>, WriteError> {
    let collection = context
        .registry
        .get(name)
        .ok_or_else(|| WriteError::Internal(format!("the {name} collection is missing")))?;
    store::list(tx, collection).await
}

/// `ui-routes`: every rule of a row, for an API writer (spec p2/33 R8–R20).
#[derive(Debug, Default)]
pub struct RouteRules;

impl NormalizeHook for RouteRules {
    /// R19: stage 6, so the field's `enum` of stage 7 never answers for a known job.
    fn normalize<'a>(
        &'a self,
        context: HookContext<'a>,
        _before: Option<&'a Record>,
        body: &'a mut Record,
    ) -> Result<(), WriteError> {
        let Some(area) = body.get("area").and_then(Value::as_str) else {
            return Ok(());
        };
        if context.actor.is_api_caller() && !matches!(area, "setup" | "app" | "portal") {
            let unknown = error("area", AREA_UNKNOWN, format!("Unknown area '{area}'"));
            return Err(WriteError::Validation(vec![unknown]));
        }
        Ok(())
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Reads only what the write sends.
        Vec::new()
    }
}

impl ValidatorHook for RouteRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        tx: &'a mut Tx<'_, '_>,
        before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if !context.actor.is_api_caller() {
                return Ok(Vec::new());
            }
            let target_value = after.get("target").unwrap_or(&Value::Null);
            let Ok(target) = serde_json::from_value::<Target>(target_value.clone()) else {
                return Ok(vec![error("target", TARGET_INVALID, "Not a route target")]);
            };
            let id = after.get("id");
            let mut others = rows(&context, tx, UI_ROUTES).await?;
            others.retain(|row| id.is_none() || row.get("id") != id);
            if let Some(refusal) = disable_refusal(before, after, &others) {
                return Err(refusal);
            }
            let components = crate::author::referenced_components(tx, target_value, None).await?;
            let required_renderers = crate::portability::required(tx).await?;
            let permissions = rows(&context, tx, PERMISSIONS).await?;
            let view = match target.kind {
                TargetKind::View => by_key(&context, tx, UI_VIEWS, "name", &target.reference).await?,
                _ => None,
            };
            let name = text(after, "name");
            let recorded = before.is_none()
                && !name.starts_with(TENANT_PREFIX)
                && core_metadata::provenance::is_recorded(tx, UI_ROUTES, name).await?;
            let facts = Facts {
                recorded,
                others: &others,
                component: components.iter().find(|row| text(row, "key") == target.reference),
                view: view.as_ref(),
                setup_keys: &ui_manifest::setup_keys(&components),
                required_renderers: &required_renderers,
                permissions: &permissions.iter().map(|row| text(row, "name")).collect(),
                setup_grade: context.registry.setup_grade(),
                module: context
                    .pipeline
                    .apply()
                    .and_then(core_metadata::apply::ApplyContext::module),
            };
            Ok(row_errors(before, after, &target, &facts))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // `after` holds the stored row on an update that does not send them. Route rows take no
        // field grants.
        StoredRead::each(
            &Trigger::AnyUpdate,
            UI_ROUTES,
            &["name", "path", "area", "chrome", "target", "permissions", "enabled"],
        )
    }
}

/// A blank label or group (spec p2/41 C8).
const CATEGORY_BLANK: &str = "categoryBlank";

/// `ui-setup-categories`: what a row's schema cannot say (spec p2/41 C8). The field rules give
/// the name's grammar, the lengths and the order's range; a label and a group are not blank. A
/// category a route names is kept by the reference guard (G2, `setupCategory` restricts), and
/// its name is immutable, so no write orphans a route.
pub fn category_errors(after: &Record) -> Vec<FieldError> {
    ["displayName", "group"]
        .into_iter()
        .filter(|field| {
            after
                .get(*field)
                .and_then(Value::as_str)
                .is_some_and(|v| v.trim().is_empty())
        })
        .map(|field| error(field, CATEGORY_BLANK, "This may not be blank"))
        .collect()
}

/// `ui-setup-categories`' rules, for an API writer.
#[derive(Debug, Default)]
pub struct CategoryRules;

impl ValidatorHook for CategoryRules {
    fn validate<'a>(
        &'a self,
        context: HookContext<'a>,
        _tx: &'a mut Tx<'_, '_>,
        _before: Option<&'a Record>,
        after: &'a Record,
    ) -> BoxFuture<'a, Result<Vec<FieldError>, WriteError>> {
        async move {
            if !context.actor.is_api_caller() {
                return Ok(Vec::new());
            }
            Ok(category_errors(after))
        }
        .boxed()
    }

    fn reads(&self, _collection: &Collection) -> Vec<StoredRead> {
        // Reads only what the write sends, and the stored label and group it keeps.
        StoredRead::each(&Trigger::AnyUpdate, UI_SETUP_CATEGORIES, &["displayName", "group"])
    }
}

/// This module's hooks.
pub fn hooks(builder: HooksBuilder) -> HooksBuilder {
    let rules = Arc::new(RouteRules);
    builder
        .normalize(UI_ROUTES, "route-rules", rules.clone())
        .validator(UI_ROUTES, "route-rules", rules)
        .validator(UI_SETUP_CATEGORIES, "category-rules", Arc::new(CategoryRules))
}

#[cfg(test)]
mod tests;
