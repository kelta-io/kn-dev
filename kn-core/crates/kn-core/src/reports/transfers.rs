//! `POST /{slug}/api/report-transfers` (kn-dev spec p11/02 R14, R15, R20): the one way a report
//! changes its owner. **Security path.** It decides alone, so the write that follows is marked as a
//! transfer and core-authz's `sharing::judge` lets it through:
//!
//! | from | to | who, always at the root binding |
//! |---|---|---|
//! | the caller | the workspace | `PUBLISH_REPORTS` |
//! | the workspace | the caller | `PUBLISH_REPORTS`, never a packaged report |
//! | a person | another person, the caller too | `MANAGE_REPORTS` |
//!
//! A dry run is the whole transfer, rolled back: it answers what the real one would.

use axum::extract::{FromRef, State};
use axum::http::{StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use core_api::body::Target;
use core_api::error::{ApiError, Context};
use core_api::records::{API_ACCESS, Gate, Operation, context};
use core_metadata::pipeline::Request;
use core_metadata::store::{Record, Tx};
use core_settings::api::RequestHead;
use kn_audit::details::{ReportPublished, ReportTransferred};
use kn_db::TenantTx;
use kn_jsonapi::{Policy, Source};
use kn_service::{RequestId, Routes};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::extension::PUBLISH_REPORTS;
use super::rules::{self, GRANTEE, IS_WORKSPACE, REPORTS};
use super::{CREATE_REPORTS, Records, answered, internal, malformed, member, no_report, sent};

/// The transfer.
pub(super) const PATH: &str = "/{slug}/api/report-transfers";
/// Who gives any person's report away (R14, R17).
pub(super) const MANAGE_REPORTS: &str = "MANAGE_REPORTS";
const TRANSFERS: &str = "report-transfers";

pub(super) fn add<S>(routes: Routes<S>) -> Routes<S>
where
    S: Clone + Send + Sync + 'static,
    Records: FromRef<S>,
{
    routes.post_api(PATH, &Policy::NONE, create)
}

async fn create(State(state): State<Records>, request_id: RequestId, head: RequestHead, bytes: Bytes) -> Response {
    let ctx = context(request_id, &head, state.settings());
    answered(&state, &ctx, transfer(&state, &ctx, &head, &bytes)).await
}

/// Who gets the report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum To {
    Workspace,
    /// The caller.
    Own,
    User(Uuid),
}

struct Asked {
    /// The report's id, as the request has it.
    wire: String,
    report: Uuid,
    to: To,
    word: String,
    name: Option<Value>,
    dry_run: bool,
}

fn read(state: &Records, bytes: &[u8]) -> Result<Asked, ApiError> {
    let mut sent = sent(
        bytes,
        Target::Create(TRANSFERS),
        &["to", "name", "dryRun"],
        &[("report", REPORTS), ("user", "users")],
    )?;
    let wire = sent
        .named
        .remove("report")
        .ok_or_else(|| malformed("/data/relationships/report", "Name the report."))?;
    let user = sent.named.remove("user");
    let word = sent.attributes.remove("to");
    let to = match (word.as_ref().and_then(Value::as_str), &user) {
        (Some("workspace"), None) => To::Workspace,
        (Some("self"), None) => To::Own,
        // An unknown id is one that cannot get the report, said as for any other.
        (Some("user"), Some(user)) => To::User(state.stored_id("users", user).ok_or_else(not_them)?),
        (Some("user"), None) => return Err(malformed("/data/relationships/user", "Name the new owner.")),
        (Some("workspace" | "self"), Some(_)) => {
            return Err(malformed(
                "/data/relationships/user",
                "A person is named with to: user only.",
            ));
        }
        _ => {
            return Err(malformed(
                "/data/attributes/to",
                "A report goes to: workspace, self or user.",
            ));
        }
    };
    let dry_run = match sent.attributes.remove("dryRun") {
        None => false,
        Some(Value::Bool(dry_run)) => dry_run,
        Some(_) => return Err(malformed("/data/attributes/dryRun", "This is true or false.")),
    };
    Ok(Asked {
        report: state.stored_id(REPORTS, &wire).ok_or_else(no_report)?,
        wire,
        to,
        word: word.as_ref().and_then(Value::as_str).unwrap_or_default().to_owned(),
        name: sent.attributes.remove("name"),
        dry_run,
    })
}

fn not_them() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        GRANTEE,
        "This person cannot own a report. They must be active, a member and allowed to create reports.",
    )
    .with_source(Source::Pointer("/data/relationships/user".to_owned()))
}

fn conflict(code: &'static str, detail: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, detail)
}

/// What the caller may do here, and where they work.
#[derive(Clone, Copy, Debug)]
struct Caller {
    user: Uuid,
    at_root: bool,
    publishes: bool,
    manages: bool,
    creates: bool,
}

/// The report as stored.
#[derive(Clone, Copy, Debug)]
struct Stored {
    owner: Option<Uuid>,
    packaged: bool,
}

/// Why a transfer is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refused {
    /// They may not do this with this report.
    Forbidden,
    /// It is done from the root.
    BelowRoot,
    /// It belongs to the workspace, and this asks for a person's.
    IsWorkspace,
    /// A package brought it.
    IsPackaged,
    /// They own it now.
    Theirs,
}

/// The new owner, `None` for the workspace, or why not: the table above.
fn decide(caller: Caller, stored: Stored, to: To) -> Result<Option<Uuid>, Refused> {
    let may = |holds: bool| match (holds, caller.at_root) {
        (false, _) => Err(Refused::Forbidden),
        (true, false) => Err(Refused::BelowRoot),
        (true, true) => Ok(()),
    };
    let gets = match to {
        To::Workspace => None,
        To::Own => Some(caller.user),
        To::User(user) => Some(user),
    };
    match (stored.owner, gets) {
        (None, None) => Err(Refused::IsWorkspace),
        (Some(owner), None) => may(owner == caller.user && caller.publishes).map(|()| None),
        (None, Some(_)) if to != To::Own => Err(Refused::IsWorkspace),
        (None, Some(user)) => {
            may(caller.publishes && caller.creates)?;
            if stored.packaged {
                Err(Refused::IsPackaged)
            } else {
                Ok(Some(user))
            }
        }
        (Some(owner), Some(user)) if owner == user && (caller.manages || owner == caller.user) => Err(Refused::Theirs),
        (Some(_), Some(user)) => may(caller.manages).map(|()| Some(user)),
    }
}

const STORED: &str = "SELECT r.owner_id, r.name, r.definition, \
     EXISTS (SELECT 1 FROM package_resource p WHERE p.tenant_id = $1 AND p.resource_type = 'reports' \
         AND p.resource_id = r.id) \
     FROM report r WHERE r.tenant_id = $1 AND r.id = $2 FOR UPDATE OF r";

/// Whether a person can own a report: anywhere they work. Read when they are not the caller, whose
/// own permissions the gate answered.
const CAN_OWN: &str = "SELECT EXISTS (SELECT 1 FROM platform_user u \
     JOIN org_assignment a ON a.tenant_id = u.tenant_id AND a.user_id = u.id \
     JOIN profile_system_permission p ON p.tenant_id = a.tenant_id AND p.profile_id = a.profile_id \
     WHERE u.tenant_id = $1 AND u.id = $2 AND u.status = 'ACTIVE' AND u.user_type = 'INTERNAL' \
     AND a.status = 'ACTIVE' AND p.permission_name = $3)";

async fn transfer(state: &Records, ctx: &Context, head: &RequestHead, bytes: &[u8]) -> Result<Response, ApiError> {
    let (identity, user, _) = member(state, head).await?;
    let asked = read(state, bytes)?;
    let gate = state.gate();
    let mut tx = state
        .db()
        .begin_tenant(&gate.scope(&identity), gate.binding(&identity))
        .await
        .map_err(|error| ApiError::busy(&error.to_string()))?;
    gate.lock_caller(&identity, &mut tx).await?;
    let caller = gate.caller(&identity, &mut tx).await?;
    let holds = |permission: &str| gate.permission_result(&caller, permission);
    if !holds(API_ACCESS)? {
        return Err(ApiError::forbidden("create", TRANSFERS));
    }
    let who = Caller {
        user,
        at_root: tx.is_root(),
        publishes: holds(PUBLISH_REPORTS)?,
        manages: holds(MANAGE_REPORTS)?,
        creates: holds(CREATE_REPORTS)?,
    };
    let tenant = tx.tenant().as_uuid();
    let found: Option<(Option<Uuid>, String, Value, bool)> = sqlx::query_as(STORED)
        .bind(tenant)
        .bind(asked.report)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    let (owner, name, definition, packaged) = found.ok_or_else(no_report)?;
    let gets = match decide(who, Stored { owner, packaged }, asked.to) {
        Ok(gets) => gets,
        // Someone who can neither open it nor manage them all learns nothing of it (R10).
        Err(why) => {
            let knows = (who.manages && who.at_root) || opens(state, &mut tx, &caller, asked.report).await?;
            return Err(if knows { why.into() } else { no_report() });
        }
    };
    if gets == Some(user) && !who.creates {
        return Err(not_them());
    }
    if let Some(new) = gets.filter(|new| *new != user) {
        let can: bool = sqlx::query_scalar(CAN_OWN)
            .bind(tenant)
            .bind(new)
            .bind(CREATE_REPORTS)
            .fetch_one(tx.conn())
            .await
            .map_err(|error| internal(&error))?;
        if !can {
            return Err(not_them());
        }
    }
    let taken = rules::names(&mut Tx::Tenant(&mut tx), gets, Some(asked.report)).await?;
    let name = asked.name.as_ref().and_then(Value::as_str).unwrap_or(&name);
    if taken.iter().any(|taken| taken == name) {
        let suggestion = rules::free(name, &taken);
        return Err(conflict(
            "REPORT_NAME_TAKEN",
            "There is a report with this name already where it would go.",
        )
        .with_meta(Map::from_iter([("suggestion".to_owned(), json!(suggestion))])));
    }
    let earlier = super::versions::earlier(&mut tx, asked.report)
        .await
        .map_err(|error| internal(&error))?;
    let removed = shares(&mut tx, asked.report, gets)
        .await
        .map_err(|error| internal(&error))?;

    // Resolved, not the registry's: the admissions are read for its authorization stamp.
    let fresh = core_query::Fresh::Database { lock: false };
    let reports = state.engine().resolve(&mut tx, REPORTS, fresh).await?.collection;
    let admissions = gate.admissions(&caller, &reports, Operation::Update)?;
    let actor = gate.actor(&caller).ok_or_else(ApiError::unauthorized)?;
    let evidence = gate.authorization(&identity, &caller);
    if evidence.is_none() && gate.authorization_converging(&caller) {
        return Err(ApiError::busy("authorization snapshot unavailable"));
    }
    let engine = state.engine().with_user_authorization(evidence);
    let ip = gate.client_ip(&identity);
    let agent = head
        .headers
        .get(header::USER_AGENT)
        .and_then(|agent| agent.to_str().ok());
    let client = (ip.is_some() || agent.is_some()).then(|| kn_audit::Client::new(ip, agent));
    let request = Request::caller(&actor, &admissions, Some(ctx.request_id.as_str()), client.as_ref()).transferring();
    let mut changes = Record::from_iter([("ownerId".to_owned(), json!(gets))]);
    if let Some(name) = &asked.name {
        changes.insert("name".into(), name.clone());
    }
    let mut written = engine
        .pipeline()
        .update(&mut Tx::Tenant(&mut tx), &request, &reports, asked.report, changes)
        .await?;
    let event = core_metadata::audit::builder(
        if gets.is_none() {
            "report.published"
        } else {
            "report.transferred"
        },
        &actor,
        Some(ctx.request_id.as_str()),
        client.as_ref(),
    )
    .target(Some(rules::target(asked.report)));
    let event = match gets {
        None => event.details(&ReportPublished {
            removed_shares: removed,
        }),
        Some(to) => event.details(&ReportTransferred { from: owner, to }),
    };
    let event = event.build().map_err(core_metadata::audit::refused)?;
    let queue = engine
        .pipeline()
        .emitter()
        .audit()
        .ok_or_else(|| ApiError::internal(&"a transfer needs the audit queue"))?;
    written
        .pending
        .push(core_metadata::audit::record(queue, &mut Tx::Tenant(&mut tx), event).await?);
    gate.fence(&mut tx, admissions.stamp()).await?;
    if asked.dry_run {
        tx.rollback()
            .await
            .map_err(|error| ApiError::busy(&error.to_string()))?;
    } else {
        state.commit(tx, written.pending).await?;
    }

    // To a person, the shares and the definition stay in the hands they were in.
    let warnings = if gets.is_none() {
        names_records(&definition)
    } else {
        Vec::new()
    };
    let document = json!({"data": {
        "type": TRANSFERS,
        "id": Uuid::now_v7().to_string(),
        "attributes": {
            "to": asked.word,
            "dryRun": asked.dry_run,
            "removedShares": removed,
            "removedVersions": earlier,
            "warnings": warnings,
        },
        "relationships": {"report": {"data": {"type": REPORTS, "id": asked.wire}}},
    }});
    Ok(ctx.document(StatusCode::CREATED, &document))
}

impl From<Refused> for ApiError {
    fn from(why: Refused) -> Self {
        match why {
            Refused::Forbidden => ApiError::forbidden("create", TRANSFERS),
            Refused::BelowRoot => ApiError::new(
                StatusCode::FORBIDDEN,
                "ORG_NODE_READ_ONLY",
                "This is done from the top of the organization.",
            ),
            Refused::IsWorkspace => conflict(IS_WORKSPACE, "This report belongs to the workspace."),
            Refused::IsPackaged => conflict(
                "REPORT_IS_PACKAGED",
                "This report came with a package, so it stays with the workspace. Save a copy instead.",
            ),
            Refused::Theirs => ApiError::new(StatusCode::BAD_REQUEST, GRANTEE, "This person owns the report already.")
                .with_source(Source::Pointer("/data/attributes/to".to_owned())),
        }
    }
}

/// Whether the caller may open the report.
async fn opens<G: Gate>(
    state: &core_api::RecordsState<G>,
    tx: &mut TenantTx<'_>,
    caller: &G::Caller,
    report: Uuid,
) -> Result<bool, ApiError> {
    let Ok(decision) = core_api::read_decision_in(state.gate(), state.engine(), tx, caller, REPORTS).await else {
        return Ok(false);
    };
    Ok(state
        .engine()
        .readable(tx, &decision.collection, &decision.scope, report)
        .await?)
}

/// R14: the shares go when the report becomes the workspace's; on a hand-over they stay, less one
/// that names the new owner. How many went. The transfer's own event stands for them.
async fn shares(tx: &mut TenantTx<'_>, report: Uuid, gets: Option<Uuid>) -> Result<i64, sqlx::Error> {
    let tenant = tx.tenant().as_uuid();
    let gone = sqlx::query(
        "DELETE FROM report_share WHERE tenant_id = $1 AND report_id = $2 AND ($3::uuid IS NULL OR user_id = $3)",
    )
    .bind(tenant)
    .bind(report)
    .bind(gets)
    .execute(tx.conn())
    .await?;
    sqlx::query("UPDATE report_share SET owner_id = $3, updated_at = now() WHERE tenant_id = $1 AND report_id = $2")
        .bind(tenant)
        .bind(report)
        .bind(gets)
        .execute(tx.conn())
        .await?;
    Ok(i64::try_from(gone.rows_affected()).unwrap_or(i64::MAX))
}

/// R15: each part of `definition` that names a record: a reference parameter's default, and a
/// condition's value.
fn names_records(definition: &Value) -> Vec<Value> {
    let warning = |label: &str| {
        json!({
            "code": "REPORT_NAMES_A_RECORD",
            "label": label,
            "detail": format!("“{label}” names a record. Everyone who opens the report will see that it does."),
        })
    };
    let mut found = Vec::new();
    for parameter in definition["parameters"].as_array().into_iter().flatten() {
        if parameter["type"] == "reference" && !parameter["default"].is_null() {
            let label = parameter["label"]
                .as_str()
                .or(parameter["key"].as_str())
                .unwrap_or_default();
            found.push(warning(label));
        }
    }
    let mut fields = Vec::new();
    conditions(&definition["datasets"], &mut fields);
    fields.dedup();
    found.extend(fields.into_iter().map(warning));
    found
}

/// The fields of the conditions in `part` that compare with a record's id.
fn conditions<'d>(part: &'d Value, fields: &mut Vec<&'d str>) {
    let is_id = |value: &Value| {
        value
            .as_str()
            .is_some_and(|text| kn_wire_id::is_wire_shaped(text) || Uuid::parse_str(text).is_ok())
    };
    match part {
        Value::Array(parts) => parts.iter().for_each(|part| conditions(part, fields)),
        Value::Object(members) => {
            if let (Some(field), Some(value)) = (members.get("field").and_then(Value::as_str), members.get("value"))
                && (is_id(value) || value.as_array().is_some_and(|values| values.iter().any(is_id)))
            {
                fields.push(field);
            }
            members.values().for_each(|part| conditions(part, fields));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R14: who may give what to whom.
    #[test]
    fn the_table() {
        let [me, them, other] = [(); 3].map(|()| Uuid::now_v7());
        let none = Caller {
            user: me,
            at_root: true,
            publishes: false,
            manages: false,
            creates: true,
        };
        let publisher = Caller {
            publishes: true,
            ..none
        };
        let manager = Caller { manages: true, ..none };
        let below = |caller: Caller| Caller {
            at_root: false,
            ..caller
        };
        let of = |owner| Stored { owner, packaged: false };
        let packaged = Stored {
            owner: None,
            packaged: true,
        };
        for (caller, stored, to, answer) in [
            (publisher, of(Some(me)), To::Workspace, Ok(None)),
            (none, of(Some(me)), To::Workspace, Err(Refused::Forbidden)),
            (manager, of(Some(me)), To::Workspace, Err(Refused::Forbidden)),
            (publisher, of(Some(them)), To::Workspace, Err(Refused::Forbidden)),
            (below(publisher), of(Some(me)), To::Workspace, Err(Refused::BelowRoot)),
            (publisher, of(None), To::Workspace, Err(Refused::IsWorkspace)),
            (publisher, of(None), To::Own, Ok(Some(me))),
            (publisher, packaged, To::Own, Err(Refused::IsPackaged)),
            (none, of(None), To::Own, Err(Refused::Forbidden)),
            (manager, of(None), To::Own, Err(Refused::Forbidden)),
            (below(publisher), of(None), To::Own, Err(Refused::BelowRoot)),
            (
                Caller {
                    creates: false,
                    ..publisher
                },
                of(None),
                To::Own,
                Err(Refused::Forbidden),
            ),
            (manager, of(None), To::User(other), Err(Refused::IsWorkspace)),
            (manager, of(Some(them)), To::User(other), Ok(Some(other))),
            (manager, of(Some(them)), To::Own, Ok(Some(me))),
            (manager, of(Some(them)), To::User(them), Err(Refused::Theirs)),
            (publisher, of(Some(them)), To::Own, Err(Refused::Forbidden)),
            (publisher, of(Some(them)), To::User(them), Err(Refused::Forbidden)),
            (none, of(Some(me)), To::User(other), Err(Refused::Forbidden)),
            (none, of(Some(me)), To::Own, Err(Refused::Theirs)),
            (below(manager), of(Some(them)), To::Own, Err(Refused::BelowRoot)),
        ] {
            assert_eq!(decide(caller, stored, to), answer, "{caller:?} {stored:?} {to:?}");
        }
    }

    /// R15: defaults and conditions that name a record, by label, once each.
    #[test]
    fn records_in_a_definition_are_named() {
        let id = Uuid::now_v7().to_string();
        let definition = json!({
            "parameters": [
                {"key": "customer", "label": "Customer", "type": "reference", "default": id},
                {"key": "owner", "label": "Owner", "type": "reference"},
                {"key": "since", "label": "Since", "type": "date", "default": "2026-01-01"},
            ],
            "datasets": [{"key": "a", "filter": {"any": [
                {"field": "account", "op": "in", "value": [id]},
                {"field": "stage", "op": "eq", "value": "won"},
            ]}}],
        });
        let labels: Vec<Value> = names_records(&definition).iter().map(|w| w["label"].clone()).collect();
        assert_eq!(labels, [json!("Customer"), json!("account")]);
        assert!(names_records(&json!({"datasets": []})).is_empty());
    }
}
