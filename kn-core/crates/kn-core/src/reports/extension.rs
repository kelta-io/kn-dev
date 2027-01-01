//! What `reports` and `report-shares` serve and check beside their rows (kn-dev spec p11/02 R4,
//! R6, R11, R25, R33, R35). **Security path.** The definition of a report names fields and filter
//! values its reader may not see, so the access stage serves it to nobody, and this decides who
//! gets it: its owner, a publisher of a workspace report, and a reader from whom nothing in it is
//! hidden.

use std::collections::BTreeMap;

use core_api::error::ApiError;
use core_api::extension::{Computed, Detail, Kept, Reader, RecordExtension, Saving};
use core_catalogs::filter::Operator;
use core_model::Collection;
use core_query::Engine;
use core_query::grammar::{Condition, Typed, query_field};
use core_reporting::Checked;
use core_reporting::problem::{Problem, Severity};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use http::StatusCode;
use kn_db::TenantTx;
use kn_settings::{Settings, View};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::rules::REPORTS;
use super::{CREATE_REPORTS, facts, invalid, own_zone};
use crate::metric_definitions::{Asks, Memo};

/// Who may give an own report away to people, profiles and org nodes (R12).
pub(crate) const SHARE_REPORTS: &str = "SHARE_REPORTS";
/// Who writes the workspace's reports (R10).
pub(crate) const PUBLISH_REPORTS: &str = "PUBLISH_REPORTS";
/// `409`: an editor saves a definition that uses what they cannot see (R11).
const HIDDEN_FIELDS: &str = "REPORT_USES_HIDDEN_FIELDS";
/// What a check says of a name its caller cannot read, or that is not there.
const UNAVAILABLE: [&str; 3] = [
    "REPORT_FIELD_UNAVAILABLE",
    "REPORT_COLLECTION_UNAVAILABLE",
    "REPORT_METRIC_UNAVAILABLE",
];

fn internal(error: &sqlx::Error) -> ApiError {
    ApiError::internal(error)
}

/// A person's name as a colleague reads it: `null` for one who left (R16), whose name is gone.
pub(super) fn person(first: Option<&str>, last: Option<&str>, email: Option<&str>) -> Value {
    let name = core_identity_data::me::display_name(first, last, email.unwrap_or_default());
    if name.is_empty() { Value::Null } else { json!(name) }
}

/// A report as its page needs it.
struct Stored {
    owner: Option<Uuid>,
    title: String,
    description: Option<String>,
    definition: Value,
    packaged: bool,
}

const STORED: &str = "SELECT r.owner_id, r.display_name, r.description, r.definition, \
     EXISTS (SELECT 1 FROM package_resource p WHERE p.tenant_id = $1 AND p.resource_type = 'reports' \
         AND p.resource_id = r.id) \
     FROM report r WHERE r.tenant_id = $1 AND r.id = $2";

async fn stored(tx: &mut TenantTx<'_>, id: Uuid) -> Result<Option<Stored>, ApiError> {
    type Row = (Option<Uuid>, String, Option<String>, Value, bool);
    let row: Option<Row> = sqlx::query_as(STORED)
        .bind(tx.tenant().as_uuid())
        .bind(id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    Ok(row.map(|(owner, title, description, definition, packaged)| Stored {
        owner,
        title,
        description,
        definition,
        packaged,
    }))
}

/// Whether `reader` gets the definition whatever it names (R25): they must be able to repair it.
fn keeps(tx: &TenantTx<'_>, reader: &dyn Reader, owner: Option<Uuid>) -> bool {
    match owner {
        Some(owner) => reader.user() == Some(owner),
        None => tx.is_root() && reader.holds(PUBLISH_REPORTS),
    }
}

/// Whether the definition may name what is not there for the caller of the check. One that no longer
/// passes was not judged to its end, so it may.
pub(super) fn hides(checked: &Checked) -> bool {
    !checked.valid()
        || checked
            .problems
            .iter()
            .any(|problem| UNAVAILABLE.contains(&problem.code))
}

/// The extension of `reports`.
pub(crate) struct Reports {
    engine: Engine,
    settings: Settings,
}

impl Reports {
    pub(crate) fn new(engine: Engine, settings: Settings) -> Self {
        Self { engine, settings }
    }

    async fn view(&self, tx: &TenantTx<'_>) -> Result<View, ApiError> {
        self.settings
            .tenant(tx.tenant())
            .await
            .map_err(|error| ApiError::busy(&error.to_string()))
    }
}

/// The metadata a check reads, as `reader`.
fn asks<'a, 'db>(
    engine: &'a Engine,
    tx: &'a mut TenantTx<'db>,
    reader: &'a dyn Reader,
    user: Uuid,
    memo: &'a mut Memo,
) -> Asks<'a, 'db, &'a dyn Reader> {
    Asks {
        reader,
        engine,
        user,
        tx,
        memo,
    }
}

type Listed = (
    Uuid,
    Option<Uuid>,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

const LISTED: &str = "SELECT r.id, r.owner_id, \
     EXISTS (SELECT 1 FROM report_share s WHERE s.tenant_id = $1 AND s.report_id = r.id), \
     o.first_name, o.last_name, o.email, m.first_name, m.last_name, m.email, \
     (SELECT to_char(max(n.created_at) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') FROM report_run n WHERE n.tenant_id = $1 AND n.report_id = r.id AND n.user_id = $3) \
     FROM report r \
     LEFT JOIN platform_user o ON o.tenant_id = $1 AND o.id = r.owner_id AND o.status <> 'ANONYMIZED' \
     LEFT JOIN platform_user m ON m.tenant_id = $1 AND m.id = r.created_by AND m.status <> 'ANONYMIZED' \
     WHERE r.tenant_id = $1 AND r.id = ANY($2)";

/// R4, R33: who can open each, whose it is, who made it, and when `user` last ran it.
async fn listed(tx: &mut TenantTx<'_>, ids: &[Uuid], user: Option<Uuid>) -> Result<Computed, ApiError> {
    let rows: Vec<Listed> = sqlx::query_as(LISTED)
        .bind(tx.tenant().as_uuid())
        .bind(ids)
        .bind(user)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal(&error))?;
    Ok(rows
        .into_iter()
        .map(
            |(id, owner, shared, first, last, email, m_first, m_last, m_email, ran)| {
                let visibility = match (owner, shared) {
                    (None, _) => "workspace",
                    (Some(_), true) => "shared",
                    (Some(_), false) => "private",
                };
                let attributes = Map::from_iter([
                    ("visibility".to_owned(), json!(visibility)),
                    (
                        "ownerName".to_owned(),
                        person(first.as_deref(), last.as_deref(), email.as_deref()),
                    ),
                    (
                        "madeByName".to_owned(),
                        person(m_first.as_deref(), m_last.as_deref(), m_email.as_deref()),
                    ),
                    ("lastRunAt".to_owned(), json!(ran)),
                ]);
                (id, attributes)
            },
        )
        .collect())
}

/// The reports a parameter of which takes a record of collection `$2`, by title. What nobody but
/// its owner can open is left out for everyone else, so it takes no place from what `$3` may open;
/// the reader's own access decides after.
const TAKING: &str = "SELECT r.id, r.definition FROM report r WHERE r.tenant_id = $1 \
     AND r.parameter_collections @> jsonb_build_array($2::text) \
     AND (r.owner_id IS NULL OR r.owner_id = $3 \
          OR EXISTS (SELECT 1 FROM report_share s WHERE s.tenant_id = $1 AND s.report_id = r.id)) \
     ORDER BY r.display_name, r.id LIMIT 1000";
/// How many of those the reader may open are looked at for one answer.
const MOST_TAKING: usize = 200;

/// Nothing below `min` characters; else the title or the description holds `text` (kn-dev spec
/// p11/07 R22).
fn holding(reports: &Collection, text: &str, min: usize) -> Condition {
    let text = text.trim();
    if text.chars().count() < min.max(1) {
        return Condition::Nothing;
    }
    let holds = ["displayName", "description"].into_iter().filter_map(|name| {
        Some(Condition::Compare {
            field: query_field(reports, name)?,
            op: Operator::IContains,
            value: Typed::Text(text.to_owned()),
        })
    });
    Condition::Any(holds.collect())
}

impl Reports {
    /// The reports that take a record of `collection` and that `reader` may open, without one whose
    /// parameter they may not use (kn-dev spec p11/07 R7): it would say what is in a definition that
    /// is withheld. Each with the key of its first such parameter.
    async fn taking(
        &self,
        tx: &mut TenantTx<'_>,
        reader: &dyn Reader,
        view: &View,
        collection: &str,
    ) -> Result<Vec<(Uuid, String)>, ApiError> {
        let Some(user) = reader.user() else {
            return Ok(Vec::new());
        };
        if reader.hidden(tx, collection).await?.is_none() {
            return Ok(Vec::new());
        }
        let found: Vec<(Uuid, Value)> = sqlx::query_as(TAKING)
            .bind(tx.tenant().as_uuid())
            .bind(collection)
            .bind(user)
            .fetch_all(tx.conn())
            .await
            .map_err(|error| internal(&error))?;
        let ids: Vec<Uuid> = found.iter().map(|(id, _)| *id).collect();
        let open = reader.readable(tx, REPORTS, &ids).await?;
        let mut memo = Memo::default();
        let mut asks = asks(&self.engine, tx, reader, user, &mut memo);
        let zone = own_zone(&mut asks).await?;
        let mut taking = Vec::new();
        let theirs = found.into_iter().filter(|(id, _)| open.contains(id));
        for (id, definition) in theirs.take(MOST_TAKING) {
            let (checked, _) = facts::check(&mut asks, view, &definition, zone.clone()).await?;
            let (read, _) = core_reporting::model::read(&definition);
            let takes = read.parameters.into_iter().find(|parameter| {
                parameter.collection.as_deref() == Some(collection) && !checked.withheld.contains(&parameter.key)
            });
            if let Some(parameter) = takes.filter(|_| checked.valid()) {
                taking.push((id, parameter.key));
            }
        }
        Ok(taking)
    }
}

impl RecordExtension for Reports {
    fn input_only(&self) -> &'static [&'static str] {
        &[]
    }

    fn list_filters(&self) -> &'static [&'static str] {
        &["forCollection", "q"]
    }

    fn listed<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        given: &'a [(&'static str, String)],
        reader: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Kept, ApiError>> {
        async move {
            let view = self.view(tx).await?;
            let registry = self.engine.pipeline().registry();
            let reports = registry
                .get(REPORTS)
                .ok_or_else(|| ApiError::internal(&"reports are no collection"))?;
            let mut kept = Kept::default();
            for (name, value) in given {
                let condition = if *name == "q" {
                    let min = core_search::settings::QuerySettings::of(&view).min_length;
                    holding(reports, value, min)
                } else {
                    let taking = self.taking(tx, reader, &view, value).await?;
                    let ids: Vec<Uuid> = taking.iter().map(|(id, _)| *id).collect();
                    let said = |(id, key)| (id, Map::from_iter([("forParameter".to_owned(), json!(key))]));
                    kept.attributes.extend(taking.into_iter().map(said));
                    match query_field(reports, "id").filter(|_| !ids.is_empty()) {
                        Some(field) => Condition::In {
                            field,
                            values: ids.into_iter().map(Typed::Uuid).collect(),
                        },
                        None => Condition::Nothing,
                    }
                };
                kept.conditions.push(condition);
            }
            Ok(kept)
        }
        .boxed()
    }

    fn computed<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<Computed, ApiError>> {
        listed(tx, ids, None).boxed()
    }

    fn computed_for<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        ids: &'a [Uuid],
        reader: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Computed, ApiError>> {
        listed(tx, ids, reader.user()).boxed()
    }

    fn check_save<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        saving: Saving<'a>,
        writer: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Map<String, Value>, ApiError>> {
        async move {
            let (Some(definition), Some(user)) = (saving.attributes.get("definition"), writer.user()) else {
                return Ok(Map::new());
            };
            // Not a writer: the access stage says so. Not an object: the field's own rules do.
            if !definition.is_object() || !(writer.holds(CREATE_REPORTS) || writer.holds(PUBLISH_REPORTS)) {
                return Ok(Map::new());
            }
            let view = self.view(tx).await?;
            let before = match saving.id {
                Some(id) => stored(tx, id).await?,
                None => None,
            };
            let keeps = before.as_ref().is_none_or(|before| keeps(tx, writer, before.owner));
            let mut memo = Memo::default();
            let mut asks = asks(&self.engine, tx, writer, user, &mut memo);
            let zone = own_zone(&mut asks).await?;
            if let Some(before) = before.filter(|_| !keeps) {
                let (checked, _) = facts::check(&mut asks, &view, &before.definition, zone.clone()).await?;
                if hides(&checked) {
                    return Err(ApiError::new(
                        StatusCode::CONFLICT,
                        HIDDEN_FIELDS,
                        "This report uses something you can't see, so only its owner can change what it shows",
                    ));
                }
            }
            let (checked, _) = facts::check(&mut asks, &view, definition, zone).await?;
            if !checked.valid() {
                return Err(invalid(&checked));
            }
            let warnings: Vec<Value> = checked
                .problems
                .iter()
                .filter(|problem| problem.severity == Severity::Warning)
                .map(Problem::json)
                .collect();
            Ok(if warnings.is_empty() {
                Map::new()
            } else {
                Map::from_iter([("warnings".to_owned(), json!(warnings))])
            })
        }
        .boxed()
    }

    fn detail_for<'a>(
        &'a self,
        tx: &'a mut TenantTx<'_>,
        id: Uuid,
        reader: &'a dyn Reader,
    ) -> BoxFuture<'a, Result<Option<Detail>, ApiError>> {
        async move {
            let (Some(user), Some(report)) = (reader.user(), stored(tx, id).await?) else {
                return Ok(None);
            };
            let view = self.view(tx).await?;
            let writes = reader.row_writes(tx, REPORTS, id).await?;
            let keeps = keeps(tx, reader, report.owner);
            let at_root = tx.is_root();
            let mut memo = Memo::default();
            let mut asks = asks(&self.engine, tx, reader, user, &mut memo);
            let zone = own_zone(&mut asks).await?;
            let (paged, checked, _) = facts::page(&mut asks, &view, &report.definition, zone).await?;
            let served = keeps || !hides(&checked);
            let owner = report.owner == Some(user);
            let publishes = at_root && reader.holds(PUBLISH_REPORTS);
            let actions: Vec<&str> = [
                ("edit", writes.edit && served),
                ("rename", writes.change),
                ("move", writes.change),
                ("share", owner && reader.holds(SHARE_REPORTS)),
                ("publish", owner && publishes),
                ("takeBack", report.owner.is_none() && publishes && !report.packaged),
                ("copy", served && reader.holds(CREATE_REPORTS)),
                ("delete", writes.delete),
            ]
            .into_iter()
            .filter_map(|(action, may)| may.then_some(action))
            .collect();
            let mut page = paged.json(&report.title, report.description.as_deref(), &actions);
            if writes.edit && !served {
                // Told apart from one who may only open it (kn-dev spec p11/04 R1).
                page["editWithheld"] = json!(true);
            }
            let mut detail = Detail::default();
            detail.attributes.insert("page".into(), page);
            let definition = if served { report.definition } else { Value::Null };
            detail.attributes.insert("definition".into(), definition);
            if !served {
                detail.meta.insert("definitionWithheld".into(), json!(true));
            }
            Ok(Some(detail))
        }
        .boxed()
    }
}

/// The extension of `report-shares`: whom each names. Only the report's owner reads a share, and
/// found the grantee by this name (R18).
pub(crate) struct Shares;

const GRANTEES: &str = "SELECT s.id, u.first_name, u.last_name, u.email, coalesce(p.name, n.name) \
     FROM report_share s \
     LEFT JOIN platform_user u ON u.tenant_id = $1 AND u.id = s.user_id AND u.status <> 'ANONYMIZED' \
     LEFT JOIN profile p ON p.tenant_id = $1 AND p.id = s.profile_id \
     LEFT JOIN org_node n ON n.tenant_id = $1 AND n.id = s.node_id \
     WHERE s.tenant_id = $1 AND s.id = ANY($2)";

type Grantee = (Uuid, Option<String>, Option<String>, Option<String>, Option<String>);

impl RecordExtension for Shares {
    fn input_only(&self) -> &'static [&'static str] {
        &[]
    }

    fn computed<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<Computed, ApiError>> {
        async move {
            let rows: Vec<Grantee> = sqlx::query_as(GRANTEES)
                .bind(tx.tenant().as_uuid())
                .bind(ids)
                .fetch_all(tx.conn())
                .await
                .map_err(|error| internal(&error))?;
            Ok(rows
                .into_iter()
                .map(|(id, first, last, email, named)| {
                    let name = named.map_or_else(
                        || person(first.as_deref(), last.as_deref(), email.as_deref()),
                        Value::String,
                    );
                    let attributes = BTreeMap::from([("granteeName", name), ("granteeEmail", json!(email))]);
                    (
                        id,
                        attributes
                            .into_iter()
                            .map(|(key, value)| (key.to_owned(), value))
                            .collect(),
                    )
                })
                .collect())
        }
        .boxed()
    }
}
