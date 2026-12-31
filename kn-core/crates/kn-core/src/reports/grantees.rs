//! `GET /{slug}/api/report-grantees` (kn-dev spec p11/02 R18): whom a report can be shared with, found
//! by a part of their name. **Security path.** Members read neither users, profiles nor org nodes, so
//! this shows a holder of `SHARE_REPORTS` the least that finds someone, and only what
//! `rules::may_name` lets them name.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::{FromRef, State};
use axum::http::StatusCode;
use axum::response::Response;
use core_api::error::{ApiError, Context};
use core_api::records::{API_ACCESS, Gate, context, query_params};
use core_settings::api::RequestHead;
use kn_db::{TenantId, TenantTx};
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use serde_json::{Value, json};
use uuid::Uuid;

use super::extension::SHARE_REPORTS;
use super::{Records, answered, internal, member};

/// The search.
pub(super) const PATH: &str = "/{slug}/api/report-grantees";
const GRANTEES: &str = "report-grantees";
const Q: &str = "filter[q]";
const PER_MINUTE: &str = "reports.grantees.max-per-minute";
const WINDOW: Duration = Duration::from_secs(60);
/// The most one search answers.
const MOST: usize = 20;

/// Each person's searches in their current minute, in this process.
#[derive(Default)]
struct Searches(Mutex<HashMap<(TenantId, Uuid), (Instant, u64)>>);

impl Searches {
    /// Counts one search at `now`; past `max`, the seconds until the minute ends.
    fn count(&self, who: (TenantId, Uuid), max: u64, now: Instant) -> Result<(), u32> {
        let mut searches = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let since = |began: Instant| now.saturating_duration_since(began);
        searches.retain(|_, (began, _)| since(*began) < WINDOW);
        let (began, count) = searches.entry(who).or_insert((now, 0));
        if *count >= max {
            let left = WINDOW.saturating_sub(since(*began)).as_secs();
            return Err(u32::try_from(left).unwrap_or(u32::MAX).max(1));
        }
        *count += 1;
        Ok(())
    }
}

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    let searches = Arc::new(Searches::default());
    routes.get_api(
        PATH,
        &const { Policy::new().filter() },
        move |State(state): State<Records>, request_id: RequestId, head: RequestHead| {
            let searches = searches.clone();
            async move {
                let ctx = context(request_id, &head, state.settings());
                answered(&state, &ctx, list(&state, &ctx, &head, &searches)).await
            }
        },
    )
}

fn invalid(parameter: &str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "INVALID_QUERY", detail).with_source(Source::Parameter(parameter.to_owned()))
}

/// The text searched for.
fn asked(params: Vec<(String, String)>) -> Result<String, ApiError> {
    let mut found = None;
    for (key, value) in params {
        if key != Q {
            return Err(invalid(&key, "This is not a parameter of this route."));
        }
        found = Some(value.trim().to_owned());
    }
    found
        .filter(|text| (2..=100).contains(&text.chars().count()))
        .ok_or_else(|| invalid(Q, "Search for 2 to 100 characters."))
}

async fn list(state: &Records, ctx: &Context, head: &RequestHead, searches: &Searches) -> Result<Response, ApiError> {
    let (identity, user, view) = member(state, head).await?;
    let gate = state.gate();
    let scope = gate.scope(&identity);
    let mut tx = state
        .db()
        .begin_tenant_read(&scope, gate.binding(&identity))
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    if !(gate.permission_result(&caller, API_ACCESS)? && gate.permission_result(&caller, SHARE_REPORTS)?) {
        return Err(ApiError::forbidden("read", GRANTEES));
    }
    let text = asked(query_params(head))?;
    searches
        .count((scope.id(), user), view.u64_or(PER_MINUTE, 60), Instant::now())
        .map_err(|seconds| {
            ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMIT_EXCEEDED",
                "That is a lot of searches. Try again in a moment.",
            )
            .with_retry_after(seconds)
        })?;
    let mut data = find(state, &mut tx, user, &text)
        .await
        .map_err(|error| internal(&error))?;
    data.truncate(MOST);
    Ok(ctx.document(StatusCode::OK, &json!({"data": data})))
}

/// Active people but the caller, who cannot share with themself; below the root, those in the
/// directory of the caller's node (p9/07 R16).
const PEOPLE: &str = "SELECT u.id, u.first_name, u.last_name, u.email, u.user_type = 'PORTAL' FROM platform_user u \
     WHERE u.tenant_id = $1 AND u.id <> $2 AND u.status = 'ACTIVE' AND u.user_type IN ('INTERNAL', 'PORTAL') \
     AND (concat_ws(' ', u.first_name, u.last_name) ILIKE $3 OR u.email ILIKE $3) \
     AND ($4 OR EXISTS (SELECT 1 FROM org_assignment a JOIN org_node_closure c ON c.tenant_id = a.tenant_id \
         AND c.descendant_id = a.org_node_id AND c.ancestor_id = $5 WHERE a.tenant_id = $1 AND a.user_id = u.id)) \
     ORDER BY lower(concat_ws(' ', u.first_name, u.last_name)), u.id LIMIT 20";
const PROFILES: &str = "SELECT p.id, p.name FROM profile p WHERE p.tenant_id = $1 AND p.name ILIKE $2 \
     AND NOT EXISTS (SELECT 1 FROM platform_user u WHERE u.tenant_id = $1 AND u.profile_id = p.id \
         AND u.user_type = 'SERVICE') ORDER BY lower(p.name), p.id LIMIT 20";
/// The nodes in reach but the root, which is everyone (R13).
const NODES: &str = "SELECT n.id, n.name FROM org_node n JOIN org_node_closure c ON c.tenant_id = n.tenant_id \
     AND c.descendant_id = n.id AND c.ancestor_id = $3 \
     WHERE n.tenant_id = $1 AND n.id <> $1 AND n.status = 'ACTIVE' AND n.name ILIKE $2 \
     ORDER BY lower(n.name), n.id LIMIT 20";

type Person = (Uuid, Option<String>, Option<String>, Option<String>, bool);

/// What `LIKE` finds `text` anywhere with.
fn pattern(text: &str) -> String {
    let mut pattern = String::from("%");
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}

/// People, then profiles, then nodes.
async fn find(state: &Records, tx: &mut TenantTx<'_>, user: Uuid, text: &str) -> Result<Vec<Value>, sqlx::Error> {
    let (tenant, node, root) = (tx.tenant().as_uuid(), tx.node(), tx.is_root());
    let pattern = pattern(text);
    let people: Vec<Person> = sqlx::query_as(PEOPLE)
        .bind(tenant)
        .bind(user)
        .bind(&pattern)
        .bind(root)
        .bind(node)
        .fetch_all(tx.conn())
        .await?;
    // Below the root a profile cannot be named: it reaches people outside the node (R13).
    let profiles: Vec<(Uuid, String)> = if root {
        sqlx::query_as(PROFILES)
            .bind(tenant)
            .bind(&pattern)
            .fetch_all(tx.conn())
            .await?
    } else {
        Vec::new()
    };
    let nodes: Vec<(Uuid, String)> = sqlx::query_as(NODES)
        .bind(tenant)
        .bind(&pattern)
        .bind(node)
        .fetch_all(tx.conn())
        .await?;
    let resource = |id: String, attributes: Value| json!({"type": GRANTEES, "id": id, "attributes": attributes});
    let named = |collection: &str, kind: &str, rows: Vec<(Uuid, String)>| -> Vec<Value> {
        rows.into_iter()
            .map(|(id, name)| resource(state.wire_id(collection, id), json!({"kind": kind, "name": name})))
            .collect()
    };
    let mut found: Vec<Value> = people
        .into_iter()
        .map(|(id, first, last, email, portal)| {
            let name = core_identity_data::me::display_name(
                first.as_deref(),
                last.as_deref(),
                email.as_deref().unwrap_or_default(),
            );
            let attributes = json!({"kind": "user", "name": name, "email": email, "portal": portal});
            resource(state.wire_id("users", id), attributes)
        })
        .collect();
    found.extend(named("profiles", "profile", profiles));
    found.extend(named("org-nodes", "orgNode", nodes));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R18: each person has their own minute, which starts again when it is over.
    #[test]
    fn searches_are_counted_per_person() {
        let searches = Searches::default();
        let tenant = TenantId::generate();
        let (one, other) = ((tenant, Uuid::now_v7()), (tenant, Uuid::now_v7()));
        let now = Instant::now();
        assert_eq!(searches.count(one, 2, now), Ok(()));
        assert_eq!(searches.count(one, 2, now), Ok(()));
        assert_eq!(searches.count(one, 2, now + Duration::from_secs(20)), Err(40));
        assert_eq!(searches.count(other, 2, now), Ok(()));
        assert_eq!(searches.count(one, 2, now + WINDOW), Ok(()));
    }

    /// What someone types is text, not a pattern.
    #[test]
    fn a_search_is_no_pattern() {
        assert_eq!(pattern("50%_a\\"), "%50\\%\\_a\\\\%");
    }
}
