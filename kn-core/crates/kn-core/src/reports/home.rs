//! Whether the page a person's Home opens draws the reports they add to it (kn-dev spec p11/07 R10):
//! a workspace may have a Home of its own that does not. **Security path.**

use core_api::error::ApiError;
use core_api::ui_manifest::{self, HOME_SETTING};
use core_authz::records::RecordCaller;
use kn_db::TenantTx;
use kn_settings::View;
use serde_json::{Map, Value, json};

use super::internal;

/// The block that draws them.
const BLOCK: &str = "kn.home-reports";

/// A route, and whether its page is there: `null` for one that opens no view.
#[derive(sqlx::FromRow)]
struct Row {
    name: String,
    path: String,
    target: Value,
    permissions: Option<Value>,
    shown: Option<bool>,
    needs: Option<String>,
}

/// Whether the caller's Home draws them: their home route, chosen as the manifest chooses it.
pub(super) async fn draws(
    tx: &mut TenantTx<'_>,
    caller: &RecordCaller,
    view: &View,
    holds: impl Fn(&str) -> Result<bool, ApiError>,
) -> Result<bool, ApiError> {
    let RecordCaller::User(person) = caller else {
        return Ok(false);
    };
    let tenant = tx.tenant().as_uuid();
    let node = tx.node();
    let path = core_settings::nodes::path_in(tx, node)
        .await
        .map_err(|error| internal(&error))?;
    let preferred: Option<String> = view
        .clone()
        .with_profile(person.profile_id)
        .with_nodes(path.unwrap_or_default())
        .get_or(HOME_SETTING, None);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.name, r.path, r.target, r.permissions, \
         v.active AND v.published AS shown, v.required_permission AS needs \
         FROM ui_route r LEFT JOIN ui_view v ON v.tenant_id = r.tenant_id AND v.name = r.target->>'ref' \
         WHERE r.tenant_id = $1 AND r.enabled IS NOT FALSE AND r.area = 'app'",
    )
    .bind(tenant)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal(&error))?;
    let mut routes: Vec<Map<String, Value>> = Vec::new();
    for row in rows {
        let opens = row.target["kind"] != "view"
            || (row.shown == Some(true) && row.needs.as_deref().map_or(Ok(true), &holds)?);
        let needed = row.permissions.as_ref().and_then(Value::as_array);
        let mut held = needed.is_none_or(Vec::is_empty);
        for name in needed.into_iter().flatten().filter_map(Value::as_str) {
            held = held || holds(name)?;
        }
        if opens && held {
            routes.push(Map::from_iter([
                ("name".to_owned(), json!(row.name)),
                ("path".to_owned(), json!(row.path)),
                ("target".to_owned(), row.target),
            ]));
        }
    }
    let Some(name) = ui_manifest::home_view(&routes, preferred.as_deref(), &person.user_type) else {
        return Ok(false);
    };
    sqlx::query_scalar(
        "SELECT jsonb_path_exists(definition, '$.** ? (@.type == $block)', jsonb_build_object('block', $3::text)) \
         FROM ui_view WHERE tenant_id = $1 AND name = $2",
    )
    .bind(tenant)
    .bind(name)
    .bind(BLOCK)
    .fetch_optional(tx.conn())
    .await
    .map(Option::unwrap_or_default)
    .map_err(|error| internal(&error))
}
