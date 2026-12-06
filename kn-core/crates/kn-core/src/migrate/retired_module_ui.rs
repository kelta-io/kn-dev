//! The `migrate` step [`STEP`] (kn-dev spec p4/16 C7, C8): a module's UI code is retired, so every
//! placement of a module component is rewritten to catalog parts, then the module's `components`
//! rows leave the catalog. One labelled `PlatformTx` per tenant (as `kn ui reset` writes a tenant: a platform writer's view write reads its ceilings there), every write through the pipeline as
//! `Actor::Platform("migrate")` (`changeSource` `SYSTEM`), each one an ordinary config write in
//! History, its events through the outbox.
//!
//! - **Retired keys**: every `components` row whose provenance is a module's (`package_resource`
//!   with a package key that is neither `core` nor `<kind>:<name>`), and every key of the closed
//!   table [`replacement`] maps.
//! - **C8, views**: every `ui-views` node whose `type` is a retired key becomes its replacement:
//!   the table's catalog parts, with the sources and state they read added to the view under
//!   names no other part of the view takes. Any other retired key becomes a `kn.empty-state`
//!   saying "This part came from {moduleId} and is no longer available". A replaced node keeps
//!   its id and `visible`; the children of its slots follow it, rewritten too. A package row the
//!   tenant had not changed keeps reading as unchanged: its provenance hash moves to the
//!   rewritten content, so the module's next version still updates it.
//! - **C8, slots**: a `ui-slot-assignments` row targeting the component `kn-files.attachments`
//!   targets the view of that name, with no params, where its slot takes views and the tenant
//!   has the view. Any other row targeting a retired key is deleted (no view part can stand in
//!   a component slot) and reported.
//! - **C7**: then, when no view node, slot target or route target still names a retired key,
//!   each module `components` row is deleted with its provenance row. A placement still naming
//!   one fails the tenant, naming the tenant, the row and the placement; the tenant is rolled
//!   back and the step fails after the others ran.
//!
//! Rerun, it writes nothing: no module row and no placement of one is left.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_metadata::provenance::{self, content_hash};
use core_metadata::store::{self, Record, Tx};
use core_metadata::{Pipeline, PlatformWriter, Request};
use core_model::Collection;
use core_outbox::Emitter;
use core_tenancy::registry::{self, REGISTRY_TX};
use kn_db::migrate::{Failures, Step};
use kn_db::{Db, PlatformTx, TenantScope};
use kn_service::{BoxError, TenantStatus};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The step's name, in the report and in a failure.
pub const STEP: &str = "retire-module-ui";

/// The label of each tenant's transaction.
const TX: &str = "migrate: retire module ui";

const VIEWS: &str = "ui-views";
const SLOTS: &str = "ui-slot-assignments";
const ROUTES: &str = "ui-routes";
const COMPONENTS: &str = "components";

/// kn-files' view, the replacement of its component in a slot (spec p4/16 C9).
const ATTACHMENTS: &str = "kn-files.attachments";

/// The slots kn-files' view cannot stand in (ui-slot-target.v1): two take components only, and a
/// page slot takes only a record page of its collection (core-authz `slotViewMismatch`).
const NO_ATTACHMENTS_VIEW: [&str; 4] = ["detail.actions", "list.toolbar", "detail.page", "form.page"];

/// The step: [`run`] with the report on `out`. It runs last, after every seeder registered its
/// module's version and installed its package (the replacement views, the routes their sources
/// read), so `kn migrate` lists it after the other services' steps.
pub fn step(out: Arc<dyn Fn(&str) + Send + Sync>) -> Step {
    Step::new(STEP, move |db| {
        let out = out.clone();
        Box::pin(async move { run(db, &*out).await })
    })
}

/// Every tenant not `DECOMMISSIONED`, each in its own labelled `PlatformTx`; every tenant's failure is
/// reported.
///
/// # Errors
/// A tenant that could not be migrated, or a wiring problem.
pub(super) async fn run(db: &Db, out: &(dyn Fn(&str) + Send + Sync)) -> Result<(), Failures> {
    let one = |e: &dyn std::fmt::Display| {
        let mut failures = Failures::new();
        failures.push(e.to_string());
        failures
    };
    let pipeline = pipeline(db).await.map_err(|e| one(&e))?;
    let mut failures = Failures::new();
    for scope in tenant_scopes(db).await? {
        if let Err(problems) = tenant(db, &pipeline, &scope, out).await {
            for problem in problems {
                failures.push(format!("tenant {}: {problem}", scope.id()));
            }
        }
    }
    failures.into_result()
}

/// Every tenant not `DECOMMISSIONED`, read from the table (`migrate` has no registry).
pub(super) async fn tenant_scopes(db: &Db) -> Result<Vec<TenantScope>, Failures> {
    let mut tx = db.begin_platform(REGISTRY_TX).await?;
    let tenants = registry::read_all(&mut tx).await.map_err(|e| {
        let mut failures = Failures::new();
        failures.push(format!("list tenants: {e}"));
        failures
    })?;
    tx.rollback().await?;
    Ok(tenants
        .into_iter()
        .filter(|t| t.status != TenantStatus::Decommissioned)
        .map(|t| t.scope())
        .collect())
}

/// The pipeline the step writes through: core's hooks over the settings in the database.
pub(super) async fn pipeline(db: &Db) -> Result<Pipeline, BoxError> {
    let registry = Arc::new(crate::wiring::registry().map_err(|problems| problems.join("; "))?);
    let tenants = core_tenancy::TenantRegistry::new(db.clone());
    let settings = crate::settings::over(db, &tenants);
    settings.load().await?;
    let outbox = kn_outbox::Outbox::connect(db).await?;
    let emitter = Emitter::new(outbox, || None);
    let grants = core_authz::grant::Grants::new(db.clone(), tenants, emitter.clone());
    // A replacement view's sources name kn-files' and kn-observability's routes, which no install
    // row holds: the view check reads the routes platform modules serve every tenant.
    let platform = Arc::new(core_modules::routes::PlatformRoutes::new(db.clone()));
    let hooks = crate::wiring::hooks_with_platform_module_routes(&registry, &settings, &grants, platform)
        .map_err(|problems| problems.join("; "))?;
    Ok(Pipeline::new(registry, Arc::new(hooks), emitter))
}

fn report(out: &(dyn Fn(&str) + Send + Sync), scope: &TenantScope, collection: &str, key: &str, action: &str) {
    let line = json!({
        "kind": "item",
        "step": STEP,
        "tenant": scope.id().as_uuid(),
        "collection": collection,
        "naturalKey": key,
        "action": action,
    });
    out(&line.to_string());
}

/// One tenant: C8's rewrites, the check, then C7's deletes, committed together.
async fn tenant(
    db: &Db,
    pipeline: &Pipeline,
    scope: &TenantScope,
    out: &(dyn Fn(&str) + Send + Sync),
) -> Result<(), Vec<String>> {
    let text = |e: &dyn std::fmt::Display| vec![e.to_string()];
    let registry = pipeline.registry();
    let collection = |name: &str| registry.get(name).ok_or_else(|| vec![format!("no collection {name}")]);
    let (views, slots, routes, components) = (
        collection(VIEWS)?,
        collection(SLOTS)?,
        collection(ROUTES)?,
        collection(COMPONENTS)?,
    );
    let request = Request::platform(PlatformWriter::MIGRATE, None, None);
    let mut tx = begin(db, scope).await.map_err(|e| text(&e))?;
    let t = scope.id();
    let modules = module_components(&mut tx, scope).await.map_err(|e| text(&e))?;
    let mut retired: BTreeMap<String, String> = TABLE.iter().map(|(k, m)| ((*k).to_owned(), (*m).to_owned())).collect();
    retired.extend(modules.iter().map(|(key, package)| (key.clone(), package.clone())));
    let mut lines = Vec::new();
    let mut pending = Vec::new();

    // C8: views.
    let rows = store::list(&mut Tx::PlatformFor(&mut tx, t), views)
        .await
        .map_err(|e| text(&e))?;
    let names: BTreeSet<String> = rows
        .iter()
        .filter_map(|r| str_of(r, "name"))
        .map(str::to_owned)
        .collect();
    for row in rows {
        let Some(definition) = row.get("definition") else {
            continue;
        };
        let Some(rewritten) = rewrite_definition(definition, &retired) else {
            continue;
        };
        let id = id_of(&row).map_err(|e| vec![e])?;
        let before = content_hash(views, &row);
        let body = Record::from_iter([("definition".to_owned(), rewritten)]);
        let written = pipeline
            .update(&mut Tx::PlatformFor(&mut tx, t), &request, views, id, body)
            .await
            .map_err(|e| vec![format!("{VIEWS} {}: {}", name_of(&row), described(&e))])?;
        restamp(
            &mut tx,
            scope,
            views,
            id,
            &before,
            &content_hash(views, &written.record),
        )
        .await
        .map_err(|e| text(&e))?;
        pending.extend(written.pending);
        lines.push((VIEWS, name_of(&row), "updated"));
    }

    // C8: slot assignments.
    for row in store::list(&mut Tx::PlatformFor(&mut tx, t), slots)
        .await
        .map_err(|e| text(&e))?
    {
        let Some(key) = component_target(&row).filter(|key| retired.contains_key(*key)) else {
            continue;
        };
        let id = id_of(&row).map_err(|e| vec![e])?;
        let slot = str_of(&row, "slot").unwrap_or_default();
        if key == ATTACHMENTS && !NO_ATTACHMENTS_VIEW.contains(&slot) && names.contains(ATTACHMENTS) {
            let body = Record::from_iter([("target".to_owned(), json!({"kind": "view", "ref": ATTACHMENTS}))]);
            let written = pipeline
                .update(&mut Tx::PlatformFor(&mut tx, t), &request, slots, id, body)
                .await
                .map_err(|e| vec![format!("{SLOTS} {}: {}", name_of(&row), described(&e))])?;
            pending.extend(written.pending);
            lines.push((SLOTS, name_of(&row), "updated"));
        } else {
            let written = pipeline
                .delete(&mut Tx::PlatformFor(&mut tx, t), &request, slots, id, true)
                .await
                .map_err(|e| vec![format!("{SLOTS} {}: {}", name_of(&row), described(&e))])?;
            pending.extend(written.pending);
            lines.push((SLOTS, name_of(&row), "deleted"));
        }
    }

    // C7: nothing may still name a retired key.
    let mut problems = Vec::new();
    for row in store::list(&mut Tx::PlatformFor(&mut tx, t), views)
        .await
        .map_err(|e| text(&e))?
    {
        let mut at = Vec::new();
        if let Some(nodes) = row.get("definition").and_then(|d| d.get("nodes")) {
            placements(nodes, "/definition/nodes", &retired, &mut at);
        }
        for (pointer, key) in at {
            problems.push(format!("{VIEWS} {} still places {key} at {pointer}", name_of(&row)));
        }
    }
    for (name, rows) in [(SLOTS, slots), (ROUTES, routes)] {
        for row in store::list(&mut Tx::PlatformFor(&mut tx, t), rows)
            .await
            .map_err(|e| text(&e))?
        {
            if let Some(key) = component_target(&row).filter(|key| retired.contains_key(*key)) {
                problems.push(format!("{name} {} still targets {key} at /target/ref", name_of(&row)));
            }
        }
    }
    if !problems.is_empty() {
        drop(pending);
        tx.rollback().await.map_err(|e| text(&e))?;
        return Err(problems);
    }

    // C7: the module rows leave the catalog.
    let rows = store::list(&mut Tx::PlatformFor(&mut tx, t), components)
        .await
        .map_err(|e| text(&e))?;
    for (key, package) in &modules {
        if let Some(row) = rows.iter().find(|r| str_of(r, "key") == Some(key.as_str())) {
            let id = id_of(row).map_err(|e| vec![e])?;
            let written = pipeline
                .delete(&mut Tx::PlatformFor(&mut tx, t), &request, components, id, true)
                .await
                .map_err(|e| vec![format!("{COMPONENTS} {key}: {}", described(&e))])?;
            pending.extend(written.pending);
            lines.push((COMPONENTS, key.clone(), "deleted"));
        }
        provenance::drop_package_row(&mut Tx::PlatformFor(&mut tx, t), package, COMPONENTS, key)
            .await
            .map_err(|e| text(&e))?;
    }
    pipeline
        .emitter()
        .outbox()
        .commit_platform(tx, pending)
        .await
        .map_err(|e| text(&e))?;
    for (collection, key, action) in lines {
        report(out, scope, collection, &key, action);
    }
    Ok(())
}

/// The platform transaction labelled [`TX`] that writes one tenant's rows, with the tenant's
/// export guard, as `kn ui reset` opens it: a platform writer's view write reads its ceilings in
/// it (spec p2/29 §8).
async fn begin<'db>(db: &'db Db, scope: &TenantScope) -> Result<PlatformTx<'db>, BoxError> {
    let mut tx = db.begin_platform(TX).await?;
    let target = kn_db::ExportWriteTarget::existing(scope.clone(), kn_db::ExportGuardMode::RowExclusive);
    tx.export_write_guards(None, &[target]).await?;
    Ok(tx)
}

/// The tenant's `components` rows a module put there: key → package key.
async fn module_components(tx: &mut PlatformTx<'_>, scope: &TenantScope) -> Result<Vec<(String, String)>, sqlx::Error> {
    sqlx::query_as::<_, (String, String)>(
        "SELECT natural_key, package_key FROM package_resource \
         WHERE tenant_id = $1 AND resource_type = $2 AND package_key <> $3 AND strpos(package_key, ':') = 0 \
         ORDER BY natural_key",
    )
    .bind(scope.id().as_uuid())
    .bind(COMPONENTS)
    .bind(provenance::CORE_PACKAGE)
    .fetch_all(tx.conn())
    .await
}

/// A package row the tenant had not changed (its recorded hash is the content's before the
/// rewrite) records the rewritten content's hash, so it still reads as unchanged.
pub(super) async fn restamp(
    tx: &mut PlatformTx<'_>,
    scope: &TenantScope,
    collection: &Collection,
    id: Uuid,
    before: &str,
    after: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE package_resource SET content_hash = $5, updated_at = now() \
         WHERE tenant_id = $1 AND resource_type = $2 AND resource_id = $3 AND content_hash = $4",
    )
    .bind(scope.id().as_uuid())
    .bind(collection.name())
    .bind(id)
    .bind(before)
    .bind(after)
    .execute(tx.conn())
    .await
    .map(drop)
}

/// A refusal with its field errors: their codes, pointers and diagnostics, never a value.
pub(super) fn described(error: &core_metadata::WriteError) -> String {
    use core_metadata::WriteError;
    match error {
        WriteError::Validation(errors) | WriteError::Rule(errors) | WriteError::View { errors, .. } => {
            let parts: Vec<String> = errors
                .iter()
                .map(|e| {
                    let diagnostic = e.meta.get("diagnostic").and_then(Value::as_str).unwrap_or_default();
                    format!("{} {} {diagnostic}", e.code(), e.pointer())
                        .trim_end()
                        .to_owned()
                })
                .collect();
            format!("{error}: {}", parts.join("; "))
        }
        other => other.to_string(),
    }
}

fn str_of<'r>(row: &'r Record, key: &str) -> Option<&'r str> {
    row.get(key).and_then(Value::as_str)
}

fn name_of(row: &Record) -> String {
    str_of(row, "name").unwrap_or_default().to_owned()
}

fn id_of(row: &Record) -> Result<Uuid, String> {
    str_of(row, "id")
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| "a row without an id".to_owned())
}

/// A slot's or route's `target.ref` when it is a component.
fn component_target(row: &Record) -> Option<&str> {
    let target = row.get("target")?;
    (target.get("kind").and_then(Value::as_str) == Some("component"))
        .then(|| target.get("ref").and_then(Value::as_str))
        .flatten()
}

/// Every component node under `nodes` whose type is retired: (pointer, key).
fn placements(nodes: &Value, at: &str, retired: &BTreeMap<String, String>, out: &mut Vec<(String, String)>) {
    let Some(list) = nodes.as_array() else { return };
    for (index, node) in list.iter().enumerate() {
        let here = format!("{at}/{index}");
        if let Some(kind) = node.get("type").and_then(Value::as_str)
            && retired.contains_key(kind)
        {
            out.push((format!("{here}/type"), kind.to_owned()));
        }
        if let Some(slots) = node.get("slots").and_then(Value::as_object) {
            for (name, children) in slots {
                placements(children, &format!("{here}/slots/{name}"), retired, out);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The closed table (C9–C11) and the rewrite. Pure: unit-tested beside the code.
// ---------------------------------------------------------------------------------------------

/// Every key the table maps, with its module.
const TABLE: [(&str, &str); 9] = [
    ("kn-files.attachments", "kn-files"),
    ("kn-observability.request-list", "kn-observability"),
    ("kn-observability.request-detail", "kn-observability"),
    ("kn-observability.log-list", "kn-observability"),
    ("kn-observability.metric-range", "kn-observability"),
    ("kn-observability.metric-summary", "kn-observability"),
    ("kn-observability.metric-chart", "kn-observability"),
    ("kn-observability.endpoint-table", "kn-observability"),
    ("kn-support.mail-body", "kn-support"),
];

/// `definition` with every retired node replaced, or `None` when it places none.
pub(crate) fn rewrite_definition(definition: &Value, retired: &BTreeMap<String, String>) -> Option<Value> {
    let nodes = definition.get("nodes")?;
    let mut found = Vec::new();
    placements(nodes, "", retired, &mut found);
    if found.is_empty() {
        return None;
    }
    let mut definition = definition.clone();
    let mut view = View::of(&definition);
    let nodes = definition.get("nodes").cloned().unwrap_or(Value::Array(Vec::new()));
    let rewritten = view.list(&nodes, retired);
    let object = definition.as_object_mut()?;
    object.insert("nodes".into(), rewritten);
    for (member, added) in [("state", view.state), ("sources", view.sources)] {
        let entry = object.entry(member).or_insert_with(|| Value::Object(Map::new()));
        if let Some(entry) = entry.as_object_mut() {
            entry.extend(added);
        }
    }
    Some(definition)
}

/// What a rewrite adds to one view, and the names and ids it already takes.
struct View {
    ids: BTreeSet<String>,
    names: BTreeSet<String>,
    state: Map<String, Value>,
    sources: Map<String, Value>,
    range: Option<(String, String)>,
}

impl View {
    fn of(definition: &Value) -> Self {
        let mut ids = BTreeSet::new();
        fn collect(nodes: &Value, ids: &mut BTreeSet<String>) {
            for node in nodes.as_array().into_iter().flatten() {
                if let Some(id) = node.get("id").and_then(Value::as_str) {
                    ids.insert(id.to_owned());
                }
                for children in node.get("slots").and_then(Value::as_object).into_iter().flatten() {
                    collect(children.1, ids);
                }
            }
        }
        collect(definition.get("nodes").unwrap_or(&Value::Null), &mut ids);
        let mut names = BTreeSet::new();
        for member in ["state", "sources", "actions"] {
            if let Some(map) = definition.get(member).and_then(Value::as_object) {
                names.extend(map.keys().cloned());
            }
        }
        Self {
            ids,
            names,
            state: Map::new(),
            sources: Map::new(),
            range: None,
        }
    }

    /// A node id from `base` no node of the view takes (`^[A-Za-z][A-Za-z0-9_-]{0,63}$`).
    fn id(&mut self, base: &str) -> String {
        let base: String = base.chars().take(56).collect();
        let mut id = base.clone();
        let mut n = 2;
        while self.ids.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        self.ids.insert(id.clone());
        id
    }

    /// A state or source name from `owner` (a node id) and `local` no member of the view takes
    /// (`^[a-z][A-Za-z0-9]*$`, at most 64).
    fn name(&mut self, owner: &str, local: &str) -> String {
        let mut base = String::new();
        for (index, part) in owner
            .split(|c: char| !c.is_ascii_alphanumeric())
            .chain(std::iter::once(local))
            .filter(|p| !p.is_empty())
            .enumerate()
        {
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                if index == 0 {
                    base.push(first.to_ascii_lowercase());
                } else {
                    base.push(first.to_ascii_uppercase());
                }
                base.extend(chars);
            }
        }
        let base: String = base.chars().take(58).collect();
        let mut name = base.clone();
        let mut n = 2;
        while self.names.contains(&name) {
            name = format!("{base}{n}");
            n += 1;
        }
        self.names.insert(name.clone());
        name
    }

    fn source(&mut self, owner: &str, local: &str, source: Value) -> String {
        let name = self.name(owner, local);
        self.sources.insert(name.clone(), source);
        name
    }

    fn state(&mut self, owner: &str, local: &str, max: u64) -> String {
        let name = self.name(owner, local);
        self.state.insert(
            name.clone(),
            json!({"schema": {"type": ["string", "null"], "maxLength": max}, "default": null}),
        );
        name
    }

    /// The view's one time range: the state every rewritten telemetry part reads.
    fn range(&mut self) -> (String, String) {
        if let Some(range) = &self.range {
            return range.clone();
        }
        let range = (self.state("range", "from", 64), self.state("range", "to", 64));
        self.range = Some(range.clone());
        range
    }

    fn range_query(&mut self) -> Map<String, Value> {
        let (from, to) = self.range();
        Map::from_iter([
            ("filter[from]".to_owned(), json!({"$state": from})),
            ("filter[to]".to_owned(), json!({"$state": to})),
        ])
    }

    fn list(&mut self, nodes: &Value, retired: &BTreeMap<String, String>) -> Value {
        let mut out = Vec::new();
        for node in nodes.as_array().into_iter().flatten() {
            let kind = node.get("type").and_then(Value::as_str);
            match kind.and_then(|k| retired.get(k).map(|m| (k, m))) {
                Some((key, module)) => {
                    let mut replaced = self.replace(node, key, module);
                    if let (Some(visible), Some(object)) = (node.get("visible"), replaced.as_object_mut()) {
                        object.insert("visible".into(), visible.clone());
                    }
                    out.push(replaced);
                    // The children of its slots stay on the page, after it.
                    for children in node.get("slots").and_then(Value::as_object).into_iter().flatten() {
                        if let Value::Array(children) = self.list(children.1, retired) {
                            out.extend(children);
                        }
                    }
                }
                None => {
                    let mut node = node.clone();
                    if let Some(slots) = node.get_mut("slots").and_then(Value::as_object_mut) {
                        for children in slots.values_mut() {
                            *children = self.list(children, retired);
                        }
                    }
                    out.push(node);
                }
            }
        }
        Value::Array(out)
    }

    /// The replacement of one retired node, with its id.
    fn replace(&mut self, node: &Value, key: &str, module: &str) -> Value {
        let id = node.get("id").and_then(Value::as_str).unwrap_or("part").to_owned();
        let empty = Map::new();
        let props = node.get("props").and_then(Value::as_object).unwrap_or(&empty);
        match key {
            "kn-files.attachments" => self.attachments(&id, props),
            "kn-observability.metric-range" => self.metric_range(&id, props),
            "kn-observability.metric-summary" => self.metric_summary(&id, props),
            "kn-observability.metric-chart" => self.metric_chart(&id, props),
            "kn-observability.endpoint-table" => self.endpoint_table(&id, props),
            "kn-observability.request-list" => self.request_list(&id),
            "kn-observability.log-list" => self.log_list(&id),
            "kn-observability.request-detail" => self.request_detail(&id, props),
            "kn-support.mail-body" => mail_body(&id, props),
            _ => component(
                &id,
                "kn.empty-state",
                "1.1.0",
                json!({"title": format!("This part came from {module} and is no longer available")}),
                None,
            ),
        }
    }

    fn attachments(&mut self, id: &str, props: &Map<String, Value>) -> Value {
        let collection = props
            .get("collection")
            .cloned()
            .unwrap_or(json!({"$route": "collection"}));
        let record = props.get("record").cloned().unwrap_or(json!({"$route": "id"}));
        let source = self.source(
            id,
            "attachments",
            json!({
                "kind": "module-route", "module": "kn-files", "route": "attachments",
                "query": {"filter[collection]": collection, "filter[record]": record},
                "pageSize": 50, "activation": "control",
            }),
        );
        let editable = json!({"$source": source, "path": ["meta", "editable"]});
        let message = |key: &str| json!({"$message": format!("module.kn-files.{key}")});
        let columns = json!([
            {"label": message("column.name"), "path": ["attributes", "name"], "format": "text"},
            {"label": message("column.size"), "path": ["attributes", "size"], "format": "bytes"},
            {"label": message("column.added"), "path": ["attributes", "createdAt"], "format": "datetime"},
        ]);
        let download = json!({"kind": "moduleRoute", "label": message("download"), "module": "kn-files",
                              "route": "content", "params": [["id"]], "save": true});
        let delete = json!({"kind": "moduleRoute", "label": message("delete"), "module": "kn-files",
                            "route": "attachment", "method": "DELETE", "params": [["id"]],
                            "confirm": "module.kn-files.delete.confirm"});
        let table = |actions: Value| {
            json!({"source": source, "columns": columns, "rowActions": actions,
                   "label": message("title"), "empty": "module.kn-files.empty"})
        };
        let upload = component(
            &self.id(&format!("{id}-upload")),
            "kn.upload-button",
            "1.0.0",
            json!({"module": "kn-files", "route": "attachments", "complete": "completions", "type": "attachments",
                   "label": message("upload"), "attributes": {"collection": collection, "record": record}}),
            Some(editable.clone()),
        );
        let list = component(
            &self.id(&format!("{id}-list")),
            "kn.data-table",
            "1.1.0",
            table(json!([download, delete])),
            Some(editable.clone()),
        );
        let read_only = component(
            &self.id(&format!("{id}-list-read-only")),
            "kn.data-table",
            "1.1.0",
            table(json!([download])),
            Some(json!({"$formula": "editable = false", "inputs": {"editable": editable}})),
        );
        container(
            id,
            "kn.section",
            json!({"title": message("title")}),
            vec![upload, list, read_only],
        )
    }

    fn metric_range(&mut self, id: &str, props: &Map<String, Value>) -> Value {
        let presets = props.get("ranges").cloned().unwrap_or(json!(METRIC_PRESETS));
        let default = props.get("defaultRange").cloned().unwrap_or(json!("24h"));
        self.range_input(id, presets, default)
    }

    fn range_input(&mut self, id: &str, presets: Value, default: Value) -> Value {
        let (from, to) = self.range();
        component(
            id,
            "kn.date-range-input",
            "1.0.0",
            json!({"fromState": from, "toState": to, "presets": presets, "defaultPreset": default,
                   "custom": true, "label": obs("range.label")}),
            None,
        )
    }

    fn metric_summary(&mut self, id: &str, props: &Map<String, Value>) -> Value {
        let query = self.range_query();
        let source = self.source(
            id,
            "summary",
            json!({"kind": "module-route", "module": OBS, "route": "metrics-summary", "query": query}),
        );
        let tiles: Vec<String> = props
            .get("tiles")
            .and_then(Value::as_array)
            .map(|t| t.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_else(|| TILES.iter().map(|t| t.0.to_owned()).collect());
        let mut children = Vec::new();
        for tile in tiles {
            let Some((name, path, format, good)) = TILES.iter().find(|t| t.0 == tile) else {
                continue;
            };
            let mut at = vec![json!("data"), json!("attributes")];
            at.extend(path.iter().map(|p| json!(p)));
            let format: Value = serde_json::from_str(format).unwrap_or(Value::Null);
            children.push(component(
                &self.id(&format!("{id}-{name}")),
                "kn.stat",
                "1.0.0",
                json!({"label": obs(&format!("metric.{name}")), "value": {"$source": source, "path": at},
                       "format": format, "goodDirection": good}),
                None,
            ));
        }
        container(id, "kn.grid", json!({}), children)
    }

    fn metric_chart(&mut self, id: &str, props: &Map<String, Value>) -> Value {
        let metric = props.get("metric").and_then(Value::as_str).unwrap_or("requests");
        let (metric, default_kind, format, title) = CHARTS.iter().find(|c| c.0 == metric).copied().unwrap_or(CHARTS[0]);
        let kind = props.get("kind").cloned().unwrap_or(json!(default_kind));
        let title = props.get("title").cloned().unwrap_or(obs(title));
        let mut query = self.range_query();
        query.insert("filter[metric]".into(), json!(metric));
        let source = self.source(
            id,
            "series",
            json!({"kind": "module-route", "module": OBS, "route": "metrics-series", "query": query}),
        );
        let label = if metric == "latency" { "quantile" } else { "metric" };
        let format: Value = serde_json::from_str(format).unwrap_or(Value::Null);
        component(
            id,
            "kn.chart",
            "1.0.0",
            json!({"title": title, "source": source, "kind": kind, "rows": ["data"],
                   "points": ["attributes", "points"], "x": ["at"], "xType": "time",
                   "seriesLabel": ["attributes", label],
                   "measures": [{"value": ["value"], "label": obs("chart.values"), "format": format}]}),
            None,
        )
    }

    fn endpoint_table(&mut self, id: &str, props: &Map<String, Value>) -> Value {
        let mut query = self.range_query();
        query.insert("sort".into(), props.get("sort").cloned().unwrap_or(json!("-requests")));
        if props.get("hasErrors").and_then(Value::as_bool) == Some(true) {
            query.insert("filter[hasErrors]".into(), json!("true"));
        }
        let size = props.get("limit").and_then(Value::as_u64).unwrap_or(20);
        let source = self.source(
            id,
            "endpoints",
            json!({"kind": "module-route", "module": OBS, "route": "metrics-endpoints", "query": query,
                   "pageSize": size}),
        );
        let wanted: Vec<&str> = props
            .get("columns")
            .and_then(Value::as_array)
            .map(|c| c.iter().filter_map(Value::as_str).collect())
            .unwrap_or_else(|| ENDPOINT_COLUMNS.iter().map(|c| c.0).collect());
        let columns: Vec<Value> = wanted
            .iter()
            .filter_map(|w| ENDPOINT_COLUMNS.iter().find(|c| c.0 == *w))
            .map(|(_, label, path, format)| column(label, path, format))
            .collect();
        component(
            id,
            "kn.data-table",
            "1.1.0",
            json!({"source": source, "columns": columns, "rowKey": ["id"],
                   "rowActions": [{"kind": "navigate", "label": obs("open-requests"),
                                   "route": "kn-observability.endpoint-requests",
                                   "params": {"method": ["attributes", "method"], "endpoint": ["attributes", "route"]}}],
                   "label": obs("endpoints.title"), "empty": format!("{OBS_MESSAGES}empty")}),
            None,
        )
    }

    /// Text filters over `filters` (state name local, query member, label): the inputs' grid
    /// and the query members.
    fn filters(&mut self, id: &str, filters: &[(&str, &str)]) -> (Value, Map<String, Value>) {
        let mut query = self.range_query();
        let mut inputs = Vec::new();
        for (filter, label) in filters {
            let state = self.state(id, filter, 200);
            query.insert(format!("filter[{filter}]"), json!({"$state": state}));
            inputs.push(component(
                &self.id(&format!("{id}-filter-{filter}")),
                "kn.text-input",
                "1.0.0",
                json!({"state": state, "label": obs(label), "maxLength": 200}),
                None,
            ));
        }
        let grid = container(&self.id(&format!("{id}-filters")), "kn.grid", json!({}), inputs);
        (grid, query)
    }

    fn request_list(&mut self, id: &str) -> Value {
        let range = self.id(&format!("{id}-range"));
        let range = self.range_input(&range, json!(REQUEST_PRESETS), json!("1h"));
        let (filters, query) = self.filters(id, &REQUEST_FILTERS);
        let source = self.source(
            id,
            "requests",
            json!({"kind": "module-route", "module": OBS, "route": "requests", "query": query, "pageSize": 50}),
        );
        let columns: Vec<Value> = REQUEST_COLUMNS
            .iter()
            .map(|(label, path, format)| column(label, path, format))
            .collect();
        let table = component(
            &self.id(&format!("{id}-requests")),
            "kn.data-table",
            "1.1.0",
            json!({"source": source, "columns": columns, "rowKey": ["id"], "rowActions": [open_request()],
                   "label": obs("requests.title"), "empty": format!("{OBS_MESSAGES}empty")}),
            None,
        );
        container(id, "kn.stack", json!({}), vec![range, filters, table])
    }

    fn log_list(&mut self, id: &str) -> Value {
        let range = self.id(&format!("{id}-range"));
        let range = self.range_input(&range, json!(REQUEST_PRESETS), json!("1h"));
        let (filters, query) = self.filters(id, &LOG_FILTERS);
        let source = self.source(
            id,
            "logs",
            json!({"kind": "module-route", "module": OBS, "route": "logs", "query": query, "pageSize": 100}),
        );
        let table = component(
            &self.id(&format!("{id}-logs")),
            "kn.data-table",
            "1.1.0",
            json!({"source": source, "columns": log_columns(), "rowKey": ["id"], "rowActions": [open_request()],
                   "label": obs("logs.title"), "empty": format!("{OBS_MESSAGES}empty")}),
            None,
        );
        container(id, "kn.stack", json!({}), vec![range, filters, table])
    }

    fn request_detail(&mut self, id: &str, props: &Map<String, Value>) -> Value {
        let trace = props.get("traceId").cloned().unwrap_or(json!({"$route": "traceId"}));
        let span = self.state(id, "span", 64);
        let source = |route: &str, params: Value| json!({"kind": "module-route", "module": OBS, "route": route, "params": params});
        let mut detail = source("request", json!([trace]));
        detail["activation"] = json!("control");
        let detail = self.source(id, "trace", detail);
        let spans = self.source(id, "spans", source("request-spans", json!([trace])));
        let chosen = self.source(
            id,
            "selectedSpan",
            source("request-span", json!([trace, {"$state": span}])),
        );
        let logs = self.source(
            id,
            "logs",
            json!({"kind": "module-route", "module": OBS, "route": "logs",
                   "query": {"filter[traceId]": trace}, "pageSize": 100}),
        );
        let too_large = json!({
            "kind": "text", "id": self.id(&format!("{id}-too-large")),
            "visible": {"$formula": "code = 'TELEMETRY_ANSWER_TOO_LARGE'",
                        "inputs": {"code": {"$source": detail, "path": ["error", "code"]}}},
            "value": obs("detail.too-large"),
        });
        let facts = component(
            &self.id(&format!("{id}-facts")),
            "kn.property-list",
            "1.0.0",
            json!({"value": {"$source": detail, "path": ["data", "attributes", "entries", 0]},
                   "title": obs("request.title")}),
            None,
        );
        let tree = component(
            &self.id(&format!("{id}-spans")),
            "kn.interval-tree",
            "1.0.0",
            json!({"source": spans, "id": ["id"], "parent": ["attributes", "parentSpanId"],
                   "start": ["attributes", "startedAt"], "duration": ["attributes", "durationMs"],
                   "label": ["attributes", "name"], "select": span, "title": obs("tab.spans")}),
            None,
        );
        let attributes = component(
            &self.id(&format!("{id}-attributes")),
            "kn.property-list",
            "1.0.0",
            json!({"value": {"$source": chosen, "path": ["data", "attributes", "attributes"]},
                   "title": obs("attributes")}),
            None,
        );
        let lines = component(
            &self.id(&format!("{id}-logs")),
            "kn.data-table",
            "1.1.0",
            json!({"source": logs, "columns": log_columns(), "rowKey": ["id"], "label": obs("tab.logs"),
                   "empty": format!("{OBS_MESSAGES}empty")}),
            None,
        );
        let section = |view: &mut Self, local: &str, title: &str, child: Value| {
            container(
                &view.id(&format!("{id}-{local}")),
                "kn.section",
                json!({"title": obs(title)}),
                vec![child],
            )
        };
        let spans_section = section(self, "spans-section", "tab.spans", tree);
        let attributes_section = section(self, "attributes-section", "attributes", attributes);
        let logs_section = section(self, "logs-section", "tab.logs", lines);
        container(
            id,
            "kn.stack",
            json!({}),
            vec![too_large, facts, spans_section, attributes_section, logs_section],
        )
    }
}

const OBS: &str = "kn-observability";
const OBS_MESSAGES: &str = "module.kn-observability.";
const METRIC_PRESETS: [&str; 5] = ["1h", "6h", "24h", "7d", "30d"];
const REQUEST_PRESETS: [&str; 4] = ["1h", "6h", "24h", "7d"];

/// `metric-summary`'s tiles: (tile, path under `attributes`, format, good direction).
const TILES: [(&str, &[&str], &str, &str); 10] = [
    ("requests", &["requests"], r#"{"kind":"integer"}"#, "up"),
    ("errorRate", &["errorRate"], r#"{"kind":"percent","digits":2}"#, "down"),
    ("clientErrors", &["clientErrors"], r#"{"kind":"integer"}"#, "down"),
    ("serverErrors", &["serverErrors"], r#"{"kind":"integer"}"#, "down"),
    ("authFailures", &["authFailures"], r#"{"kind":"integer"}"#, "down"),
    ("rateLimited", &["rateLimited"], r#"{"kind":"integer"}"#, "down"),
    (
        "avg",
        &["latencyMs", "avg"],
        r#"{"kind":"duration","unit":"ms","digits":1}"#,
        "down",
    ),
    (
        "p50",
        &["latencyMs", "p50"],
        r#"{"kind":"duration","unit":"ms","digits":1}"#,
        "down",
    ),
    (
        "p95",
        &["latencyMs", "p95"],
        r#"{"kind":"duration","unit":"ms","digits":1}"#,
        "down",
    ),
    (
        "p99",
        &["latencyMs", "p99"],
        r#"{"kind":"duration","unit":"ms","digits":1}"#,
        "down",
    ),
];

/// `metric-chart`'s metrics: (metric, default kind, format, default title).
const CHARTS: [(&str, &str, &str, &str); 6] = [
    ("requests", "area", r#"{"kind":"number","digits":2}"#, "chart.requests"),
    (
        "latency",
        "line",
        r#"{"kind":"duration","unit":"ms","digits":1}"#,
        "chart.latency",
    ),
    (
        "server-errors",
        "bar",
        r#"{"kind":"number","digits":2}"#,
        "chart.server-errors",
    ),
    (
        "client-errors",
        "bar",
        r#"{"kind":"number","digits":2}"#,
        "chart.client-errors",
    ),
    (
        "auth-failures",
        "bar",
        r#"{"kind":"number","digits":2}"#,
        "chart.auth-failures",
    ),
    (
        "rate-limited",
        "bar",
        r#"{"kind":"number","digits":2}"#,
        "chart.rate-limited",
    ),
];

/// `endpoint-table`'s columns: (column, label, path under `attributes`, format).
const ENDPOINT_COLUMNS: [(&str, &str, &[&str], &str); 10] = [
    ("route", "column.route", &["route"], "text"),
    ("method", "column.method", &["method"], "text"),
    ("requests", "column.requests", &["requests"], "number"),
    ("errors", "column.errors", &["serverErrors"], "number"),
    ("errorRate", "column.error-rate", &["errorRate"], "number"),
    ("statuses", "column.statuses", &["statuses"], "text"),
    ("p50", "column.p50", &["latencyMs", "p50"], "duration"),
    ("p95", "column.p95", &["latencyMs", "p95"], "duration"),
    ("p99", "column.p99", &["latencyMs", "p99"], "duration"),
    ("avg", "column.avg", &["latencyMs", "avg"], "duration"),
];

const REQUEST_COLUMNS: [(&str, &[&str], &str); 7] = [
    ("column.time", &["startedAt"], "datetime"),
    ("column.method", &["method"], "text"),
    ("column.path", &["path"], "text"),
    ("column.route", &["route"], "text"),
    ("column.status", &["status"], "status"),
    ("column.duration", &["durationMs"], "duration"),
    ("column.trace", &["traceId"], "text"),
];

const REQUEST_FILTERS: [(&str, &str); 6] = [
    ("method", "filter.method"),
    ("status", "filter.status"),
    ("path", "filter.path"),
    ("route", "filter.route"),
    ("user", "filter.user"),
    ("requestId", "filter.request-id"),
];

const LOG_FILTERS: [(&str, &str); 4] = [
    ("level", "filter.level"),
    ("service", "filter.service"),
    ("q", "filter.q"),
    ("traceId", "filter.trace-id"),
];

fn obs(key: &str) -> Value {
    json!({"$message": format!("{OBS_MESSAGES}{key}")})
}

fn column(label: &str, path: &[&str], format: &str) -> Value {
    let mut at = vec![json!("attributes")];
    at.extend(path.iter().map(|p| json!(p)));
    json!({"label": obs(label), "path": at, "format": format})
}

fn log_columns() -> Vec<Value> {
    vec![
        column("column.timestamp", &["timestamp"], "datetime"),
        column("column.level", &["level"], "status"),
        column("column.service", &["service"], "text"),
        column("column.message", &["message"], "text"),
    ]
}

fn open_request() -> Value {
    json!({"kind": "navigate", "label": obs("open"), "route": "kn-observability.request",
           "params": {"traceId": ["attributes", "traceId"]}})
}

/// `kn-support.mail-body` (C11): `kn.html-document`, `html` as its `content`.
fn mail_body(id: &str, props: &Map<String, Value>) -> Value {
    let mut mapped = Map::new();
    if let Some(html) = props.get("html") {
        mapped.insert("content".into(), html.clone());
    }
    if let Some(blocked) = props.get("blockedImages") {
        mapped.insert("blockedImages".into(), blocked.clone());
    }
    // The frame's height is a literal now: a binding of it keeps the default.
    if let Some(height) = props.get("height").filter(|h| h.is_u64()) {
        mapped.insert("height".into(), height.clone());
    }
    component(id, "kn.html-document", "1.0.0", Value::Object(mapped), None)
}

fn component(id: &str, kind: &str, version: &str, props: Value, visible: Option<Value>) -> Value {
    let mut node = json!({"kind": "component", "id": id, "type": kind, "componentVersion": version});
    if let Some(visible) = visible {
        node["visible"] = visible;
    }
    node["props"] = props;
    node["slots"] = json!({});
    node["events"] = json!({});
    node
}

fn container(id: &str, kind: &str, props: Value, children: Vec<Value>) -> Value {
    let mut node = component(id, kind, "1.1.0", props, None);
    node["slots"] = json!({"children": children});
    node
}

#[cfg(test)]
mod tests;
