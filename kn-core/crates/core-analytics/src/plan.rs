//! The planner (kn-dev spec p10/17 R2-R8, R11, R15, R31): a parsed declaration, the collections it
//! reads and the operator's switches in; the refusals, the contract and the closed view shapes out.
//! Pure: the one thing it cannot do, render a row filter from the record query grammar, is a
//! [`Filters`] the caller supplies.

use std::collections::BTreeSet;

use core_model::Classification;
use kn_db::ColumnType;
use kn_db::analytics::{AnalyticsColumn, DataView, Redaction as DbRedaction};
use serde_json::Value;

use crate::contract::{Contract, ContractColumn, ContractView};
use crate::declaration::{Column, Declaration, Mode, Problem, Redaction, View};
use crate::source::{Source, SourceField};
use crate::types::{StorageFacts, Unsupported, column_type, type_name};

/// The operator's switches and the limits (R7, R20).
#[derive(Clone, Copy, Debug)]
pub struct Switches {
    /// `analytics.pii.allowed`.
    pub pii_allowed: bool,
    /// `analytics.sensitive.allowed`.
    pub sensitive_allowed: bool,
    /// `analytics.max-views`.
    pub max_views: usize,
    /// `analytics.max-columns`.
    pub max_columns: usize,
}

/// The collections a declaration reads.
pub trait Sources {
    /// The collection named `name`, or `None`.
    fn source(&self, name: &str) -> Option<&Source>;
}

/// Renders a view's row filter (R11): the record query grammar's `filter` tree to SQL over the
/// alias `t`, refusing a field that is not extractable (an `INVALID_QUERY` message).
pub trait Filters {
    /// The SQL text of `filter` over `source`.
    fn render(&self, source: &Source, filter: &Value) -> Result<String, String>;
}

/// A column the planner forced to null because its field was reclassified since it was published
/// (R31).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocked {
    /// The view.
    pub view: String,
    /// The column.
    pub column: String,
}

/// What a declaration plans to.
#[derive(Clone, Debug)]
pub struct Planned {
    /// The contract, as `_columns` lists it.
    pub contract: Contract,
    /// The views, without a node-scoped grant's subtree (the applier adds it).
    pub views: Vec<DataView>,
    /// Columns forced to null (R31).
    pub blocked: Vec<Blocked>,
}

/// The system columns a view may carry (R5): the column and its type, by the names a declaration
/// may use.
fn system_column(name: &str, node_scoped: bool) -> Option<(&'static str, ColumnType)> {
    Some(match name {
        "id" => ("id", ColumnType::Uuid),
        "createdAt" | "created_at" => ("created_at", ColumnType::Timestamptz),
        "updatedAt" | "updated_at" => ("updated_at", ColumnType::Timestamptz),
        "createdBy" | "created_by" => ("created_by", ColumnType::Uuid),
        "updatedBy" | "updated_by" => ("updated_by", ColumnType::Uuid),
        "orgNode" | "org_node_id" if node_scoped => ("org_node_id", ColumnType::Uuid),
        _ => return None,
    })
}

fn class_name(class: Option<Classification>) -> &'static str {
    class.map_or("none", Classification::as_str)
}

/// Why a field's value cannot be published under a column, or `None` (R6, R7).
fn refusal(
    field: &SourceField,
    column: &Column,
    policy: &crate::declaration::Policy,
    switches: Switches,
    redaction: Redaction,
) -> Option<&'static str> {
    if field.classification == Some(Classification::Secret) {
        return Some("secret");
    }
    if field.encrypted {
        return Some("encrypted");
    }
    if field.server_only {
        return Some("serverOnly");
    }
    let _ = column;
    match field.classification {
        Some(Classification::Sensitive) if !(policy.sensitive == Mode::Allow && switches.sensitive_allowed) => {
            Some("sensitive")
        }
        Some(Classification::Pii)
            if !redaction.is_redacted() && !(policy.pii == Mode::Allow && switches.pii_allowed) =>
        {
            Some("pii")
        }
        _ => None,
    }
}

fn db_redaction(redaction: Redaction) -> DbRedaction {
    match redaction {
        Redaction::None => DbRedaction::None,
        Redaction::Null => DbRedaction::Null,
        Redaction::Mask { keep_left, keep_right } => DbRedaction::Mask { keep_left, keep_right },
        Redaction::Truncate(part) => DbRedaction::Truncate(part),
        Redaction::Bucket(width) => DbRedaction::Bucket(width),
        Redaction::Hash => DbRedaction::Hash,
    }
}

/// Whether `redaction` can apply to a column of type `ty` (R8).
fn redaction_fits(redaction: Redaction, ty: ColumnType) -> bool {
    match redaction {
        Redaction::None | Redaction::Null | Redaction::Hash => true,
        Redaction::Mask { .. } => ty == ColumnType::Text,
        Redaction::Truncate(_) => matches!(ty, ColumnType::Date | ColumnType::Timestamptz),
        Redaction::Bucket(_) => matches!(ty, ColumnType::BigInt | ColumnType::Numeric { .. }),
    }
}

/// What every view of one declaration is planned against.
struct Context<'a> {
    declaration: &'a Declaration,
    sources: &'a dyn Sources,
    filters: &'a dyn Filters,
    switches: Switches,
    previous: Option<&'a Contract>,
    name: &'a str,
}

fn plan_view(
    index: usize,
    view: &View,
    context: &Context<'_>,
    problems: &mut Vec<Problem>,
    blocked: &mut Vec<Blocked>,
) -> Option<(ContractView, DataView)> {
    let Context {
        declaration,
        sources,
        filters,
        switches,
        previous,
        name,
    } = *context;
    let at = format!("/views/{index}");
    let Some(source) = sources.source(&view.collection) else {
        problems.push(Problem::new(
            format!("{at}/collection"),
            "reference",
            "no such collection",
        ));
        return None;
    };
    if source.system && !source.exposable {
        problems.push(Problem::new(
            format!("{at}/collection"),
            "reference",
            "a system collection that is not exposable cannot be published",
        ));
        return None;
    }
    if view.columns.len() > switches.max_columns {
        problems.push(Problem::new(
            format!("{at}/columns"),
            "quota",
            "more columns than analytics.max-columns allows",
        ));
    }
    let before_view = previous.and_then(|c| c.views.iter().find(|v| v.name == view.name));
    let mut taken = BTreeSet::new();
    let mut contract = Vec::new();
    let mut columns: Vec<AnalyticsColumn> = Vec::new();
    for (j, column) in view.columns.iter().enumerate() {
        let pointer = format!("{at}/columns/{j}");
        let system = system_column(&column.field, source.node_scoped);
        let field = source.field(&column.field).filter(|_| system.is_none());
        let (physical, ty, class) = match (system, field) {
            (Some((physical, ty)), _) => (physical.to_owned(), ty, None),
            (None, Some(f)) if f.active && !f.computed => {
                let facts = StorageFacts {
                    storage: f.storage,
                    many: f.many,
                    precision: f.precision,
                    scale: f.scale,
                };
                let allow_json = declaration.policy.allow_json && f.classification.is_none();
                match column_type(facts, allow_json) {
                    Ok(ty) => (f.column.clone(), ty, f.classification),
                    Err(unsupported) => {
                        let why = match unsupported {
                            Unsupported::NoType => "the field's type has no analytics column type",
                            Unsupported::JsonNeedsOptIn => "a JSON column needs allowJson and no classification",
                        };
                        problems.push(Problem::new(&pointer, "columnTypeUnsupported", why));
                        continue;
                    }
                }
            }
            _ => {
                problems.push(Problem::new(
                    format!("{pointer}/field"),
                    "reference",
                    "no such active stored field or system column",
                ));
                continue;
            }
        };
        let published = column.name.clone().unwrap_or_else(|| physical.clone());
        if published.starts_with('_') {
            problems.push(Problem::new(
                format!("{pointer}/name"),
                "reservedColumn",
                "a leading underscore is reserved for change tracking",
            ));
            continue;
        }
        let name_ok = (1..=63).contains(&published.len())
            && published.starts_with(|c: char| c.is_ascii_lowercase())
            && published
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !name_ok || !taken.insert(published.clone()) {
            problems.push(Problem::new(
                format!("{pointer}/name"),
                "analyticsDeclaration",
                "a column name is lower-case snake_case and unique in its view",
            ));
            continue;
        }
        if let Some(stated) = &column.classification
            && stated != class_name(class)
        {
            problems.push(Problem::new(
                format!("{pointer}/classification"),
                "classificationMismatch",
                "the classification is read from the field and is not the one stated",
            ));
            continue;
        }
        if let Some(stated) = &column.ty
            && *stated != type_name(ty)
        {
            problems.push(Problem::new(
                format!("{pointer}/type"),
                "columnTypeUnsupported",
                "a column's type is the field's",
            ));
            continue;
        }
        if !redaction_fits(column.redaction, ty) {
            problems.push(Problem::new(
                format!("{pointer}/redaction"),
                "analyticsDeclaration",
                "this redaction does not apply to the column's type",
            ));
            continue;
        }
        let refused = field.and_then(|f| refusal(f, column, &declaration.policy, switches, column.redaction));
        let was_published = before_view.is_some_and(|v| v.columns.iter().any(|c| c.name == published));
        let (source_column, redaction, label_redaction) = match refused {
            Some(_) if was_published => {
                blocked.push(Blocked {
                    view: view.name.clone(),
                    column: published.clone(),
                });
                (None, DbRedaction::Null, Redaction::Null)
            }
            Some(reason) => {
                problems.push(
                    Problem::new(
                        &pointer,
                        "columnNotExtractable",
                        "this field cannot be published as declared",
                    )
                    .because(reason),
                );
                continue;
            }
            None => (Some(physical.clone()), db_redaction(column.redaction), column.redaction),
        };
        let published_type = if matches!(label_redaction, Redaction::Hash) {
            ColumnType::Text
        } else {
            ty
        };
        contract.push(ContractColumn {
            name: published.clone(),
            data_type: type_name(published_type),
            description: column.description.clone(),
            classification: class_name(class).to_owned(),
            redaction: label_redaction.label(),
            nullable: !(physical == "id" || physical == "updated_at" || physical == "created_at"),
            source_field: column.field.clone(),
        });
        columns.push(AnalyticsColumn {
            name: published,
            source: source_column,
            ty: published_type,
            redaction,
        });
    }
    // R5: a node-scoped collection always emits org_node_id, and every view carries id and
    // updated_at (the cursor), so the tool can merge and every row is attributable.
    let mut always: Vec<(&str, &str, ColumnType, &str)> = vec![
        ("id", "id", ColumnType::Uuid, "The record's id."),
        (
            "updated_at",
            "updated_at",
            ColumnType::Timestamptz,
            "When the record last changed: the extraction cursor.",
        ),
    ];
    if source.node_scoped {
        always.push((
            "org_node_id",
            "org_node_id",
            ColumnType::Uuid,
            "The org node the record belongs to.",
        ));
    }
    // The automatic columns lead, so a column added to the declaration is appended and never moves
    // them (R28 is append-only by position).
    let mut lead = 0;
    for (name, physical, ty, description) in always {
        if !columns
            .iter()
            .any(|c| c.source.as_deref() == Some(physical) && c.name == name)
            && !columns.iter().any(|c| c.name == name)
        {
            columns.insert(
                lead,
                AnalyticsColumn {
                    name: name.to_owned(),
                    source: Some(physical.to_owned()),
                    ty,
                    redaction: DbRedaction::None,
                },
            );
            contract.insert(
                lead,
                ContractColumn {
                    name: name.to_owned(),
                    data_type: type_name(ty),
                    description: description.to_owned(),
                    classification: "none".into(),
                    redaction: "none".into(),
                    nullable: name == "org_node_id",
                    source_field: name.to_owned(),
                },
            );
            lead += 1;
        }
    }
    let filter_sql = match &view.filter {
        Some(filter) => match filters.render(source, filter) {
            Ok(sql) => Some(sql),
            Err(message) => {
                problems.push(Problem::new(format!("{at}/filter"), "INVALID_QUERY", message));
                None
            }
        },
        None => None,
    };
    let _ = name;
    Some((
        ContractView {
            name: view.name.clone(),
            collection: view.collection.clone(),
            filter: view.filter.clone(),
            columns: contract,
        },
        DataView {
            name: view.name.clone(),
            table: source.table.clone(),
            public: source.system,
            collection: source.name.clone(),
            columns,
            filter_sql,
            subtree: None,
            filter_exit_markers: declaration.policy.filter_exit_markers,
            declaration: name.to_owned(),
        },
    ))
}

/// Plans `declaration` named `name`. `previous` is the contract applied before: a column that was
/// published and now violates R6 or R7 (its field was reclassified) is forced to null and listed in
/// [`Planned::blocked`] instead of refusing the write (R31, fail closed); any other violation is a
/// [`Problem`].
pub fn plan(
    name: &str,
    declaration: &Declaration,
    sources: &dyn Sources,
    filters: &dyn Filters,
    switches: Switches,
    previous: Option<&Contract>,
) -> Result<Planned, Vec<Problem>> {
    let mut problems = Vec::new();
    let mut blocked = Vec::new();
    if declaration.views.len() > switches.max_views {
        problems.push(Problem::new(
            "/views",
            "quota",
            "more views than analytics.max-views allows",
        ));
    }
    let context = Context {
        declaration,
        sources,
        filters,
        switches,
        previous,
        name,
    };
    let mut contract = Contract::default();
    let mut views = Vec::new();
    for (index, view) in declaration.views.iter().enumerate() {
        if let Some((c, v)) = plan_view(index, view, &context, &mut problems, &mut blocked) {
            contract.views.push(c);
            views.push(v);
        }
    }
    if problems.is_empty() {
        Ok(Planned {
            contract,
            views,
            blocked,
        })
    } else {
        Err(problems)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use core_catalogs::storage::StorageType;
    use serde_json::json;

    use super::*;
    use crate::declaration::parse;

    struct World(Vec<Source>);

    impl Sources for World {
        fn source(&self, name: &str) -> Option<&Source> {
            self.0.iter().find(|s| s.name == name)
        }
    }

    struct Eq;

    impl Filters for Eq {
        fn render(&self, _: &Source, filter: &Value) -> Result<String, String> {
            match filter.get("status") {
                Some(Value::String(s)) => Ok(format!("t.\"status\" = '{s}'")),
                _ => Err("a filter on a protected field".into()),
            }
        }
    }

    fn field(name: &str, storage: StorageType, class: Option<Classification>) -> SourceField {
        SourceField {
            name: name.into(),
            column: name.into(),
            storage,
            many: false,
            precision: 18,
            scale: 2,
            classification: class,
            encrypted: false,
            server_only: false,
            active: true,
            computed: false,
        }
    }

    fn world() -> World {
        let mut ssn = field("ssn", StorageType::String, Some(Classification::Pii));
        ssn.encrypted = false;
        let mut vault = field("vault", StorageType::String, None);
        vault.encrypted = true;
        let mut hidden = field("hidden", StorageType::String, None);
        hidden.server_only = true;
        World(vec![
            Source {
                name: "order".into(),
                table: "order".into(),
                system: false,
                exposable: false,
                node_scoped: true,
                fields: vec![
                    field("status", StorageType::String, None),
                    field("total", StorageType::Decimal, None),
                    field("placed", StorageType::Datetime, None),
                    field("blob", StorageType::Bytes, None),
                    field("meta", StorageType::Json, None),
                    field("token", StorageType::String, Some(Classification::Secret)),
                    field("rating", StorageType::String, Some(Classification::Sensitive)),
                    ssn,
                    vault,
                    hidden,
                ],
            },
            Source {
                name: "users".into(),
                table: "platform_user".into(),
                system: true,
                exposable: false,
                node_scoped: false,
                fields: vec![],
            },
        ])
    }

    const ON: Switches = Switches {
        pii_allowed: true,
        sensitive_allowed: true,
        max_views: 50,
        max_columns: 200,
    };
    const OFF: Switches = Switches {
        pii_allowed: false,
        sensitive_allowed: false,
        ..ON
    };

    fn run(
        views: Value,
        policy: Value,
        switches: Switches,
        previous: Option<&Contract>,
    ) -> Result<Planned, Vec<Problem>> {
        let declaration = parse(&views, &policy).unwrap();
        plan("sales", &declaration, &world(), &Eq, switches, previous)
    }

    fn view(columns: Value) -> Value {
        json!([{"name": "orders", "collection": "order", "description": "d", "columns": columns}])
    }

    fn col(field: &str, extra: Value) -> Value {
        let mut c = json!({"field": field, "description": "d"});
        c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        c
    }

    fn codes(problems: &[Problem]) -> Vec<(&str, &'static str, Option<&'static str>)> {
        problems
            .iter()
            .map(|p| (p.pointer.as_str(), p.code, p.reason))
            .collect()
    }

    /// Spec p10/17 R6: refusals have no setting; the switches and the policy change nothing.
    #[test]
    fn refusals_have_no_setting() {
        let policy = json!({"pii": "allow", "sensitive": "allow", "allowJson": true});
        for switches in [OFF, ON] {
            let found = run(
                view(json!([
                    col("token", json!({})),
                    col("vault", json!({})),
                    col("hidden", json!({}))
                ])),
                policy.clone(),
                switches,
                None,
            )
            .unwrap_err();
            assert_eq!(
                codes(&found),
                [
                    ("/views/0/columns/0", "columnNotExtractable", Some("secret")),
                    ("/views/0/columns/1", "columnNotExtractable", Some("encrypted")),
                    ("/views/0/columns/2", "columnNotExtractable", Some("serverOnly")),
                ]
            );
        }
        // Not even a redaction rescues them.
        let hashed = run(
            view(json!([col("token", json!({"redaction": "hash"}))])),
            json!({}),
            ON,
            None,
        )
        .unwrap_err();
        assert_eq!(hashed[0].reason, Some("secret"));
    }

    /// Spec p10/17 R7, R9: pii needs a redaction or both switches; sensitive needs both.
    #[test]
    fn classified_columns_are_gated() {
        let pii = view(json!([col("ssn", json!({}))]));
        assert_eq!(
            run(pii.clone(), json!({}), ON, None).unwrap_err()[0].reason,
            Some("pii")
        );
        assert_eq!(
            run(pii.clone(), json!({"pii": "allow"}), OFF, None).unwrap_err()[0].reason,
            Some("pii")
        );
        assert!(run(pii, json!({"pii": "allow"}), ON, None).is_ok());
        let masked = view(json!([col(
            "ssn",
            json!({"redaction": {"mask": {"keepLeft": 0, "keepRight": 4}}})
        )]));
        let planned = run(masked, json!({}), OFF, None).unwrap();
        let ssn = planned.contract.views[0]
            .columns
            .iter()
            .find(|c| c.name == "ssn")
            .unwrap();
        assert_eq!(ssn.redaction, "mask(0,4)");
        assert_eq!(ssn.classification, "pii");
        let sensitive = view(json!([col("rating", json!({"redaction": "hash"}))]));
        assert_eq!(
            run(sensitive.clone(), json!({}), ON, None).unwrap_err()[0].reason,
            Some("sensitive")
        );
        assert_eq!(
            run(sensitive.clone(), json!({"sensitive": "allow"}), OFF, None).unwrap_err()[0].reason,
            Some("sensitive")
        );
        assert!(run(sensitive, json!({"sensitive": "allow"}), ON, None).is_ok());
    }

    /// Spec p10/17 R3, R4, R5, R15: classification is read from the field, types are closed,
    /// org_node_id is always emitted, tenant_id never, an underscore is reserved.
    #[test]
    fn columns_follow_the_field() {
        let found = run(
            view(json!([
                col("status", json!({"classification": "pii"})),
                col("blob", json!({})),
                col("meta", json!({})),
                col("nope", json!({})),
                col("status", json!({"name": "_x"})),
                col("tenant_id", json!({}))
            ])),
            json!({}),
            ON,
            None,
        )
        .unwrap_err();
        assert_eq!(
            codes(&found).iter().map(|c| c.1).collect::<Vec<_>>(),
            [
                "classificationMismatch",
                "columnTypeUnsupported",
                "columnTypeUnsupported",
                "reference",
                "reservedColumn",
                "reference"
            ]
        );
        let ok = run(
            view(json!([
                col("total", json!({})),
                col("placed", json!({"redaction": {"truncate": "month"}}))
            ])),
            json!({}),
            ON,
            None,
        )
        .unwrap();
        let names: Vec<_> = ok.contract.views[0].columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "updated_at", "org_node_id", "total", "placed"]);
        assert_eq!(ok.contract.views[0].columns[3].data_type, "numeric(18,2)");
        assert!(!names.contains(&"tenant_id"));
        assert!(
            run(
                view(json!([col("meta", json!({}))])),
                json!({"allowJson": true}),
                ON,
                None
            )
            .is_ok()
        );
    }

    /// Spec p10/17 R2: a system collection that is not exposable is refused.
    #[test]
    fn system_collections_are_refused_unless_exposable() {
        let found = run(json!([{"name": "u", "collection": "users", "description": "d", "columns": [{"field": "id", "description": "d"}]}]), json!({}), ON, None).unwrap_err();
        assert_eq!(found[0].pointer, "/views/0/collection");
    }

    /// Spec p10/17 R11: a filter that the renderer refuses is INVALID_QUERY at the view.
    #[test]
    fn filter_is_rendered_or_refused() {
        let mut v = view(json!([col("status", json!({}))]));
        v[0]["filter"] = json!({"status": "RELEASED"});
        let planned = run(v.clone(), json!({}), ON, None).unwrap();
        assert_eq!(
            planned.views[0].filter_sql.as_deref(),
            Some("t.\"status\" = 'RELEASED'")
        );
        v[0]["filter"] = json!({"vault": "x"});
        assert_eq!(run(v, json!({}), ON, None).unwrap_err()[0].code, "INVALID_QUERY");
    }

    /// Spec p10/17 R31: a published column whose field became pii is forced to null in the same
    /// write; a new column is refused.
    #[test]
    fn reclassification_fails_closed() {
        let published = run(view(json!([col("status", json!({}))])), json!({}), ON, None).unwrap();
        let mut world_now = world();
        world_now.0[0].fields[0].classification = Some(Classification::Pii);
        let declaration = parse(&view(json!([col("status", json!({}))])), &Value::Null).unwrap();
        let again = plan("sales", &declaration, &world_now, &Eq, OFF, Some(&published.contract)).unwrap();
        assert_eq!(
            again.blocked,
            [Blocked {
                view: "orders".into(),
                column: "status".into()
            }]
        );
        let status = again.views[0].columns.iter().find(|c| c.name == "status").unwrap();
        assert_eq!(status.source, None);
        let status = again.contract.views[0]
            .columns
            .iter()
            .find(|c| c.name == "status")
            .unwrap();
        assert_eq!(status.data_type, "text");
        assert!(plan("sales", &declaration, &world_now, &Eq, OFF, None).is_err());
    }

    /// Spec p10/17 R20: the limits.
    #[test]
    fn limits_are_checked() {
        let tight = Switches {
            max_columns: 1,
            max_views: 1,
            ..ON
        };
        let found = run(
            view(json!([col("status", json!({})), col("total", json!({}))])),
            json!({}),
            tight,
            None,
        )
        .unwrap_err();
        assert_eq!(found[0].code, "quota");
    }
}
