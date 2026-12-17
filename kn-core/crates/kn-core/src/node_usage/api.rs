//! `GET /{slug}/api/org-node-usage` (kn-dev spec p9/11 R23–R25, R27; kn-protocol
//! `openapi/core/org-node-usage.yaml`): what a node and its subtree use, meter by meter.
//!
//! One read transaction at the caller's binding (the operation is tagged `reach`). A node the
//! binding does not reach is `404 NOT_FOUND`, and a parent it does not reach an empty page (R24).
//! The counters are `org_node_usage` (seats, portal seats, each `records` quota's) and
//! `org_node_period_usage` (API calls), summed over `org_node_closure`; child nodes and today's flow
//! runs are counted live. The root has no counter rows: its numbers are the tenant's live counts,
//! read only at a root binding (R11).

use axum::extract::{FromRef, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use core_api::RecordsState;
use core_api::error::{ApiError, Context};
use core_api::records::{Gate, context, query_params};
use core_metadata::quota::node::{self as node_quota, LimitSource, NodeQuota, RECORDS};
use core_metadata::store::{self, Tx};
use core_query::{Page, PageLimits};
use core_settings::api::RequestHead;
use jiff::{Timestamp, ToSpan as _};
use kn_db::{DbError, TenantTx};
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The route.
pub const PATH: &str = "/{slug}/api/org-node-usage";
/// `filter[orgNode][eq]` or `filter[parent][eq]`, and pages.
pub const POLICY: Policy = Policy::new().filter().page();
/// The resource type.
pub const TYPE: &str = "org-node-usage";
/// R25's permission.
pub const VIEW_NODE_USAGE: &str = "VIEW_NODE_USAGE";

const CACHE: &str = "private, no-store";
const API_CALLS_KEY: &str = "quota.api-calls-per-day";
const PAGE_DEFAULT: u64 = 50;
const PAGE_MAX: u64 = 100;
const COUNTED_STATUSES: [&str; 3] = ["ACTIVE", "LOCKED", "PENDING_ACTIVATION"];

/// Adds the route for gate `G`.
pub fn add<S, G>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    G: Gate,
    RecordsState<G>: FromRef<S>,
{
    routes.get_api(PATH, &POLICY, read::<G>)
}

fn db_error(error: DbError) -> ApiError {
    match error {
        DbError::PoolTimeout | DbError::Deadlock | DbError::SerializationFailure | DbError::LockTimeout => {
            ApiError::busy(&error.to_string())
        }
        other => ApiError::internal(&other),
    }
}

fn sql(error: sqlx::Error) -> ApiError {
    db_error(DbError::from(error))
}

fn invalid(parameter: &str, detail: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail).with_source(Source::Parameter(parameter.to_owned()))
}

/// What a request asks: one node, or a parent's children with a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// `filter[orgNode][eq]`.
    One(Uuid),
    /// `filter[parent][eq]`, `page[number]`, `page[size]`.
    Children {
        /// The parent.
        parent: Uuid,
        /// `page[number]`.
        number: Option<String>,
        /// `page[size]`.
        size: Option<String>,
    },
}

/// R24: exactly one of the two filters, a UUID; pages only with `filter[parent]`, `page[size]`
/// 1–100.
pub fn parse(params: &[(String, String)]) -> Result<Asked, ApiError> {
    let (mut one, mut parent, mut number, mut size) = (None, None, None, None);
    for (key, value) in params {
        // Kn-dev spec p10/09 R23: a node id is the wire id `org_…`.
        let id = || {
            kn_wire_id::Prefix::parse("org")
                .and_then(|org| kn_wire_id::decode_as(org, value).ok())
                .ok_or_else(|| invalid(key, format!("{key} is a node id (org_…)")))
        };
        match key.as_str() {
            "filter[orgNode][eq]" => one = Some(id()?),
            "filter[parent][eq]" => parent = Some(id()?),
            "page[number]" => number = Some(value.clone()),
            "page[size]" => {
                let ok = value.parse::<u64>().is_ok_and(|n| (1..=PAGE_MAX).contains(&n));
                if !ok {
                    return Err(invalid(key, format!("page[size] is 1 to {PAGE_MAX}")));
                }
                size = Some(value.clone());
            }
            other => return Err(invalid(other, format!("{other} is not a parameter of this route"))),
        }
    }
    match (one, parent) {
        (Some(node), None) if number.is_none() && size.is_none() => Ok(Asked::One(node)),
        (Some(_), None) => Err(invalid("page", "pages go with filter[parent][eq] only")),
        (None, Some(parent)) => Ok(Asked::Children { parent, number, size }),
        _ => Err(invalid(
            "filter",
            "exactly one of filter[orgNode][eq] and filter[parent][eq] is required",
        )),
    }
}

/// `GET /{slug}/api/org-node-usage`.
async fn read<G: Gate>(State(state): State<RecordsState<G>>, request_id: RequestId, head: RequestHead) -> Response {
    let ctx = context(request_id, &head, state.settings());
    let mut response = match run(&state, &ctx, &head).await {
        Ok(response) => response,
        Err(error) => ctx.error(error),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE));
    response
}

async fn run<G: Gate>(state: &RecordsState<G>, ctx: &Context, head: &RequestHead) -> Result<Response, ApiError> {
    let gate = state.gate();
    let identity = gate.identify(head).await?;
    if gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let params = query_params(head);
    let scope = gate.scope(&identity);
    let mut tx = state
        .db()
        .begin_tenant_read(&scope, gate.binding(&identity))
        .await
        .map_err(db_error)?;
    let caller = gate.caller(&identity, &mut tx).await?;
    if !gate.holds(&caller, VIEW_NODE_USAGE) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "Reading node usage needs VIEW_NODE_USAGE",
        ));
    }
    let asked = parse(&params)?;
    let quotas = node_quota::active(&mut Tx::Tenant(&mut tx)).await?;
    // R23: a records quota on a collection the caller may not read is left out.
    let mut shown = Vec::new();
    for quota in quotas {
        let readable = match (quota.meter.as_str(), quota.collection.as_deref()) {
            (RECORDS, Some(collection)) => {
                core_api::read_decision_in(gate, state.engine(), &mut tx, &caller, collection)
                    .await
                    .is_ok()
            }
            _ => true,
        };
        if readable {
            shown.push(quota);
        }
    }
    let registry = state.engine().pipeline().registry().clone();
    let mut reads = Reads {
        tx: &mut tx,
        registry: &registry,
        quotas: &shown,
        day: today(),
    };
    let path = ctx.links.path(&[TYPE]);
    let document = match asked {
        Asked::One(node) => {
            if !reads.reaches(node).await? {
                return Err(ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Org node not found"));
            }
            let resource = reads.resource(ctx, node).await?;
            json!({ "data": [resource], "links": { "self": path } })
        }
        Asked::Children { parent, number, size } => {
            let limits = PageLimits {
                default_size: PAGE_DEFAULT,
                max_size: PAGE_MAX,
            };
            let page = Page::parse(number.as_deref(), size.as_deref(), &limits);
            let (children, total) = if reads.reaches(parent).await? {
                reads.children(parent, &page).await?
            } else {
                (Vec::new(), 0)
            };
            let mut data = Vec::with_capacity(children.len());
            for child in children {
                data.push(reads.resource(ctx, child).await?);
            }
            let linked: Vec<(String, String)> = params.into_iter().filter(|(k, _)| k.starts_with("filter")).collect();
            core_api::jsonapi::paged(&path, data, total, &page, &linked)
        }
    };
    tx.rollback().await.map_err(db_error)?;
    Ok(ctx.document(StatusCode::OK, &document))
}

/// The current UTC day: `[start, end)`.
fn today() -> (Timestamp, Timestamp) {
    let now = Timestamp::now();
    let start = now
        .to_zoned(jiff::tz::TimeZone::UTC)
        .start_of_day()
        .map_or(now, |z| z.timestamp());
    let end = start.checked_add(24.hours()).unwrap_or(start);
    (start, end)
}

/// One node's facts R3 reads, and where it sits.
struct Node {
    id: Uuid,
    root: bool,
    node_type: String,
    overrides: Option<Value>,
    bought: Option<Value>,
}

struct Reads<'r, 't> {
    tx: &'r mut TenantTx<'t>,
    registry: &'r core_model::SystemCollectionRegistry,
    quotas: &'r [NodeQuota],
    day: (Timestamp, Timestamp),
}

impl Reads<'_, '_> {
    /// R24: whether the binding reaches `node` (it is the bound node or below it; the root reaches
    /// every node of the tenant).
    async fn reaches(&mut self, node: Uuid) -> Result<bool, ApiError> {
        let bound = self.tx.node();
        let query = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM org_node_closure WHERE ancestor_id = $1 AND descendant_id = $2)",
        )
        .bind(bound)
        .bind(node);
        query.fetch_one(self.tx.conn()).await.map_err(sql)
    }

    /// A page of `parent`'s children by name, then id, and how many there are.
    async fn children(&mut self, parent: Uuid, page: &Page) -> Result<(Vec<Uuid>, u64), ApiError> {
        let total: i64 = sqlx::query_scalar("SELECT count(*) FROM org_node WHERE parent_id = $1")
            .bind(parent)
            .fetch_one(self.tx.conn())
            .await
            .map_err(sql)?;
        let offset = i64::try_from(page.number.saturating_sub(1).saturating_mul(page.size)).unwrap_or(i64::MAX);
        let limit = i64::try_from(page.size).unwrap_or(i64::MAX);
        let ids: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM org_node WHERE parent_id = $1 ORDER BY name, id OFFSET $2 LIMIT $3")
                .bind(parent)
                .bind(offset)
                .bind(limit)
                .fetch_all(self.tx.conn())
                .await
                .map_err(sql)?;
        Ok((ids, u64::try_from(total).unwrap_or(0)))
    }

    async fn node(&mut self, id: Uuid) -> Result<Node, ApiError> {
        let row: Option<(Uuid, String, Option<Value>, Option<Value>)> = sqlx::query_as(
            "SELECT n.tenant_id, n.node_type, n.entitlement_overrides, e.\"values\" FROM org_node n \
             LEFT JOIN node_entitlement e ON e.tenant_id = n.tenant_id AND e.node_id = n.id WHERE n.id = $1",
        )
        .bind(id)
        .fetch_optional(self.tx.conn())
        .await
        .map_err(sql)?;
        let (tenant, node_type, overrides, bought) =
            row.ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Org node not found"))?;
        Ok(Node {
            id,
            root: id == tenant,
            node_type,
            overrides,
            bought,
        })
    }

    /// The node's own counter and its subtree's, for an `org_node_usage` meter.
    async fn counter(&mut self, node: Uuid, meter: &str) -> Result<(i64, i64), ApiError> {
        let direct: i64 = sqlx::query_scalar(
            "SELECT COALESCE((SELECT used FROM org_node_usage WHERE org_node_id = $1 AND meter = $2), 0)",
        )
        .bind(node)
        .bind(meter)
        .fetch_one(self.tx.conn())
        .await
        .map_err(sql)?;
        let tenant = self.tx_tenant();
        let used = node_quota::subtree(&mut Tx::Tenant(&mut *self.tx), tenant, node, meter).await?;
        Ok((used, direct))
    }

    fn tx_tenant(&self) -> Uuid {
        self.tx.tenant().as_uuid()
    }

    /// The sum of the root's children's subtree usage of `meter`: what is not the root's own.
    async fn below_root(&mut self, meter: &str) -> Result<i64, ApiError> {
        let used: i64 =
            sqlx::query_scalar("SELECT COALESCE(sum(used), 0)::bigint FROM org_node_usage WHERE meter = $1")
                .bind(meter)
                .fetch_one(self.tx.conn())
                .await
                .map_err(sql)?;
        Ok(used)
    }

    /// R11: the root's seats, live: the users of the meter's type that count.
    async fn root_seats(&mut self, user_type: &str) -> Result<i64, ApiError> {
        let used: i64 =
            sqlx::query_scalar("SELECT count(*) FROM platform_user WHERE user_type = $1 AND status = ANY($2)")
                .bind(user_type)
                .bind(&COUNTED_STATUSES[..])
                .fetch_one(self.tx.conn())
                .await
                .map_err(sql)?;
        Ok(used)
    }

    /// R11: the rows of a `records` quota's collection that match, tenant-wide (a root read).
    async fn root_records(&mut self, quota: &NodeQuota) -> Result<i64, ApiError> {
        let Some(name) = quota.collection.as_deref() else {
            return Ok(0);
        };
        let Some(collection) =
            node_quota::meters::user_collection(self.registry, &mut Tx::Tenant(&mut *self.tx), name).await?
        else {
            return Ok(0);
        };
        let mut matching = Vec::new();
        for (field, values) in &quota.matching {
            if let Some(field) = collection.field(field) {
                matching.push((field, values.as_slice()));
            }
        }
        Ok(store::count_matching(&mut Tx::Tenant(&mut *self.tx), &collection, &matching, None).await?)
    }

    /// `nodes`: below the node, and its children.
    async fn nodes(&mut self, node: Uuid) -> Result<(i64, i64), ApiError> {
        let (used, direct): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM org_node_closure WHERE ancestor_id = $1 AND depth > 0), \
             (SELECT count(*) FROM org_node_closure WHERE ancestor_id = $1 AND depth = 1)",
        )
        .bind(node)
        .fetch_one(self.tx.conn())
        .await
        .map_err(sql)?;
        Ok((used, direct))
    }

    /// `api-calls` today (R26): the node's reported count and its subtree's; the root's subtree is
    /// the tenant's total.
    async fn api_calls(&mut self, node: &Node) -> Result<(i64, i64), ApiError> {
        let start = self.day.0.to_string();
        let direct: i64 = sqlx::query_scalar(
            "SELECT COALESCE((SELECT used FROM org_node_period_usage WHERE org_node_id = $1 AND key = $2 \
             AND period_start = $3::timestamptz), 0)",
        )
        .bind(node.id)
        .bind(API_CALLS_KEY)
        .bind(&start)
        .fetch_one(self.tx.conn())
        .await
        .map_err(sql)?;
        let used: i64 = if node.root {
            sqlx::query_scalar(
                "SELECT COALESCE((SELECT used FROM quota_usage WHERE key = $1 AND period_start = $2::timestamptz), 0)",
            )
            .bind(API_CALLS_KEY)
            .bind(&start)
            .fetch_one(self.tx.conn())
            .await
            .map_err(sql)?
        } else {
            sqlx::query_scalar(
                "SELECT COALESCE(sum(u.used), 0)::bigint FROM org_node_closure c JOIN org_node_period_usage u \
                 ON u.tenant_id = c.tenant_id AND u.org_node_id = c.descendant_id \
                 WHERE c.ancestor_id = $1 AND u.key = $2 AND u.period_start = $3::timestamptz",
            )
            .bind(node.id)
            .bind(API_CALLS_KEY)
            .bind(&start)
            .fetch_one(self.tx.conn())
            .await
            .map_err(sql)?
        };
        Ok((used.max(direct), direct))
    }

    /// `flow-runs` today (R27): runs created at the node and in its subtree, read live.
    async fn flow_runs(&mut self, node: Uuid) -> Result<(i64, i64), ApiError> {
        let (used, direct): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM flow_run r JOIN org_node_closure c ON c.tenant_id = r.tenant_id \
               AND c.descendant_id = r.org_node_id WHERE c.ancestor_id = $1 AND r.created_at >= $2::timestamptz \
               AND r.created_at < $3::timestamptz), \
             (SELECT count(*) FROM flow_run WHERE org_node_id = $1 AND created_at >= $2::timestamptz \
               AND created_at < $3::timestamptz)",
        )
        .bind(node)
        .bind(self.day.0.to_string())
        .bind(self.day.1.to_string())
        .fetch_one(self.tx.conn())
        .await
        .map_err(sql)?;
        Ok((used, direct))
    }

    /// The `org-node-usage` resource of `id` (R23).
    async fn resource(&mut self, ctx: &Context, id: Uuid) -> Result<Value, ApiError> {
        let node = self.node(id).await?;
        let mut meters = Vec::new();
        for (meter, label, user_type) in [
            (node_quota::SEATS, "Seats", "INTERNAL"),
            (node_quota::PORTAL_SEATS, "Portal seats", "PORTAL"),
        ] {
            let (used, direct) = if node.root {
                let used = self.root_seats(user_type).await?;
                (used, (used - self.below_root(meter).await?).max(0))
            } else {
                self.counter(id, meter).await?
            };
            meters.push(entry(meter, label, used, direct));
        }
        let (used, direct) = self.nodes(id).await?;
        meters.push(entry(node_quota::NODES, "Child nodes", used, direct));
        let period = |mut value: Value, day: (Timestamp, Timestamp)| {
            value["periodStart"] = json!(day.0.to_string());
            value["periodEnd"] = json!(day.1.to_string());
            value
        };
        let (used, direct) = self.api_calls(&node).await?;
        meters.push(period(entry("api-calls", "API calls", used, direct), self.day));
        let (used, direct) = self.flow_runs(id).await?;
        meters.push(period(entry("flow-runs", "Flow runs", used, direct), self.day));
        for quota in self.quotas {
            let counter = quota.counter();
            let (used, direct) = if node.root && quota.meter == RECORDS {
                let used = self.root_records(quota).await?;
                (used, (used - self.below_root(&counter).await?).max(0))
            } else if node.root && quota.meter == node_quota::NODES {
                self.nodes(id).await?
            } else if node.root {
                let user_type = if quota.meter == node_quota::SEATS {
                    "INTERNAL"
                } else {
                    "PORTAL"
                };
                let used = self.root_seats(user_type).await?;
                (used, (used - self.below_root(&counter).await?).max(0))
            } else if quota.meter == node_quota::NODES {
                self.nodes(id).await?
            } else {
                self.counter(id, &counter).await?
            };
            let mut value = entry(&format!("quota:{}", quota.name), &quota.label, used, direct);
            // R23: a limit only on a capped node; the root is never capped (R1).
            if !node.root && quota.node_types.contains(&node.node_type) {
                let (limit, source) = node_quota::cap(
                    node.overrides.as_ref(),
                    node.bought.as_ref(),
                    &quota.entitlement,
                    quota.default,
                );
                value["limit"] = json!(limit);
                value["limitSource"] = json!(source_name(source));
            }
            meters.push(value);
        }
        let mut attributes = Map::new();
        attributes.insert("meters".into(), Value::Array(meters));
        Ok(json!({
            "type": TYPE,
            "id": id,
            "attributes": attributes,
            "relationships": { "orgNode": { "data": { "type": "org-nodes", "id": id } } },
            "links": { "self": format!("{}?filter[orgNode][eq]={id}", ctx.links.path(&[TYPE])) },
        }))
    }
}

fn source_name(source: LimitSource) -> &'static str {
    source.as_str()
}

fn entry(meter: &str, label: &str, used: i64, direct: i64) -> Value {
    json!({ "meter": meter, "label": label, "used": used, "direct": direct, "limit": null })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    /// R24: exactly one filter; pages only with the children's.
    #[test]
    fn a_filter_is_required() {
        let id = kn_wire_id::encode(kn_wire_id::Prefix::parse("org").unwrap(), Uuid::from_u128(7));
        assert_eq!(
            parse(&params(&[("filter[orgNode][eq]", &id)])).unwrap(),
            Asked::One(Uuid::from_u128(7))
        );
        assert!(matches!(
            parse(&params(&[("filter[parent][eq]", &id), ("page[size]", "100")])).unwrap(),
            Asked::Children { .. }
        ));
        for bad in [
            params(&[]),
            params(&[("filter[orgNode][eq]", &id), ("filter[parent][eq]", &id)]),
            params(&[("filter[orgNode][eq]", "x")]),
            params(&[("filter[parent][eq]", &id), ("page[size]", "101")]),
            params(&[("filter[orgNode][eq]", &id), ("page[size]", "5")]),
            params(&[("sort", "name")]),
        ] {
            let error = parse(&bad).unwrap_err();
            assert_eq!(error.code(), "INVALID_QUERY", "{bad:?}");
        }
    }
}
