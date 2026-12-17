//! `GET /{slug}/api/{collection}/_defined-fields/{field}` (kn-dev spec p10/11 R35): the set a new
//! record of `collection` takes for a selector, a date and a node, with the items the caller may
//! read. The same resolution as the write stage (R11); nothing is written.

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::error::ApiError;
use core_api::records::Operation;
use core_api::{Gate, RecordsState};
use core_metadata::defined::{self, Holds};
use core_metadata::defined_serve;
use core_metadata::store::Tx;
use core_query::Fresh;
use core_settings::api::RequestHead;
use kn_service::RequestId;
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// What the caller holds, as the gate says.
struct CallerHolds<'a, G: Gate> {
    gate: &'a G,
    caller: &'a G::Caller,
}

impl<G: Gate> Holds for CallerHolds<'_, G> {
    fn holds(&self, name: &str) -> bool {
        self.gate.holds(self.caller, name)
    }
}

fn invalid(parameter: &str, detail: String) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail)
        .with_meta(Map::from_iter([("parameter".to_owned(), json!(parameter))]))
}

fn no_set() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        defined::NO_SET,
        "No definition set applies to this selector, date and node",
    )
    .with_meta(Map::from_iter([("code".to_owned(), json!(defined::NO_SET))]))
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "no such defined-values field")
}

/// The handler.
pub(crate) async fn resolve<G: Gate>(
    State(state): State<RecordsState<G>>,
    request_id: RequestId,
    head: RequestHead,
    Path((slug, collection, field)): Path<(String, String, String)>,
) -> Response {
    let ctx = core_api::records::context(request_id, &head, state.settings());
    let answer = async {
        let params = core_api::records::query_params(&head);
        let gate = state.gate();
        let identity = gate.identify(&head).await?;
        if gate.subject(&identity).is_none() {
            return Err(ApiError::no_credential());
        }
        gate.ready(&identity).await?;
        let scope = gate.scope(&identity);
        let mut tx = state
            .db()
            .begin_tenant_read(&scope, gate.binding(&identity))
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let caller = gate.caller(&identity, &mut tx).await?;
        let resolved = state.engine().resolve(&mut tx, &collection, Fresh::Registry).await?;
        // R35: the caller reads the field, or it is not found.
        let read = gate
            .access(&caller, &mut tx, &resolved.collection, Operation::Read)
            .await?;
        let field = resolved
            .collection
            .field(&field)
            .filter(|f| f.entry.is_defined_values() && read.admits_field(f.name()))
            .ok_or_else(not_found)?;
        let field_id = field.id.ok_or_else(not_found)?;
        let config = defined::parse_config(field.spec.type_config.clone().map(Value::Object).as_ref())
            .map_err(|_| ApiError::internal(&"a DEFINED_VALUES field's config is malformed"))?;
        let mut given: BTreeMap<String, String> = BTreeMap::new();
        let mut as_of: Option<String> = None;
        let mut node: Option<Uuid> = None;
        for (name, value) in &params {
            if let Some(key) = name.strip_prefix("select[").and_then(|k| k.strip_suffix(']')) {
                if !config.select.contains_key(key) {
                    return Err(invalid(name, format!("'{key}' is not a selector key of this field")));
                }
                given.insert(key.to_owned(), value.clone());
            } else if name == "asOf" {
                if jiff::civil::Date::strptime("%Y-%m-%d", value).is_err() {
                    return Err(invalid(name, "asOf is a date, YYYY-MM-DD".to_owned()));
                }
                as_of = Some(value.clone());
            } else if name == "orgNode" {
                node = Some(
                    kn_wire_id::Prefix::parse("org")
                        .and_then(|org| kn_wire_id::decode_as(org, value).ok())
                        .ok_or_else(|| invalid(name, "orgNode is a node id (org_…)".to_owned()))?,
                );
            }
        }
        // A selector with a key missing has no exact match: only the default can answer.
        let selector = (given.len() == config.select.len()).then_some(given);
        let as_of = as_of.unwrap_or_else(|| {
            jiff::Timestamp::now()
                .to_zoned(jiff::tz::TimeZone::UTC)
                .date()
                .to_string()
        });
        let node = node.or_else(|| gate.bound(&identity).map(|(node, _)| node));
        let set = defined_serve::resolve(
            &mut Tx::Tenant(&mut tx),
            field_id,
            &config,
            selector.as_ref(),
            &as_of,
            node,
        )
        .await
        .map_err(ApiError::from)?
        .ok_or_else(no_set)?;
        let mut stage = Tx::Tenant(&mut tx);
        let may = CallerHolds { gate, caller: &caller };
        let draft_ok = gate.holds(&caller, "CUSTOMIZE_APPLICATION");
        let document = defined_serve::serve_set(&mut stage, &slug, &resolved.collection.prefixes, set, &may, draft_ok)
            .await
            .map_err(ApiError::from)?
            .ok_or_else(no_set)?;
        Ok(document)
    }
    .await;
    match answer {
        Ok(body) => ctx.document(StatusCode::OK, &body),
        Err(error) => ctx.error(error),
    }
}
