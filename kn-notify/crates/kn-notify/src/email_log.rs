//! Authorized email-log projection: closed queries, explicit tenant predicates, and no bodies,
//! variables, relay identifiers, idempotency keys, or delivery leases in the selected columns.
use axum::http::StatusCode;
use core_api::ApiError;
use kn_db::TenantTx;
use kn_jsonapi::{LinkBuilder, QueryParams, Source};
use serde_json::{Map, Value, json};
use sqlx::{Postgres, QueryBuilder};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
const FIELDS: [&str; 19] = [
    "to",
    "templateKey",
    "locale",
    "subject",
    "status",
    "suppressionReason",
    "attempts",
    "lastError",
    "source",
    "module",
    "relay",
    "replyTo",
    "fromAddress",
    "autoSubmitted",
    "createdAt",
    "sentAt",
    "record",
    "sentBy",
    "flowRun",
];
/// The UUID a `filter[record]` or `filter[flowRun]` value names (kn-dev spec p8/23 R22): the
/// platform's wire id (`<prefix>_<body>`, p10/09 R1) of any prefix, as every other service serves
/// and takes it, or a bare UUID, which this service still serves in `record.id`. Never nil.
pub(crate) fn id_filter(value: &str) -> Option<Uuid> {
    kn_wire_id::decode(value)
        .map(|(_, id)| id)
        .ok()
        .or_else(|| Uuid::parse_str(value).ok())
        .filter(|id| !id.is_nil())
}
const SELECT: &str = "id,recipient,template_key,locale,subject,status,suppression_reason,attempts,last_error,source,module,relay,reply_to,from_address,auto_submitted,record_type,record_id,sent_by,flow_run_id,(extract(epoch FROM created_at)*1000000)::bigint AS created_us,(extract(epoch FROM sent_at)*1000000)::bigint AS sent_us";
fn invalid(name: &str, text: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", text)
        .with_source(Source::Parameter(name.to_owned()))
}
/// Parsed query. Every SQL column/order is selected by code; values remain bound parameters.
pub struct Query {
    number: u64,
    size: u64,
    ascending: bool,
    filters: BTreeMap<String, Vec<String>>,
    fields: Option<BTreeSet<String>>,
    params: Vec<(String, String)>,
}
fn fields(params: &QueryParams) -> Result<Option<BTreeSet<String>>, ApiError> {
    let mut selected = None;
    for (kind, names) in params.fields() {
        if kind != "email-messages" {
            return Err(invalid(
                &format!("fields[{kind}]"),
                "Only email-messages fields are supported",
            ));
        }
        if names.iter().any(|name| !FIELDS.contains(name)) {
            return Err(invalid(
                "fields[email-messages]",
                "Unknown email-message field",
            ));
        }
        selected = Some(names.into_iter().map(str::to_owned).collect());
    }
    Ok(selected)
}
impl Query {
    /// Admission runs through kn-jsonapi's per-route Policy first. Page size follows the shared
    /// query defaults/maximum; numbers are strictly positive and offset arithmetic is checked.
    pub fn parse(params: &QueryParams, default_size: u64, max_size: u64) -> Result<Self, ApiError> {
        let parse = |name: &str, value: Option<&str>, default: u64| match value {
            None => Ok(default),
            Some(value) => value
                .parse::<u64>()
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(|| invalid(name, "Page values must be positive integers")),
        };
        let max_size = max_size.max(1);
        let size = parse("page[size]", params.page_size(), default_size.max(1))?.min(max_size);
        let number = parse("page[number]", params.page_number(), 1)?;
        if (number - 1)
            .checked_mul(size)
            .is_none_or(|offset| offset > i64::MAX as u64)
        {
            return Err(invalid("page[number]", "Page offset is too large"));
        }
        let ascending = match params.sort() {
            None | Some("-createdAt") => false,
            Some("createdAt") => true,
            _ => {
                return Err(invalid(
                    "sort",
                    "Only createdAt or -createdAt sorting is supported",
                ));
            }
        };
        let mut filters = BTreeMap::new();
        for (name, value) in params.pairs() {
            if let Some(field) = name
                .strip_prefix("filter[")
                .and_then(|name| name.strip_suffix(']'))
            {
                if !matches!(
                    field,
                    "status"
                        | "templateKey"
                        | "to"
                        | "source"
                        | "module"
                        | "relay"
                        | "record"
                        | "recordType"
                        | "flowRun"
                ) {
                    return Err(invalid(name, "Unknown email-message filter"));
                }
                if filters.contains_key(field) {
                    return Err(invalid(name, "Email-message filters must be supplied once"));
                }
                let values: Vec<String> =
                    value.split(',').map(str::trim).map(str::to_owned).collect();
                if values.is_empty() || values.iter().any(String::is_empty) {
                    return Err(invalid(name, "Filter values must not be empty"));
                }
                if values.iter().any(|value| match field {
                    "status" => !matches!(
                        value.as_str(),
                        "QUEUED" | "SENDING" | "SENT" | "FAILED" | "SUPPRESSED"
                    ),
                    "templateKey" => !crate::admission::key(value),
                    "to" => crate::smtp::address(value).is_none(),
                    "source" | "module" => {
                        value.len() > 64
                            || !value.bytes().enumerate().all(|(index, byte)| {
                                byte.is_ascii_lowercase()
                                    || (index > 0 && (byte.is_ascii_digit() || byte == b'-'))
                            })
                    }
                    "record" | "flowRun" => id_filter(value).is_none(),
                    "recordType" => !crate::admission::collection(value),
                    "relay" => !matches!(value.as_str(), "platform" | "tenant"),
                    _ => true,
                }) {
                    return Err(invalid(name, "Invalid email-message filter value"));
                }
                filters.insert(field.to_owned(), values);
            }
        }
        if filters.contains_key("recordType") && !filters.contains_key("record") {
            return Err(invalid(
                "filter[recordType]",
                "recordType requires a record filter",
            ));
        }
        Ok(Self {
            number,
            size,
            ascending,
            filters,
            fields: fields(params)?,
            params: params.pairs().to_vec(),
        })
    }
    fn predicate(&self, builder: &mut QueryBuilder<Postgres>) {
        for (field, values) in &self.filters {
            let column = match field.as_str() {
                "status" => "status",
                "templateKey" => "template_key",
                "to" => "lower(recipient)",
                "source" => "source",
                "module" => "module",
                "relay" => "relay",
                "record" => "record_id::text",
                "recordType" => "record_type",
                "flowRun" => "flow_run_id::text",
                _ => unreachable!("parsed filter"),
            };
            builder.push(" AND ").push(column).push(" = ANY(");
            builder
                .push_bind(
                    values
                        .iter()
                        .map(|value| {
                            if field == "to" {
                                value.to_ascii_lowercase()
                            } else if field == "record" || field == "flowRun" {
                                id_filter(value)
                                    .map(|id| id.to_string())
                                    .unwrap_or_default()
                            } else {
                                value.clone()
                            }
                        })
                        .collect::<Vec<_>>(),
                )
                .push("::text[])");
        }
    }
}
#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    recipient: String,
    template_key: String,
    locale: String,
    subject: String,
    status: String,
    suppression_reason: Option<String>,
    attempts: i32,
    last_error: Option<String>,
    source: String,
    module: Option<String>,
    relay: Option<String>,
    reply_to: Option<String>,
    from_address: Option<String>,
    auto_submitted: String,
    record_type: Option<String>,
    record_id: Option<Uuid>,
    sent_by: Option<Uuid>,
    flow_run_id: Option<Uuid>,
    created_us: i64,
    sent_us: Option<i64>,
}
impl Row {
    fn document(
        self,
        links: &LinkBuilder,
        fields: Option<&BTreeSet<String>>,
    ) -> Result<Value, ApiError> {
        let timestamp = |micros: i64| {
            jiff::Timestamp::from_microsecond(micros)
                .map(|time| time.to_string())
                .map_err(|_| unavailable())
        };
        let mut attrs = Map::from_iter([
            ("to".to_owned(), json!(self.recipient)),
            ("templateKey".to_owned(), json!(self.template_key)),
            ("locale".to_owned(), json!(self.locale)),
            ("subject".to_owned(), json!(self.subject)),
            ("status".to_owned(), json!(self.status)),
            (
                "suppressionReason".to_owned(),
                json!(self.suppression_reason),
            ),
            ("attempts".to_owned(), json!(self.attempts)),
            ("lastError".to_owned(), json!(self.last_error)),
            ("source".to_owned(), json!(self.source)),
            ("module".to_owned(), json!(self.module)),
            ("relay".to_owned(), json!(self.relay)),
            ("replyTo".to_owned(), json!(self.reply_to)),
            ("fromAddress".to_owned(), json!(self.from_address)),
            ("autoSubmitted".to_owned(), json!(self.auto_submitted)),
            ("createdAt".to_owned(), json!(timestamp(self.created_us)?)),
            (
                "sentAt".to_owned(),
                json!(self.sent_us.map(timestamp).transpose()?),
            ),
        ]);
        let mut relationships = Map::from_iter([
            (
                "record".to_owned(),
                json!({"data":self.record_type.zip(self.record_id).map(|(kind,id)|json!({"type":kind,"id":id}))}),
            ),
            (
                "sentBy".to_owned(),
                json!({"data":self.sent_by.map(|id|json!({"type":"users","id":id}))}),
            ),
            (
                "flowRun".to_owned(),
                json!({"data":self.flow_run_id.map(|id|json!({"type":"flow-runs","id":id}))}),
            ),
        ]);
        if let Some(fields) = fields {
            attrs.retain(|field, _| fields.contains(field));
            relationships.retain(|field, _| fields.contains(field));
        }
        let mut resource = json!({"type":"email-messages","id":self.id,"links":{"self":links.path(&["notify","email-messages",&self.id.to_string()])}});
        if !attrs.is_empty() {
            resource["attributes"] = attrs.into();
        }
        if !relationships.is_empty() {
            resource["relationships"] = relationships.into();
        }
        Ok(resource)
    }
}
fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "SERVICE_UNAVAILABLE",
        "Notification persistence unavailable",
    )
}
/// Reads one safe resource, scoped even when RLS is bypassed by the predicate-only test double.
/// The caller must verify VIEW_EMAIL_LOG (or use this for the caller's just-created resource).
pub async fn one(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    links: &LinkBuilder,
    params: &QueryParams,
) -> Result<Option<Value>, ApiError> {
    let selected = fields(params)?;
    let tenant = tx.tenant().as_uuid();
    let mut query = QueryBuilder::<Postgres>::new("SELECT ");
    query
        .push(SELECT)
        .push(" FROM notify.email_message WHERE NOT unlisted AND tenant_id=")
        .push_bind(tenant)
        .push(" AND id=")
        .push_bind(id);
    let row: Option<Row> = query
        .build_query_as()
        .fetch_optional(tx.conn())
        .await
        .map_err(|_| unavailable())?;
    row.map(|row| row.document(links, selected.as_ref()))
        .transpose()
}
/// Reads a counted page. Both queries share the caller's tenant transaction and explicit
/// predicate; projected columns exclude every queued secret or internal delivery detail.
pub async fn page(
    tx: &mut TenantTx<'_>,
    links: &LinkBuilder,
    query: &Query,
) -> Result<Value, ApiError> {
    let tenant = tx.tenant().as_uuid();
    let mut count = QueryBuilder::<Postgres>::new(
        "SELECT count(*)::bigint FROM notify.email_message WHERE NOT unlisted AND tenant_id=",
    );
    count.push_bind(tenant);
    query.predicate(&mut count);
    let total: i64 = count
        .build_query_scalar()
        .fetch_one(tx.conn())
        .await
        .map_err(|_| unavailable())?;
    let total = u64::try_from(total).map_err(|_| unavailable())?;
    let mut rows = QueryBuilder::<Postgres>::new("SELECT ");
    rows.push(SELECT)
        .push(" FROM notify.email_message WHERE NOT unlisted AND tenant_id=")
        .push_bind(tenant);
    query.predicate(&mut rows);
    rows.push(if query.ascending {
        " ORDER BY created_at ASC,id ASC"
    } else {
        " ORDER BY created_at DESC,id DESC"
    })
    .push(" LIMIT ")
    .push_bind(i64::try_from(query.size).map_err(|_| unavailable())?)
    .push(" OFFSET ")
    .push_bind(i64::try_from((query.number - 1) * query.size).map_err(|_| unavailable())?);
    let records: Vec<Row> = rows
        .build_query_as()
        .fetch_all(tx.conn())
        .await
        .map_err(|_| unavailable())?;
    let data: Vec<Value> = records
        .into_iter()
        .map(|row| row.document(links, query.fields.as_ref()))
        .collect::<Result<_, _>>()?;
    let pages = total.div_ceil(query.size);
    let path = links.path(&["notify", "email-messages"]);
    Ok(
        json!({"data":data,"links":LinkBuilder::page_links(&path,&query.params,query.number,query.size,pages),"meta":{"page":{"number":query.number,"size":query.size,"total":total,"totalPages":pages}}}),
    )
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use kn_jsonapi::Policy;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    const POLICY: Policy = Policy::new().fields().sort().page().filter();
    /// kn-dev spec p8/23 R22: `filter[record]` and `filter[flowRun]` take the platform's wire id of
    /// any prefix, and still a bare UUID; a nil id and a malformed one are refused.
    #[test]
    fn record_filter_takes_prefixed_ids() {
        let id = Uuid::now_v7();
        let wire = kn_wire_id::encode(kn_wire_id::Prefix::parse("abi").unwrap(), id);
        for field in ["record", "flowRun"] {
            for value in [wire.clone(), id.to_string()] {
                let raw = format!("filter[{field}]={value}");
                let params = kn_jsonapi::admit(Some(&raw), &POLICY).unwrap();
                let query = Query::parse(&params, 20, 200).unwrap();
                assert_eq!(query.filters[field], vec![value], "{raw}");
                assert_eq!(id_filter(&query.filters[field][0]), Some(id));
            }
            for bad in [
                Uuid::nil().to_string(),
                "abi_short".to_owned(),
                format!("ABI_{}", &wire[4..]),
                "not-an-id".to_owned(),
            ] {
                let raw = format!("filter[{field}]={bad}");
                let params = kn_jsonapi::admit(Some(&raw), &POLICY).unwrap();
                assert!(Query::parse(&params, 20, 200).is_err(), "{raw}");
            }
        }
    }
    #[test]
    fn closed_query_and_checked_pagination_reject_unsupported_members() {
        for raw in [
            "filter[body_html]=secret",
            "sort=subject",
            "filter[status]=unknown",
            "page[number]=0",
            "page[number]=18446744073709551615&page[size]=200",
            "fields[email-messages]=body_html",
            "filter[recordType]=users",
            "filter[relay]=other",
        ] {
            let params = kn_jsonapi::admit(Some(raw), &POLICY).unwrap();
            assert!(Query::parse(&params, 20, 200).is_err(), "{raw}");
        }
        assert!(kn_jsonapi::admit(Some("include=record"), &POLICY).is_err());
    }
    /// kn-dev spec p5/12 C9: the log shows the relay that took the last attempt, and
    /// `filter[relay]` finds it; a message no relay has tried yet is `null`.
    #[sqlx::test(migrations = false)]
    async fn email_messages_filter_by_relay(pool: PgPoolOptions, connect: PgConnectOptions) {
        let stack = crate::store::tests::setup(pool, connect).await;
        let platform = crate::store::tests::add(&stack, &stack.a, "api", None).await;
        let tenant = crate::store::tests::add(&stack, &stack.a, "api", None).await;
        let untried = crate::store::tests::add(&stack, &stack.a, "api", None).await;
        let mut admin = stack.tdb.admin().await;
        for (id, relay) in [(platform, "platform"), (tenant, "tenant")] {
            sqlx::query("UPDATE notify.email_message SET relay = $2 WHERE id = $1")
                .bind(id)
                .bind(relay)
                .execute(&mut admin)
                .await
                .unwrap();
        }
        let links = LinkBuilder::new("alpha");
        let mut tx = stack
            .db
            .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        for (relay, id) in [("platform", platform), ("tenant", tenant)] {
            let raw = format!("filter[relay]={relay}");
            let params = kn_jsonapi::admit(Some(&raw), &POLICY).unwrap();
            let query = Query::parse(&params, 20, 200).unwrap();
            let doc = page(&mut tx, &links, &query).await.unwrap();
            assert_eq!(doc["meta"]["page"]["total"], 1, "{relay}");
            assert_eq!(doc["data"][0]["id"], id.to_string());
            assert_eq!(doc["data"][0]["attributes"]["relay"], relay);
        }
        let one = one(&mut tx, untried, &links, &QueryParams::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(one["attributes"]["relay"], Value::Null);
        tx.commit().await.unwrap();
        stack.db.close().await;
    }
    #[sqlx::test(migrations = false)]
    async fn log_projection_filters_paginates_and_never_exposes_queued_secrets(
        pool: PgPoolOptions,
        connect: PgConnectOptions,
    ) {
        let stack = crate::store::tests::setup(pool, connect).await;
        let first = crate::store::tests::add(&stack, &stack.a, "api", None).await;
        crate::store::tests::add(&stack, &stack.a, "kn-identity", Some("SECRET-IDEMPOTENCY")).await;
        let other = crate::store::tests::add(&stack, &stack.b, "api", None).await;
        let params = kn_jsonapi::admit(
            Some("filter[to]=ADA%40EXAMPLE.COM&sort=createdAt&page[size]=1"),
            &POLICY,
        )
        .unwrap();
        let query = Query::parse(&params, 20, 200).unwrap();
        let links = LinkBuilder::new("alpha");
        let mut tx = stack
            .db
            .begin_tenant(&stack.a, kn_db::NodeBinding::root("test"))
            .await
            .unwrap();
        let doc = page(&mut tx, &links, &query).await.unwrap();
        assert_eq!(doc["data"][0]["id"], first.to_string());
        assert_eq!(doc["meta"]["page"]["total"], 2);
        assert!(
            doc["links"]["next"]
                .as_str()
                .unwrap()
                .contains("filter%5Bto%5D=ADA%40EXAMPLE.COM")
        );
        let text = serde_json::to_string(&doc).unwrap();
        for forbidden in [
            "SECRET-TOKEN",
            "SECRET-IDEMPOTENCY",
            "body_html",
            "body_text",
            "variables",
            "idempotency",
            "relay_message_id",
            "lease_until",
        ] {
            assert!(!text.contains(forbidden), "{forbidden}");
        }
        let sparse =
            kn_jsonapi::admit(Some("fields[email-messages]=status,record"), &POLICY).unwrap();
        let one = one(&mut tx, first, &links, &sparse).await.unwrap().unwrap();
        assert_eq!(one["attributes"].as_object().unwrap().len(), 1);
        assert_eq!(one["attributes"]["status"], "QUEUED");
        assert_eq!(one["relationships"].as_object().unwrap().len(), 1);
        assert_eq!(
            one["links"]["self"],
            format!("/alpha/api/notify/email-messages/{first}")
        );
        assert!(
            super::one(&mut tx, other, &links, &QueryParams::default())
                .await
                .unwrap()
                .is_none()
        );
        tx.commit().await.unwrap();
        let mut tx = kn_db::testing::predicate_only_tx(
            &stack.db,
            &stack.b,
            kn_db::NodeBinding::root("test"),
        )
        .await
        .unwrap();
        assert!(
            super::one(&mut tx, first, &links, &QueryParams::default())
                .await
                .unwrap()
                .is_none()
        );
        tx.commit().await.unwrap();
        stack.db.close().await;
    }
}
