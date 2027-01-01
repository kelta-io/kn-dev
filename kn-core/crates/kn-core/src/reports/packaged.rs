//! The reports of a module's package (kn-dev spec p11/07 R19), checked before an install as the
//! person who installs it. **Security path.** A report that reads only what is there already is
//! checked as they would check it. Of one that reads a collection the package itself brings or
//! changes, only the collections and the fields are looked for: the rest is not there yet.

use std::collections::{BTreeMap, BTreeSet};

use core_api::error::ApiError;
use core_model::SystemCollectionRegistry;
use core_modules::installs::Finding;
use core_modules::package::TreeFile;
use core_modules::package_reports::{REPORTS, ReportChecks, misfit, rows};
use core_reporting::problem::Severity;
use core_settings::api::RequestHead;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use kn_db::TenantTx;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{Records, facts, own_zone};
use crate::metric_definitions::{Opened, open};

/// The collections by name, each with its fields and what a to-one reference of it names.
#[derive(Debug, Default)]
struct Shapes(BTreeMap<String, BTreeMap<String, Option<String>>>);

/// The fields every record has, which no package writes.
const OWN: [&str; 5] = ["id", "createdAt", "createdBy", "updatedAt", "updatedBy"];

impl Shapes {
    /// The collections as they are.
    async fn stored(registry: &SystemCollectionRegistry, tx: &mut TenantTx<'_>) -> Result<Self, ApiError> {
        let own = core_storage::definition::load_all(tx)
            .await
            .map_err(|e| ApiError::internal(&e))?;
        let own = own.iter().filter_map(|collection| collection.resolve(registry).ok());
        let all = registry.collections().iter().cloned().chain(own);
        Ok(Self(
            all.map(|collection| {
                let link = |field| core_metadata::related::link(field).map(str::to_owned);
                let fields = collection
                    .fields
                    .iter()
                    .map(|field| (field.name().to_owned(), link(field)));
                (collection.name().to_owned(), fields.collect())
            })
            .collect(),
        ))
    }

    /// The same with what the package `files` bring; and the collections they touch.
    fn with(mut self, files: &[TreeFile]) -> (Self, BTreeSet<String>) {
        let text = |row: &Map<String, Value>, name: &str| row.get(name).and_then(Value::as_str).map(str::to_owned);
        let mut touched = BTreeSet::new();
        for name in rows(files, "collections").iter().filter_map(|row| text(row, "name")) {
            self.0.entry(name.clone()).or_default();
            touched.insert(name);
        }
        for row in rows(files, "fields") {
            let (Some(collection), Some(name)) = (text(&row, "collectionId"), text(&row, "name")) else {
                continue;
            };
            let target = text(&row, "referenceTarget").or_else(|| text(&row, "referenceCollectionId"));
            self.0.entry(collection.clone()).or_default().insert(name, target);
            touched.insert(collection);
        }
        (self, touched)
    }

    /// The collections `path` of `root` goes through, its root first; the words for what is missing.
    fn walk(&self, root: &str, path: &str) -> Result<Vec<String>, String> {
        let mut through = vec![root.to_owned()];
        let mut at = root;
        for step in path.split('.') {
            let fields = self.0.get(at).ok_or_else(|| format!("There is no collection {at}"))?;
            match fields.get(step) {
                // What follows a reference is the record it names.
                Some(Some(target)) => at = target,
                // Of a field that names no record the rest is the field's own, as an amount's currency.
                Some(None) => break,
                None if OWN.contains(&step) => break,
                None => return Err(format!("{at} has no field {step}")),
            }
            through.push(at.to_owned());
        }
        Ok(through)
    }

    /// The collections `definition` names, those on its paths included; the words for what is
    /// missing.
    fn read(&self, definition: &Value) -> (BTreeSet<String>, Vec<String>) {
        let mut through: BTreeSet<String> = core_reporting::ask::collections(definition).into_iter().collect();
        let unknown = through.iter().filter(|name| !self.0.contains_key(*name));
        let mut missing: Vec<String> = unknown.map(|name| format!("There is no collection {name}")).collect();
        for (root, path) in core_reporting::ask::names(definition) {
            match self.walk(&root, &path) {
                Ok(found) => through.extend(found),
                Err(words) if missing.contains(&words) => {}
                Err(words) => missing.push(words),
            }
        }
        (through, missing)
    }
}

/// The check of a package's reports.
pub(crate) struct Checks(pub(crate) Records);

impl ReportChecks for Checks {
    fn misfits<'a>(
        &'a self,
        head: &'a RequestHead,
        files: &'a [TreeFile],
    ) -> BoxFuture<'a, Result<Vec<Finding>, ApiError>> {
        async move {
            let mut session = match open(&self.0, head).await {
                Opened::Ready(session) => *session,
                Opened::Refused(error) => return Err(error),
            };
            let registry = self.0.engine().pipeline().registry();
            let (shapes, touched) = Shapes::stored(registry, &mut session.tx).await?.with(files);
            let view = session.view.clone();
            let mut asks = session.asks();
            let zone = own_zone(&mut asks).await?;
            let mut found = Vec::new();
            for report in rows(files, REPORTS) {
                let name = report.get("name").and_then(Value::as_str).unwrap_or_default();
                let definition = report.get("definition").unwrap_or(&Value::Null);
                let (through, missing) = shapes.read(definition);
                if let Some(first) = missing.first() {
                    let problems = missing.iter().map(|words| json!({"detail": words})).collect();
                    found.push(misfit(name, first, problems));
                    continue;
                }
                if !through.is_disjoint(&touched) {
                    continue;
                }
                let (checked, _) = facts::check(&mut asks, &view, definition, zone.clone()).await?;
                let errors = checked.problems.iter().filter(|p| p.severity == Severity::Error);
                let errors: Vec<_> = errors.collect();
                if let Some(first) = errors.first() {
                    let problems = errors.iter().map(|problem| problem.json()).collect();
                    found.push(misfit(name, &first.detail, problems));
                }
            }
            Ok(found)
        }
        .boxed()
    }

    fn schedules<'a>(&'a self, tx: &'a mut TenantTx<'_>, ids: &'a [Uuid]) -> BoxFuture<'a, Result<u64, ApiError>> {
        async move {
            let tenant = tx.tenant().as_uuid();
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM report_schedule WHERE tenant_id = $1 AND report_id = ANY($2)")
                    .bind(tenant)
                    .bind(ids)
                    .fetch_one(tx.conn())
                    .await
                    .map_err(|e| ApiError::internal(&e))?;
            Ok(u64::try_from(count).unwrap_or_default())
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn file(kind: &str, rows: Value) -> TreeFile {
        TreeFile {
            path: format!("records/{kind}.json"),
            content: json!({"records": rows}).to_string(),
        }
    }

    fn shapes() -> Shapes {
        let fields = |fields: &[(&str, Option<&str>)]| {
            let field = |(name, target): &(&str, Option<&str>)| ((*name).to_owned(), target.map(str::to_owned));
            fields.iter().map(field).collect()
        };
        Shapes(BTreeMap::from([
            (
                "deals".to_owned(),
                fields(&[("amount", None), ("account", Some("accounts"))]),
            ),
            ("accounts".to_owned(), fields(&[("region", None)])),
        ]))
    }

    fn report(collection: &str, paths: &[&str]) -> Value {
        let rows: Vec<Value> = paths.iter().map(|path| json!({"field": path})).collect();
        json!({"datasets": [{"key": "main", "collection": collection, "groups": {"rows": rows}}]})
    }

    /// K4: what the package brings is looked for among the package's own rows.
    #[test]
    fn a_report_reads_what_the_package_brings() {
        let files = [
            file("collections", json!([{"name": "plans"}])),
            file(
                "fields",
                json!([
                    {"collectionId": "plans", "name": "deal", "referenceTarget": "deals"},
                    {"collectionId": "plans", "name": "price"},
                ]),
            ),
        ];
        let (shapes, touched) = shapes().with(&files);
        assert_eq!(touched, BTreeSet::from(["plans".to_owned()]));
        let (through, missing) = shapes.read(&report(
            "plans",
            &["deal.account.region", "price.currency", "createdAt"],
        ));
        assert_eq!(missing, Vec::<String>::new());
        assert!(through.contains("plans") && through.contains("accounts"));
        // One that reads nothing of the package's is checked in full.
        let (through, missing) = shapes.read(&report("deals", &["account.region"]));
        assert!(missing.is_empty() && through.is_disjoint(&touched));
    }

    #[test]
    fn what_is_missing_is_named() {
        let (shapes, _) = shapes().with(&[]);
        let (_, missing) = shapes.read(&report("deals", &["account.country", "stage"]));
        assert_eq!(missing, ["accounts has no field country", "deals has no field stage"]);
        let (_, missing) = shapes.read(&report("plans", &["price"]));
        assert_eq!(missing, ["There is no collection plans"]);
    }
}
