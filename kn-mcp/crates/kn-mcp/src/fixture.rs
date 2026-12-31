//! A platform for the unit tests: one tenant whose catalog reads are answered as core answers them
//! (filters, sparse fieldsets, pages), whatever order they arrive in.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use futures::future::BoxFuture;
use http::{Method, StatusCode};
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use crate::cache::{CatalogCache, Follower, Key, Shape};
use crate::metrics::Metrics;
use crate::parts::Kept;
use crate::platform::{Api, ApiCall, ApiError};
use crate::settings::CacheLimits;

/// One request a [`Tenant`] was sent.
#[derive(Clone, Debug)]
pub(crate) struct Sent {
    pub(crate) call: ApiCall,
    pub(crate) at: Instant,
    pub(crate) answered: Option<Instant>,
}

impl Sent {
    pub(crate) fn path(&self) -> String {
        self.call.segments.join("/")
    }

    pub(crate) fn query(&self, name: &str) -> Option<&str> {
        self.call
            .query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// The catalog part this request reads, `None` for a request that is no catalog read.
    pub(crate) fn part(&self) -> Option<String> {
        if self.call.method != Method::GET {
            return None;
        }
        Some(match self.path().as_str() {
            "me/permissions" => "permissions".to_owned(),
            "me" => "me".to_owned(),
            "launchable-flows" if self.query("filter[name]").is_none() => "flows".to_owned(),
            "module-actions" => "actions".to_owned(),
            "admin/config/types" => "types".to_owned(),
            "collection-definitions" => {
                match (
                    self.query("fields[collection-definitions]")?,
                    self.query("filter[name]")
                        .or_else(|| self.query("filter[name][in]")),
                ) {
                    (crate::parts::INDEX_FIELDS, None) => "index".to_owned(),
                    (crate::parts::SUMMARY_FIELDS, None) => "summary".to_owned(),
                    (crate::parts::DEFINITION_FIELDS, None) => "definitions".to_owned(),
                    (crate::parts::DEFINITION_FIELDS, Some(names)) => format!("definition:{names}"),
                    other => panic!("no part reads {other:?}"),
                }
            }
            _ => return None,
        })
    }
}

/// What the tenant holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct Rows {
    pub(crate) definitions: Vec<Value>,
    pub(crate) permissions: Value,
    pub(crate) flows: Vec<Value>,
    pub(crate) actions: Vec<Value>,
    pub(crate) types: Value,
    /// The answers of other paths, or in place of a catalog read's.
    pub(crate) answers: BTreeMap<String, Result<Value, ApiError>>,
}

/// The platform.
pub(crate) struct Tenant {
    pub(crate) rows: Mutex<Rows>,
    sent: Mutex<Vec<Sent>>,
    /// How long each request takes.
    pub(crate) delay: Duration,
}

pub(crate) fn refused(status: StatusCode) -> ApiError {
    ApiError::Api {
        status,
        errors: vec![json!({"status": status.as_str(), "code": "REFUSED"})],
    }
}

impl Tenant {
    pub(crate) fn new(rows: Rows) -> Self {
        Self {
            rows: Mutex::new(rows),
            sent: Mutex::default(),
            delay: Duration::ZERO,
        }
    }

    pub(crate) fn slow(rows: Rows, delay: Duration) -> Self {
        Self {
            delay,
            ..Self::new(rows)
        }
    }

    pub(crate) fn change(&self, change: impl FnOnce(&mut Rows)) {
        change(&mut self.rows.lock().unwrap());
    }

    /// What was sent since the last call of this.
    pub(crate) fn take(&self) -> Vec<Sent> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }

    /// The catalog parts read since the last [`Self::take`], sorted, and the other requests in
    /// order.
    pub(crate) fn take_parts(&self) -> (Vec<String>, Vec<String>) {
        let (mut parts, mut others) = (Vec::new(), Vec::new());
        for sent in self.take() {
            match sent.part() {
                Some(part) => parts.push(part),
                None => others.push(format!("{} {}", sent.call.method, sent.path())),
            }
        }
        parts.sort();
        (parts, others)
    }

    fn answer_of(&self, call: &ApiCall) -> Result<Value, ApiError> {
        let rows = self.rows.lock().unwrap();
        let path = call.segments.join("/");
        if let Some(answer) = rows.answers.get(&path) {
            return answer.clone();
        }
        let query = |name: &str| {
            call.query
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        Ok(match path.as_str() {
            "me" => json!({"data": {"type": "users", "id": "u-1"}}),
            "me/permissions" => json!({"data": {"attributes": rows.permissions}}),
            "launchable-flows" => json!({"data": rows.flows.iter().filter(|flow| {
                query("filter[name]").is_none_or(|name| flow["attributes"]["name"] == name)
            }).collect::<Vec<_>>()}),
            "module-actions" => json!({"data": rows.actions}),
            "admin/config/types" => rows.types.clone(),
            "collection-definitions" => {
                let fields = query("fields[collection-definitions]");
                let mut found: Vec<Value> = rows
                    .definitions
                    .iter()
                    .filter(|row| {
                        let name = row["id"].as_str().unwrap();
                        query("filter[name]").is_none_or(|one| one == name)
                            && query("filter[name][in]")
                                .is_none_or(|some| some.split(',').any(|one| one == name))
                    })
                    .cloned()
                    .collect();
                for row in &mut found {
                    row["attributes"].as_object_mut().unwrap().retain(|key, _| {
                        fields.is_none_or(|fields| fields.split(',').any(|field| field == key))
                    });
                }
                let size: usize = query("page[size]").map_or(20, |v| v.parse().unwrap());
                let number: usize = query("page[number]").map_or(1, |v| v.parse().unwrap());
                let total = found.len();
                let page: Vec<Value> = found
                    .into_iter()
                    .skip((number - 1) * size)
                    .take(size)
                    .collect();
                let mut document = json!({"data": page, "links": {}});
                if number * size < total {
                    document["links"]["next"] = json!("next");
                }
                document
            }
            path => match rows
                .definitions
                .iter()
                .find(|row| path.strip_prefix("collection-definitions/") == row["id"].as_str())
            {
                Some(row) => json!({"data": row}),
                None if path.starts_with("collection-definitions/") => {
                    return Err(refused(StatusCode::NOT_FOUND));
                }
                None => json!({"data": []}),
            },
        })
    }
}

impl Api for Tenant {
    fn send<'a>(&'a self, call: ApiCall) -> BoxFuture<'a, Result<Value, ApiError>> {
        Box::pin(async move {
            let place = {
                let mut sent = self.sent.lock().unwrap();
                sent.push(Sent {
                    call: call.clone(),
                    at: Instant::now(),
                    answered: None,
                });
                sent.len() - 1
            };
            // The platform reads its state when the request reaches it.
            let answer = self.answer_of(&call);
            if self.delay.is_zero() {
                tokio::task::yield_now().await;
            } else {
                tokio::time::sleep(self.delay).await;
            }
            if let Some(sent) = self.sent.lock().unwrap().get_mut(place) {
                sent.answered = Some(Instant::now());
            }
            answer
        })
    }
}

/// `principal-permissions` attributes: the system permissions held, and each collection's
/// create, read, edit and delete.
pub(crate) fn permissions(system: &[&str], objects: &[(&str, [bool; 4])]) -> Value {
    let system: Map<String, Value> = system
        .iter()
        .map(|name| ((*name).to_owned(), json!(true)))
        .collect();
    let objects: Map<String, Value> = objects
        .iter()
        .map(|(name, [create, read, edit, delete])| {
            (
                (*name).to_owned(),
                json!({"canCreate": create, "canRead": read, "canEdit": edit, "canDelete": delete}),
            )
        })
        .collect();
    json!({"systemPermissions": system, "objectPermissions": objects, "fieldPermissions": {}})
}

/// A name the caller of [`rows`] may not read.
pub(crate) const HIDDEN: &str = "salaries";

/// A tenant with `orders` (references `customers`), `customers`, `notes` (read only), the system
/// collections `users` and `flow-runs`, and [`HIDDEN`]; its caller holds every system permission
/// a tool needs.
pub(crate) fn rows() -> Rows {
    use crate::catalog::tests::{definition, types_document};
    let text = json!({"type": "string"});
    let all = [true; 4];
    let read = [false, true, false, false];
    Rows {
        definitions: vec![
            definition(
                "customers",
                false,
                json!({"description": "Who buys", "properties": {"name": text}}),
            ),
            definition("flow-runs", true, json!({"properties": {"status": text}})),
            definition("notes", false, json!({"properties": {"body": text}})),
            definition(
                "orders",
                false,
                json!({"description": "What was sold", "required": ["title"], "properties": {
                    "title": text,
                    "customer": {"type": "string", "x-kn-ref": {"type": "customers", "by": "id"}}
                }}),
            ),
            definition(
                HIDDEN,
                false,
                json!({"description": "Who earns what", "properties": {"amount": {"type": "number"}}}),
            ),
            definition("users", true, json!({"properties": {"email": text}})),
        ],
        permissions: permissions(
            &[
                "VIEW_SETUP",
                "CUSTOMIZE_APPLICATION",
                "MANAGE_WORKFLOWS",
                "VIEW_ALL_DATA",
                "VIEW_ANALYTICS",
                "GENERATE_DOCUMENTS",
                "CREATE_REPORTS",
                "SHARE_REPORTS",
                "MANAGE_USERS",
            ],
            &[
                ("orders", all),
                ("customers", all),
                ("notes", read),
                ("users", read),
                ("flow-runs", read),
                (HIDDEN, [false; 4]),
            ],
        ),
        flows: vec![crate::automation::tests::flow("f-1", "alpha")],
        actions: vec![crate::automation::tests::action("acme.refund", false)],
        types: types_document(&[("global-picklists", true, true), ("flows", true, false)]),
        answers: BTreeMap::from([
            (
                "agent-record-pages/orders".to_owned(),
                Ok(
                    json!({"data": {"type": "agent-record-pages", "id": "orders", "attributes": {
                "page": "assigned", "view": "tenant.orders", "params": [], "routes": [],
                "definition": table_view("orders", &["title"])}}}),
                ),
            ),
            (
                "reports/rpt_0000000000000000000001".to_owned(),
                Ok(
                    json!({"data": {"type": "reports", "id": "rpt_0000000000000000000001",
                "attributes": {"page": report_page("Won deals")}}}),
                ),
            ),
        ]),
    }
}

/// A cache whose followers are synchronized.
pub(crate) fn cache_of(limits: CacheLimits) -> CatalogCache {
    let (_fixed, limits) = tokio::sync::watch::channel(limits);
    let cache = CatalogCache::new(limits, Metrics::global());
    cache.synchronized(Follower::Config);
    cache.synchronized(Follower::Invalidations);
    cache
}

/// Caller `n` of tenant `tenant`.
pub(crate) fn key(n: u8, tenant: u128) -> Key {
    Key {
        token: [n; 32],
        tenant: uuid::Uuid::from_u128(tenant),
        user: uuid::Uuid::from_u128(1_000 + u128::from(n)),
        shape: Shape {
            max_collections: 500,
            max_flows: 500,
            max_action_tools: 50,
        },
    }
}

/// `cache` for [`key`]`(1, 1)`.
pub(crate) fn kept(cache: &CatalogCache) -> Kept {
    Kept {
        cache: cache.clone(),
        key: key(1, 1),
    }
}

/// A `show_view` definition with one table of `collection`.
pub(crate) fn table_view(collection: &str, select: &[&str]) -> Value {
    json!({"schemaVersion": 1, "state": {}, "actions": {},
        "sources": {"rows": {"kind": "query", "collection": collection, "select": select, "pageSize": 20}},
        "nodes": [{"kind": "component", "id": "t", "type": "kn.data-table", "componentVersion": "1.2.0",
            "props": {"source": "rows", "columns": [{"label": "First", "path": ["attributes", select.first().unwrap()]}]},
            "slots": {}, "events": {}}]})
}

/// A report's page (`report-page.v1`) as core serves it.
pub(crate) fn report_page(title: &str) -> Value {
    json!({"title": title, "description": null, "parameters": [], "actions": [],
        "datasets": [{"key": "deals", "title": title, "kind": "groups", "status": "ok",
            "source": "deals", "drill": true}],
        "layout": {"schemaVersion": 1, "state": {}, "actions": {},
            "sources": {"deals": {"kind": "report", "dataset": "deals"}}, "nodes": []}})
}

/// Every tool name of this binary, one module action's included.
pub(crate) fn every_tool() -> Vec<String> {
    crate::catalog::TOOL_NAMES
        .iter()
        .chain(crate::view::VIEW_TOOL_NAMES.iter())
        .chain(crate::automation::AUTOMATION_TOOL_NAMES.iter())
        .copied()
        .chain([
            crate::components::DESCRIBE_VIEW_COMPONENTS,
            crate::describe::DESCRIBE_TOOL,
            crate::reports::DESCRIBE_REPORT_FORMAT,
            "acme.refund",
        ])
        .map(str::to_owned)
        .chain(
            crate::operations::GENERATED
                .iter()
                .map(|operation| operation.name.clone()),
        )
        .chain(
            crate::operations::DRAFTS
                .iter()
                .map(|operation| operation.draft_name.clone()),
        )
        .collect()
}

/// The address a test calls `tool` at: the user address when it is on both, or on neither.
pub(crate) fn address_of(tool: &str) -> crate::servers::Address {
    crate::servers::addresses(tool)
        .first()
        .copied()
        .unwrap_or_default()
}

/// Arguments `tool` takes, about [`rows`]'s `orders`.
pub(crate) fn arguments(tool: &str) -> Value {
    let id = "ord_0000000000000000000001";
    // The write tools' `relationships` take a UUID.
    let customer = "01900000-0000-7000-8000-000000000001";
    match tool {
        "describe_collection" | "list_records" => json!({"collection": "orders"}),
        "get_record" | "delete_record" | "submit_for_approval" => {
            json!({"collection": "orders", "id": id})
        }
        "create_record" => json!({"collection": "orders", "attributes": {"title": "A"},
            "relationships": {"customer": customer}}),
        "update_record" => {
            json!({"collection": "orders", "id": id, "relationships": {"customer": customer}})
        }
        "seed_records" => {
            json!({"collection": "orders", "matchOn": ["title"], "records": [{"attributes": {"title": "A"}}]})
        }
        "describe_config_type" | "list_config_items" => json!({"type": "global-picklists"}),
        "plan_config" => {
            json!({"items": [{"configType": "global-picklists", "content": {"name": "a", "values": [{"value": "low"}]}}]})
        }
        "get_config_item" => json!({"type": "global-picklists", "name": "a"}),
        "show_view" => json!({"definition": table_view("orders", &["title"])}),
        "show_record" => json!({"collection": "orders", "id": id}),
        "view_open" => json!({"definition": table_view("orders", &["title"]), "params": {},
            "routes": [], "origin": "agent", "context": {"now": "2026-12-27T10:00:00Z",
            "timeZone": "UTC", "locale": "en-US", "sizeClass": "regular", "weekStart": 1}}),
        "show_report" => json!({"report": "rpt_0000000000000000000001"}),
        "view_request" => json!({"method": "GET", "path": "/api/orders"}),
        "describe_flow" | "run_flow" => json!({"flow": "alpha"}),
        "search" => json!({"query": "a"}),
        "get_flow_run" => json!({"id": id}),
        "acme.refund" => json!({"parameters": {"n": 1}}),
        "describe_tool" => json!({"tool": "list_records"}),
        _ => json!({}),
    }
}

/// Collects the text of every log event of the running thread.
#[derive(Clone, Default)]
pub(crate) struct Logs(std::sync::Arc<Mutex<String>>);

impl Logs {
    pub(crate) fn text(&self) -> String {
        self.0.lock().unwrap().clone()
    }
}

impl tracing::field::Visit for Logs {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        write!(self.0.lock().unwrap(), "{}={value:?} ", field.name()).unwrap();
    }
}

impl tracing::Subscriber for Logs {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, attributes: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        attributes.record(&mut self.clone());
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        values.record(&mut self.clone());
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
        self.0.lock().unwrap().push('\n');
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
