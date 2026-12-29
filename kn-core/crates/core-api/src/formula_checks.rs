//! Nonpersisted, setup-permission-only formula checks over one tenant metadata RR snapshot.
use crate::body::{self, Target};
use crate::error::{ApiError, Context};
use crate::records::{Gate, Operation};
use axum::http::StatusCode;
use core_formula::{Diagnostic, Engine as FormulaEngine, Environment, Limits, ValueType};
use core_metadata::formulas::{CollectionFormulas, FormulaOptions};
use core_metadata::store::{self, Tx};
use core_model::{Collection, FieldSpec, FormulaReturnType, FormulaSpec};
use core_query::{Engine, Fresh};
use kn_db::Db;
use kn_jsonapi::Source;
use kn_settings::Settings;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Attributes {
    expression: String,
    return_type: FormulaReturnType,
    values: Option<Map<String, Value>>,
    /// A derivation's lookups (kn-dev spec p8/16 R1): each name an input typed as its target field.
    lookups: Option<BTreeMap<String, core_model::DeriveLookup>>,
    /// The surface the draft is for (kn-dev spec p8/40 R53).
    #[serde(default)]
    used_by: Surface,
}

/// Where a draft formula runs (kn-dev spec p8/40 R41, `formula-check.v1` `usedBy`): what it may
/// read there.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Surface {
    #[default]
    FormulaField,
    ValidationRule,
    Derive,
    PageValue,
    VisibleWhen,
    FormVisibleWhen,
    ApplicableWhen,
    DisplayRule,
    SealRule,
    LifecycleGuard,
    ApprovalCondition,
    FlowCondition,
    DocumentCondition,
    DecisionTable,
}

impl Surface {
    /// Whether it reads related records (R41).
    fn related(self) -> bool {
        matches!(
            self,
            Self::FormulaField | Self::ValidationRule | Self::Derive | Self::PageValue | Self::VisibleWhen
        )
    }
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identifier {
    #[serde(rename = "type")]
    kind: String,
    id: String,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    data: Identifier,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Relationships {
    collection_id: Link,
    field_id: Option<Link>,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(rename = "type")]
    _kind: String,
    attributes: Attributes,
    relationships: Relationships,
}

fn malformed(pointer: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "INVALID_PAYLOAD",
        "Malformed formula-checks document",
    )
    .with_source(Source::Pointer(pointer.to_owned()))
}
fn not_found(pointer: &str) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "Formula check metadata was not found",
    )
    .with_source(Source::Pointer(pointer.to_owned()))
}
fn parse(bytes: &[u8]) -> Result<Input, ApiError> {
    let document: Value = serde_json::from_slice(bytes).map_err(|_| malformed("/data"))?;
    let root = document.as_object().ok_or_else(|| malformed("/data"))?;
    if root
        .keys()
        .any(|key| !matches!(key.as_str(), "data" | "jsonapi" | "meta"))
    {
        return Err(malformed("/"));
    }
    if root.get("meta").is_some_and(|meta| !meta.is_object()) {
        return Err(malformed("/meta"));
    }
    if let Some(jsonapi) = root.get("jsonapi")
        && (jsonapi.as_object().is_none_or(|object| object.len() != 1) || jsonapi.get("version") != Some(&json!("1.1")))
    {
        return Err(malformed("/jsonapi"));
    }
    if document.pointer("/data/attributes/values").is_some_and(Value::is_null)
        || document
            .pointer("/data/relationships/fieldId")
            .is_some_and(Value::is_null)
    {
        return Err(malformed("/data"));
    }
    let data = body::resource_object_value(document, Target::Create("formula-checks"))?;
    let input: Input = serde_json::from_value(Value::Object(data)).map_err(|_| malformed("/data"))?;
    if input.relationships.collection_id.data.kind != "collections"
        || input
            .relationships
            .field_id
            .as_ref()
            .is_some_and(|field| field.data.kind != "fields")
    {
        return Err(malformed("/data/relationships"));
    }
    Ok(input)
}
fn expected(result: FormulaReturnType) -> ValueType {
    match result {
        FormulaReturnType::Text => ValueType::Text,
        FormulaReturnType::Number => ValueType::Number,
        FormulaReturnType::Boolean => ValueType::Boolean,
        FormulaReturnType::Money => ValueType::Money,
    }
}
fn return_mismatch() -> Diagnostic {
    Diagnostic {
        code: "RETURN_TYPE".to_owned(),
        message: "Formula result does not match its immutable declared return type".to_owned(),
        position: None,
    }
}
fn draft(collection: &Collection, name: &str, formula: FormulaSpec) -> Result<Collection, ApiError> {
    let mut collection = collection.clone();
    let mut field = collection
        .field(name)
        .or_else(|| collection.fields.first())
        .cloned()
        .ok_or_else(|| ApiError::internal(&"collection has no logical fields"))?;
    field.spec = FieldSpec::new(name, "FORMULA");
    field.spec.formula = Some(formula);
    field.entry.key = "FORMULA".to_owned();
    field.entry.computed = true;
    field.entry.storage_type = None;
    field.entry.storage_config = None;
    field.entry.validation = None;
    field.entry.companions = None;
    field.entry.unique = None;
    field.entry.schema = None;
    field.entry.relationship = None;
    field.entry.search = None;
    field.entry.aliases = None;
    field.entry.renderer = Some("formula".to_owned());
    field.entry.formatter = None;
    field.entry.masking = None;
    field.required = false;
    field.rules = Default::default();
    field.pattern = None;
    field.type_rules = Default::default();
    field.type_pattern = None;
    field.type_schema = None;
    field.companion_of = None;
    field.audit = false;
    collection.fields.retain(|existing| existing.name() != name);
    collection.fields.push(field);
    Ok(collection)
}

/// Body/metadata check and optional sample preview; this function never reads a source record.
pub async fn serve<G: Gate>(
    gate: &G,
    engine: &Engine,
    db: &Db,
    settings: &Settings,
    ctx: &Context,
    head: &core_settings::api::RequestHead,
    bytes: &[u8],
) -> Result<axum::response::Response, ApiError> {
    let identity = gate.identify(head).await?;
    if gate.subject(&identity).is_none() {
        return Err(ApiError::no_credential());
    }
    let scope = gate.scope(&identity);
    let mut tx = db
        .begin_tenant_read(&scope, kn_db::NodeBinding::root("core-api:formula_checks"))
        .await
        .map_err(|error| ApiError::internal(&error))?;
    let caller = gate.caller(&identity, &mut tx).await?;
    if !gate.permission_result(&caller, "CUSTOMIZE_APPLICATION")? {
        return Err(ApiError::forbidden("CUSTOMIZE_APPLICATION", "formula checks"));
    }
    let evidence = gate.authorization(&identity, &caller);
    engine.verify_setup_snapshot(&mut tx, evidence.as_deref()).await?;
    let input = parse(bytes)?;
    let registry = engine.pipeline().registry();
    // Kn-dev spec p10/09 R22: the linkage ids are wire ids of `collections` and `fields`.
    let id = registry
        .prefixes()
        .stored("collections", &input.relationships.collection_id.data.id)
        .map_err(|problem| crate::body::invalid_id("/data/relationships/collectionId/data/id", &problem))?;
    let collections = registry
        .get("collections")
        .ok_or_else(|| ApiError::internal(&"collections metadata unavailable"))?;
    let metadata = store::find(&mut Tx::Tenant(&mut tx), collections, id, false)
        .await?
        .ok_or_else(|| not_found("/data/relationships/collectionId"))?;
    let name = metadata
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::internal(&"collection metadata has no name"))?;
    let resolved = engine.resolve(&mut tx, name, Fresh::Database { lock: false }).await?;
    let mut collection = resolved.collection.clone();
    let mut immutable = false;
    if let Some(field) = input.relationships.field_id {
        let field_id = registry
            .prefixes()
            .stored("fields", &field.data.id)
            .map_err(|problem| crate::body::invalid_id("/data/relationships/fieldId/data/id", &problem))?;
        let fields = registry
            .get("fields")
            .ok_or_else(|| ApiError::internal(&"fields metadata unavailable"))?;
        let field = store::find(&mut Tx::Tenant(&mut tx), fields, field_id, false)
            .await?
            .ok_or_else(|| not_found("/data/relationships/fieldId"))?;
        if field
            .get("collectionId")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::try_parse(id).ok())
            != Some(id)
        {
            return Err(not_found("/data/relationships/fieldId"));
        }
        let name = field
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ApiError::internal(&"field metadata has no name"))?;
        immutable = field
            .get("formula")
            .and_then(|formula| serde_json::from_value::<FormulaSpec>(formula.clone()).ok())
            .is_some_and(|old| old.return_type != input.attributes.return_type);
        collection = draft(
            &collection,
            name,
            FormulaSpec {
                expression: input.attributes.expression.clone(),
                return_type: input.attributes.return_type,
            },
        )?;
    }
    let view = settings
        .tenant(tx.tenant())
        .await
        .map_err(|error| ApiError::internal(&error))?;
    let options = FormulaOptions::from_view(&view)?;
    let environment = Environment::new(&jiff::Timestamp::now().to_string(), &options.time_zone)
        .map_err(|_| ApiError::internal(&"formula environment unavailable"))?;
    // Kn-dev spec p8/40 R43, R53: the draft's paths against the definitions as they stand, a name
    // the author may not read among the unknown ones.
    let surface = input.attributes.used_by;
    let targets = core_metadata::related::targets(
        &mut Tx::Tenant(&mut tx),
        registry,
        &collection,
        &[&input.attributes.expression],
    )
    .await?;
    let mut readable = BTreeMap::new();
    for target in targets.values() {
        let scope = match gate.access(&caller, &mut tx, target, Operation::Read).await {
            Ok(scope) => Some(scope),
            Err(error) if error.is_denial() => None,
            Err(error) => return Err(error),
        };
        readable.insert(target.name().to_owned(), scope);
    }
    let mut host = core_metadata::lookups::HostData::of(&resolved.collection)
        .cloned()
        .unwrap_or_default();
    host.related = Some(core_metadata::related::Related::strict(Arc::new(targets)));
    let related_limits = host.related_limits;
    collection.host_data = host.slot();
    // Kn-dev spec p10/05 R8: a formula field's check compiles as its save does, over the tenant's
    // lookup tables and decision tables.
    let schema = Arc::new(CollectionFormulas::logical_schema(&collection));
    let paths = core_metadata::related::Paths::of(
        &collection,
        schema,
        core_metadata::lookups::HostData::of(&collection).and_then(|host| host.related.clone()),
    );
    let related: Arc<dyn core_formula::RelatedCatalog> = Arc::new(paths.clone());
    let formula = FormulaEngine::with_capabilities(core_formula::Capabilities {
        related: surface.related().then_some(related),
        ..core_metadata::lookups::HostData::of(&resolved.collection)
            .map(core_metadata::lookups::HostData::capabilities)
            .unwrap_or_default()
    });
    // Kn-dev spec p8/16 R1, R2: each lookup is an input typed as its target field.
    let mut inputs = Vec::new();
    let mut lookup_problems = Vec::new();
    for (name, lookup) in input.attributes.lookups.iter().flatten() {
        let target = collection
            .field(&lookup.reference)
            .filter(|reference| !reference.config().many && reference.type_field().is_none())
            .and_then(core_model::Field::target)
            .map(str::to_owned);
        let resolved_target = match target {
            Some(target) if collection.field(name).is_none() => engine
                .resolve(&mut tx, &target, Fresh::Database { lock: false })
                .await
                .ok()
                .map(|resolved| resolved.collection.clone()),
            _ => None,
        };
        let field = resolved_target
            .as_ref()
            .and_then(|target| target.field(&lookup.field))
            .filter(|field| !field.spec.encrypted && field.companion_of.is_none())
            // Kn-dev spec p8/40 R49.
            .filter(|field| {
                field.spec.formula.is_none()
                    || resolved_target
                        .as_ref()
                        .is_none_or(|target| !core_metadata::derive::reads_related(target, field.name()))
            });
        match field {
            Some(field) => inputs.push((
                name.clone(),
                core_formula::FieldType {
                    value_type: CollectionFormulas::logical_type(field),
                    nullable: true,
                },
            )),
            None => lookup_problems.push(Diagnostic {
                code: "LOOKUP".to_owned(),
                message: format!("Lookup '{name}' does not read a field of a single-valued reference's target"),
                position: None,
            }),
        }
    }
    let mut schema = CollectionFormulas::logical_schema(&collection);
    for (name, field_type) in &inputs {
        schema.entry(name.clone()).or_insert(*field_type);
    }
    let schema = Arc::new(schema);
    let mut report = formula.check(&input.attributes.expression, Some(schema.as_ref()), options.limits);
    // The author's own reads and the live depth, on a surface that reads related records.
    if surface.related() {
        let reads = |target: &str, name: &str| {
            readable
                .get(target)
                .is_none_or(|scope| scope.as_ref().is_some_and(|scope| scope.admits_field(name)))
        };
        if let Some(problem) = paths.draft_problem(
            &input.attributes.expression,
            related_limits.max_depth,
            options.limits,
            &reads,
        ) {
            report.valid = false;
            report.inferred_type = None;
            report.diagnostics.retain(|found| found.position != problem.position);
            report.diagnostics.push(problem);
        }
    }
    if !lookup_problems.is_empty() {
        report.valid = false;
        report.diagnostics.extend(lookup_problems);
    }
    if report.valid
        && (immutable
            || report
                .inferred_type
                .is_some_and(|kind| kind != ValueType::Null && kind != expected(input.attributes.return_type)))
    {
        report.valid = false;
        report.diagnostics.push(return_mismatch());
    }
    let hard = Limits {
        max_expression_bytes: 1_048_576,
        max_nesting: 512,
        ..options.limits
    };
    let mut plan = None;
    if report.valid {
        match CollectionFormulas::compile(&collection, hard) {
            Ok(compiled) => {
                let refused = (!surface.related())
                    .then(|| compiled.refused_path(&input.attributes.expression, options.limits))
                    .flatten();
                let over = surface == Surface::FormulaField
                    && core_metadata::related::reads_path(&input.attributes.expression)
                    && core_metadata::related::count(compiled.references()) > related_limits.max_paths;
                if let Some(problem) = refused {
                    report.valid = false;
                    report.diagnostics.push(problem);
                } else if over {
                    report.valid = false;
                    report.diagnostics.push(Diagnostic {
                        code: core_metadata::related::LIMIT.to_owned(),
                        message: format!(
                            "The formula fields of one collection follow at most {} relationship paths",
                            related_limits.max_paths
                        ),
                        position: None,
                    });
                }
                plan = Some(compiled.with_inputs(inputs.clone()));
            }
            Err(problems) => {
                report.valid = false;
                report
                    .diagnostics
                    .extend(problems.into_iter().map(|problem| problem.diagnostic));
            }
        }
    }
    report.diagnostics.sort_by(|left, right| {
        left.position
            .unwrap_or(u32::MAX)
            .cmp(&right.position.unwrap_or(u32::MAX))
            .then(left.code.cmp(&right.code))
    });
    report.diagnostics.dedup();
    let mut attributes = serde_json::to_value(&report)
        .map_err(|error| ApiError::internal(&error))?
        .as_object()
        .cloned()
        .ok_or_else(|| ApiError::internal(&"formula report unavailable"))?;
    attributes.insert("environment".to_owned(), json!(environment));
    attributes.insert("engineVersion".to_owned(), json!(core_formula::ENGINE_VERSION));
    attributes.insert("tzdbVersion".to_owned(), json!(core_formula::tzdb_version()));
    attributes.insert("limits".to_owned(), json!(options.limits));
    if report.valid
        && let Some(values) = input.attributes.values
    {
        let plan = plan.ok_or_else(|| ApiError::internal(&"checked formula plan unavailable"))?;
        let compiled = formula
            .compile_shared(&input.attributes.expression, Some(schema.clone()), options.limits)
            .map_err(|_| ApiError::internal(&"checked formula compilation changed"))?;
        let mut failures = BTreeMap::new();
        for field in &collection.fields {
            if let Some(source) = &field.spec.formula
                && let Err(error) = formula.compile_shared(&source.expression, Some(schema.clone()), options.limits)
            {
                failures.insert(field.name().to_owned(), error);
            }
        }
        let preview = match plan.preview(&compiled, &values, &environment, options.limits, &failures) {
            Ok(value) => json!({"value":value}),
            Err(error) => json!({"value":null,"error":error}),
        };
        attributes.insert("preview".to_owned(), preview);
    }
    engine.check_definition(&mut tx, &resolved).await?;
    if !gate.permission_result(&caller, "CUSTOMIZE_APPLICATION")? {
        return Err(ApiError::forbidden("CUSTOMIZE_APPLICATION", "formula checks"));
    }
    let current = gate.authorization(&identity, &caller);
    if evidence.as_ref().map(|value| value.authorization_version())
        != current.as_ref().map(|value| value.authorization_version())
    {
        return Err(ApiError::busy("authorization metadata changed"));
    }
    engine.verify_setup_snapshot(&mut tx, current.as_deref()).await?;
    tx.commit().await.map_err(|error| ApiError::internal(&error))?;
    Ok(ctx.document(
        StatusCode::CREATED,
        &json!({"data":{"type":"formula-checks","id":Uuid::now_v7().to_string(),"attributes":attributes}}),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    fn input() -> Value {
        json!({"data":{"type":"formula-checks","attributes":{"expression":"size + 1","returnType":"NUMBER","values":{"size":3}},
        "relationships":{"collectionId":{"data":{"type":"collections","id":"0190a0b0-0000-7000-8000-000000000001"}}}}})
    }
    #[test]
    fn requests_are_closed_typed_and_keep_standard_jsonapi_identity_rules() {
        let valid = input();
        assert_eq!(
            parse(valid.to_string().as_bytes()).unwrap().attributes.expression,
            "size + 1"
        );
        for pointer in [
            "/extra",
            "/data/extra",
            "/data/attributes/hostFunction",
            "/data/relationships/extra",
        ] {
            let mut bad = input();
            let (parent, name) = pointer.rsplit_once('/').unwrap();
            let object = if parent.is_empty() {
                bad.as_object_mut().unwrap()
            } else {
                bad.pointer_mut(parent).unwrap().as_object_mut().unwrap()
            };
            object.insert(name.to_owned(), json!(true));
            assert_eq!(
                parse(bad.to_string().as_bytes()).unwrap_err().status(),
                StatusCode::BAD_REQUEST,
                "{pointer}"
            );
        }
        for (pointer, value) in [
            ("/data/attributes/values", Value::Null),
            ("/data/attributes/returnType", json!("DATE")),
            ("/data/attributes/expression", json!(3)),
            ("/data/relationships/collectionId/data/type", json!("users")),
        ] {
            let mut bad = input();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert_eq!(
                parse(bad.to_string().as_bytes()).unwrap_err().status(),
                StatusCode::BAD_REQUEST,
                "{pointer}"
            );
        }
        let mut id = input();
        id["data"]["id"] = json!("client");
        assert_eq!(
            parse(id.to_string().as_bytes()).unwrap_err().code(),
            "CLIENT_ID_UNSUPPORTED"
        );
        let mut kind = input();
        kind["data"]["type"] = json!("records");
        assert_eq!(parse(kind.to_string().as_bytes()).unwrap_err().code(), "TYPE_CONFLICT");
    }
    /// Kn-dev spec p8/40 R41, R53: `usedBy` is closed, defaults to a formula field, and every
    /// surface kn-protocol names is one of ours; only the five of R41 read related records.
    #[test]
    fn used_by_names_the_surface() {
        assert_eq!(
            parse(input().to_string().as_bytes()).unwrap().attributes.used_by,
            Surface::FormulaField
        );
        let schema: Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../kn-protocol/schemas/core/formula-check.v1.schema.json"
            ))
            .unwrap(),
        )
        .unwrap();
        let mut related = Vec::new();
        for name in used_by_enum(&schema).unwrap() {
            let mut body = input();
            body["data"]["attributes"]["usedBy"] = name.clone();
            if parse(body.to_string().as_bytes()).unwrap().attributes.used_by.related() {
                related.push(name.as_str().unwrap().to_owned());
            }
        }
        related.sort();
        assert_eq!(
            related,
            [
                "derive",
                "formula-field",
                "page-value",
                "validation-rule",
                "visible-when"
            ]
        );
        let mut bad = input();
        bad["data"]["attributes"]["usedBy"] = json!("elsewhere");
        assert_eq!(
            parse(bad.to_string().as_bytes()).unwrap_err().status(),
            StatusCode::BAD_REQUEST
        );
    }
    /// The `enum` of the schema's `usedBy`, wherever it stands.
    fn used_by_enum(value: &Value) -> Option<Vec<Value>> {
        match value {
            Value::Object(map) => map
                .get("usedBy")
                .and_then(|used_by| used_by.get("enum"))
                .and_then(Value::as_array)
                .cloned()
                .or_else(|| map.values().find_map(used_by_enum)),
            Value::Array(items) => items.iter().find_map(used_by_enum),
            _ => None,
        }
    }
    #[test]
    fn draft_substitution_preserves_the_original_and_reports_actual_self_cycles() {
        let original = crate::testing::gadgets();
        let draft = draft(
            &original,
            "size",
            FormulaSpec {
                expression: "size + 1".to_owned(),
                return_type: FormulaReturnType::Number,
            },
        )
        .unwrap();
        assert!(!original.field("size").unwrap().entry.computed);
        let problems = CollectionFormulas::compile(&draft, Limits::default()).unwrap_err();
        assert!(
            problems
                .iter()
                .any(|problem| problem.field == "size" && problem.diagnostic.code == "CYCLE")
        );
        assert!(draft.field("size").unwrap().entry.problems().is_empty());
    }
}
