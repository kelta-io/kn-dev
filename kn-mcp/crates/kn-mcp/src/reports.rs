//! Kn-dev spec p11/01 R47, R47a: `describe_report_format`, how a report definition is written; and
//! kn-dev spec p11/03 R2, R6: its answer for one collection, and `show_report`, which draws a report
//! in the chat.
//!
//! `preview_report` takes its definition as a plain object: the format would be in the model's
//! context before it does anything. `describe_report_format` answers it once, when it is needed. Its
//! text is the agent doc `kn://docs/reports`, for the clients that read no resources. With a
//! `collection` it answers that collection's source card alone (`getReportSource`): one card per
//! collection the model uses.
//!
//! It is listed exactly when `preview_report` is, so the gate, the toolset switch and the bound on
//! operation tools are decided in one place. `show_report` is listed for whoever has `run_report`
//! and the view tools: the View runs the report through `view_request`.

use std::sync::LazyLock;

use http::{Method, StatusCode};
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::describe;
use crate::metrics::ToolOutcome;
use crate::operations::Operations;
use crate::platform::{Api, ApiCall, ApiError};
use crate::results::Over;
use crate::tools::{ToolResult, invalid, platform_error, problems};
use crate::transport::Workspace;
use crate::view::{self, ReportOf};

/// The tool's name.
pub const DESCRIBE_REPORT_FORMAT: &str = "describe_report_format";
/// The operation whose definition it describes.
pub const PREVIEW: &str = "previewReport";
/// The operation it answers a collection's source card with (kn-dev spec p11/03 R2).
pub const SOURCE: &str = "getReportSource";
/// That operation's tool.
pub const PREVIEW_REPORT: &str = "preview_report";
/// The tool that runs a saved report (kn-dev spec p11/02 R44).
pub const RUN_REPORT: &str = "run_report";
/// Its operation.
pub const RUN: &str = "runReport";
/// The tool that draws a report in the chat (kn-dev spec p11/03 R6).
pub const SHOW_REPORT: &str = "show_report";
/// A definition the checker refuses, as core names it.
const REPORT_INVALID: &str = "REPORT_INVALID";
/// The format: `kn://docs/reports`.
pub const FORMAT: &str = include_str!("../../../docs/agents/reports.md");
/// The most bytes of one answer of [`DESCRIBE_REPORT_FORMAT`] (R47; kn-dev spec p11/03 R2).
pub const MAX_ANSWER_BYTES: usize = 16 * 1024;

/// Whether the caller gets [`DESCRIBE_REPORT_FORMAT`]: they get `preview_report`.
pub fn listed(operations: &Operations) -> bool {
    operations.listed_operation(PREVIEW).is_some()
}

/// Whether the caller gets [`SHOW_REPORT`]: they get `run_report` and the View's relay.
pub fn show_listed(catalog: &Catalog, operations: &Operations) -> bool {
    view::listed(catalog) && operations.listed_operation(RUN).is_some()
}

fn input() -> Value {
    json!({"type": "object", "additionalProperties": false, "properties": {
        "collection": {"type": "string", "pattern": "^[A-Za-z0-9_-]{1,100}$",
            "description": "A collection's name: answers what a report over it may use, not the format."}
    }})
}

/// `tools/list`'s entry.
pub fn tool() -> Value {
    json!({
        "name": DESCRIBE_REPORT_FORMAT,
        "title": "Describe the report format",
        "description": "How to write the definition preview_report takes: its members, worked examples, the problem codes and how to read the answer. Read it once before writing a report. Then call it with collection for each collection you report on: that answers only what a report over it may use, as the user: its fields and paths with their use, type and choices, its date fields and its metrics. Prefer a metric when one fits the question. leftOut names what did not fit. It reads no record.",
        "inputSchema": input(),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
    })
}

/// `describe_report_format`: the format, the same text as the structured `format` and as the text
/// item; with `collection`, that collection's source card alone (kn-dev spec p11/03 R2).
pub async fn call(api: &dyn Api, arguments: &Value) -> ToolResult {
    if let Some((pointer, detail)) = problems(&input(), arguments).into_iter().next() {
        return invalid(&pointer, detail);
    }
    let Some(collection) = arguments.get("collection").and_then(Value::as_str) else {
        let mut result = ToolResult::ok(json!({"format": FORMAT}));
        result.text = Some(FORMAT.to_owned());
        return result;
    };
    let read = api
        .send(ApiCall::get(&["report-sources", collection], Vec::new()))
        .await
        .and_then(|document| {
            document
                .pointer("/data/attributes")
                .and_then(Value::as_object)
                .cloned()
                .ok_or(ApiError::Answer)
        });
    match read {
        Ok(card) => ToolResult::ok(Value::Object(fitted(without_starts(card)))),
        Err(error) => platform_error(error, MAX_ANSWER_BYTES, &Over::hint(CARD_HINT)),
    }
}

const CARD_HINT: &str = "Read the collection with describe_collection.";

/// `card` without what the builder begins with (kn-dev spec p11/04 R2): an assistant writes its own.
fn without_starts(mut card: Map<String, Value>) -> Map<String, Value> {
    card.remove("start");
    let metrics = card.get_mut("metrics").and_then(Value::as_array_mut);
    for metric in metrics
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        metric.remove("start");
    }
    card
}

fn size_of(card: &Map<String, Value>) -> usize {
    serde_json::to_vec(card).map_or(usize::MAX, |bytes| bytes.len())
}

/// `card` within [`MAX_ANSWER_BYTES`] (kn-dev spec p11/03 R2): past that it goes without its help
/// texts, then its picklist options, then the paths through references, and `leftOut` names what
/// is missing. A card still over it, of a collection with hundreds of fields, keeps the first
/// fields and metrics that fit.
fn fitted(mut card: Map<String, Value>) -> Map<String, Value> {
    type Cut = fn(&mut Vec<Value>);
    let cuts: [(&str, Cut); 3] = [
        ("help", |fields| {
            for field in fields.iter_mut().filter_map(Value::as_object_mut) {
                field.remove("help");
            }
        }),
        ("options", |fields| {
            for field in fields.iter_mut().filter_map(Value::as_object_mut) {
                if field.remove("options").is_some() {
                    field.insert("moreOptions".into(), json!(true));
                }
            }
        }),
        ("paths", |fields| {
            let references: Vec<String> = fields
                .iter()
                .filter(|field| field["type"] == "reference")
                .filter_map(|field| Some(format!("{}.", field["path"].as_str()?)))
                .collect();
            fields.retain(|field| {
                let path = field["path"].as_str().unwrap_or_default();
                !references
                    .iter()
                    .any(|reference| path.starts_with(reference))
            });
        }),
    ];
    let mut left: Vec<&str> = Vec::new();
    for (name, cut) in cuts {
        if size_of(&card) <= MAX_ANSWER_BYTES {
            return card;
        }
        if let Some(fields) = card.get_mut("fields").and_then(Value::as_array_mut) {
            cut(fields);
        }
        left.push(name);
        card.insert("leftOut".into(), json!(left));
    }
    while size_of(&card) > MAX_ANSWER_BYTES {
        let longest = ["fields", "metrics"]
            .into_iter()
            .max_by_key(|name| card.get(*name).map_or(0, |list| list.to_string().len()))
            .unwrap_or("fields");
        let Some(list) = card.get_mut(longest).and_then(Value::as_array_mut) else {
            return card;
        };
        // A tenth at a time: the last ones are the least used, and the card is measured again.
        let keep = list.len() - list.len().div_ceil(10);
        if list.is_empty() {
            return card;
        }
        list.truncate(keep);
        if !left.contains(&longest) {
            left.push(longest);
            card.insert("leftOut".into(), json!(left));
        }
    }
    card
}

/// `show_report`'s input: `view-result.v1` `$defs/showReportInput`.
static SHOW_INPUT: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str::<Value>(view::RESULT_SCHEMA)
        .ok()
        .and_then(|schema| schema.pointer("/$defs/showReportInput").cloned())
        .map(|mut input| {
            if let Some(input) = input.as_object_mut() {
                input.remove("description");
            }
            input
        })
        .unwrap_or(Value::Null)
});

/// `tools/list`'s entry of [`SHOW_REPORT`].
pub fn show_tool() -> Value {
    json!({
        "name": SHOW_REPORT,
        "title": "Show a report",
        "description": "Draws a report in the person's client, which runs it as them: its charts and tables, with working parameters. Pass report, the id of a saved one (find it with list_records on reports), or definition, one you wrote that preview_report ran, and parameters if the person chose any. The answer holds no figures: call run_report or preview_report when you need them. A definition is not saved by showing it: create_record on reports saves it, for the user alone. Never call a report shared, published or scheduled when you only drafted that.",
        "inputSchema": SHOW_INPUT.clone(),
        "annotations": {"readOnlyHint": true, "openWorldHint": false},
        "_meta": {"ui": {"resourceUri": view::VIEW_URI}},
    })
}

/// `show_report` (kn-dev spec p11/03 R6): the report's page as core makes it for the caller, read
/// here so the View opens no system collection.
pub async fn show(
    catalog: &Catalog,
    api: &dyn Api,
    arguments: &Value,
    max_bytes: usize,
    workspace: &Workspace,
) -> ToolResult {
    if let Some(refused) = describe::refusal(problems(&SHOW_INPUT, arguments)) {
        return refused;
    }
    let saved = arguments.get("report").and_then(Value::as_str);
    let report = match (saved, arguments.get("definition")) {
        (Some(id), None) => ReportOf::Saved(id),
        (None, Some(definition)) => ReportOf::Draft(definition),
        _ => {
            return invalid(
                "",
                "Pass the id of a saved report (report) or a definition, one of the two",
            );
        }
    };
    let page = match page_of(api, &report).await {
        Ok(page) => page,
        Err(refused) => return refused(max_bytes),
    };
    let parameters = arguments.get("parameters").cloned().unwrap_or(json!({}));
    view::shown_report(catalog, workspace, max_bytes, &report, page, parameters)
}

type Refused = Box<dyn FnOnce(usize) -> ToolResult + Send>;

/// The page of `report`: a saved one's own, or the one the check of a definition answers.
async fn page_of(api: &dyn Api, report: &ReportOf<'_>) -> Result<Value, Refused> {
    let call = match report {
        ReportOf::Saved(id) => ApiCall::get(&["reports", id], Vec::new()),
        ReportOf::Draft(definition) => ApiCall::new(
            Method::POST,
            &["report-checks"],
            Vec::new(),
            Some(
                json!({"data": {"type": "report-checks", "attributes": {"definition": definition}}}),
            ),
        ),
    };
    let failed = |error: ApiError| -> Refused {
        Box::new(move |max| platform_error(error, max, &Over::hint("Show a smaller report.")))
    };
    let document = api.send(call).await.map_err(failed)?;
    let attributes = document.pointer("/data/attributes");
    let problems = attributes.and_then(|checked| checked["problems"].as_array());
    if attributes.is_some_and(|checked| checked["valid"] == false)
        || problems.is_some_and(|all| all.iter().any(fails))
    {
        let refused = unsound(problems);
        return Err(Box::new(move |_| refused));
    }
    attributes
        .and_then(|attributes| attributes.get("page"))
        .filter(|page| page.is_object())
        .cloned()
        .ok_or_else(|| failed(ApiError::Answer))
}

/// Whether `problem` stops a definition the assistant wrote. A name its user cannot use is only a
/// warning to a reader; here it would draw a report without the figure it was for (R6, as R24).
fn fails(problem: &Value) -> bool {
    problem["severity"] == "error"
        || problem["code"]
            .as_str()
            .is_some_and(|code| code.ends_with("_UNAVAILABLE"))
}

/// The error of a definition that does not check: one entry per problem, at its pointer in
/// `definition`, with the hint core gave.
fn unsound(problems: Option<&Vec<Value>>) -> ToolResult {
    let errors: Vec<Value> = problems
        .into_iter()
        .flatten()
        .filter(|problem| fails(problem))
        .map(|problem| {
            let pointer = problem["pointer"].as_str().unwrap_or_default();
            let mut error = json!({
                "status": "422",
                "code": problem["code"],
                "title": "The report does not check",
                "detail": problem["detail"],
                "source": {"pointer": format!("/definition{pointer}")},
            });
            if let Some(hint) = problem.get("hint") {
                error["meta"] = json!({"hint": hint});
            }
            error
        })
        .collect();
    ToolResult {
        is_error: true,
        structured: json!({"status": StatusCode::UNPROCESSABLE_ENTITY.as_u16(), "code": REPORT_INVALID,
            "errors": describe::bounded(errors)}),
        outcome: ToolOutcome::ToolError,
        text: None,
        content: None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use core_reporting::testing::sales;

    use super::*;
    use crate::fixture::{self, Tenant};

    fn tenant() -> Tenant {
        Tenant::new(fixture::rows())
    }

    fn answered(arguments: &Value) -> ToolResult {
        futures::executor::block_on(call(&tenant(), arguments))
    }

    /// R47: the tool's text is the agent doc's, in both forms a client may read.
    #[test]
    fn format_is_the_doc() {
        let (_, doc) = crate::resources::FILES
            .iter()
            .find(|(file, _)| *file == "reports.md")
            .unwrap();
        let answer = answered(&json!({})).to_json();
        assert_eq!(answer["structuredContent"]["format"], *doc);
        assert_eq!(answer["content"][0]["text"], *doc);
        assert_eq!(answer["isError"], false);
        assert!(answered(&json!({"other": "deals"})).is_error);
        for rule in [
            "prefer a metric",
            "say whose data it is and what was hidden",
        ] {
            assert!(doc.contains(rule), "{rule}");
        }
        assert!(doc.contains("Use `limit`") && doc.contains("pass `datasets`"));
    }

    /// R47: at most 16 KB, as it is and as JSON.
    #[test]
    fn format_fits() {
        assert!(FORMAT.len() <= MAX_ANSWER_BYTES, "{}", FORMAT.len());
        let sent = answered(&json!({})).structured.to_string().len();
        assert!(sent <= MAX_ANSWER_BYTES, "{sent}");
    }

    /// R47: every problem a check can answer is named.
    #[test]
    fn format_names_every_problem() {
        for code in core_reporting::problem::codes() {
            assert!(FORMAT.contains(&format!("`{code}`")), "{code}");
        }
    }

    /// R47: six examples, each one a definition with nothing to say about it.
    #[test]
    fn examples_are_sound() {
        let world = sales(&json!({}));
        let examples: Vec<Value> = FORMAT
            .split("```json\n")
            .skip(1)
            .map(|rest| serde_json::from_str(rest.split("```").next().unwrap()).unwrap())
            .collect();
        assert_eq!(examples.len(), 6);
        for example in examples {
            let (checked, _) = world.check(&example);
            assert!(
                checked.problems.is_empty(),
                "{example}: {:?}",
                checked.problems
            );
            assert!(checked.sound.is_some(), "{example}");
            world.run(&example, &json!({})).unwrap();
        }
    }

    fn field(path: &str, kind: &str) -> Value {
        json!({"path": path, "label": path, "type": kind, "use": ["key", "filter"]})
    }

    fn card(fields: Vec<Value>) -> Value {
        json!({"collection": "deals", "label": "Deals", "dateFields": ["closedAt"],
            "fields": fields, "metrics": [{"name": "won", "label": "Won", "dimensions": []}]})
    }

    async fn card_of(attributes: Value) -> (ToolResult, Vec<String>) {
        let tenant = tenant();
        tenant.change(|rows| {
            rows.answers.insert(
                "report-sources/deals".to_owned(),
                Ok(json!({"data": {"type": "report-sources", "id": "deals", "attributes": attributes}})),
            );
        });
        let result = call(&tenant, &json!({"collection": "deals"})).await;
        (result, tenant.take_parts().1)
    }

    /// Kn-dev spec p11/03 R2: with `collection` the answer is that card, whole and alone, from one
    /// read; core's refusal comes back as it is.
    #[tokio::test]
    async fn card_alone() {
        let served = card(vec![field("stage", "picklist")]);
        let (result, sent) = card_of(served.clone()).await;
        assert!(!result.is_error);
        assert_eq!(result.structured, served);
        assert!(result.structured.get("format").is_none());
        assert_eq!(sent, ["GET report-sources/deals"]);

        // Kn-dev spec p11/04 R2: what the builder begins with is no part of an assistant's card.
        let mut with_starts = served.clone();
        with_starts["start"] = json!({"schemaVersion": 1, "datasets": []});
        with_starts["metrics"][0]["start"] = json!({"schemaVersion": 1, "datasets": []});
        assert_eq!(card_of(with_starts).await.0.structured, served);

        let tenant = tenant();
        tenant.change(|rows| {
            rows.answers.insert(
                "report-sources/deals".to_owned(),
                Err(fixture::refused(StatusCode::NOT_FOUND)),
            );
        });
        let closed = call(&tenant, &json!({"collection": "deals"})).await;
        assert!(closed.is_error);
        assert_eq!(closed.structured["errors"][0]["status"], "404");
        for bad in ["", "..", "a/b"] {
            assert!(answered(&json!({"collection": bad})).is_error, "{bad}");
        }
    }

    /// Kn-dev spec p11/03 R2: at most 16 KB: without help texts, then picklist options, then the
    /// paths through references, in that order, and `leftOut` names each.
    #[tokio::test]
    async fn card_fits_and_says_what_is_left_out() {
        let with = |count: usize, help: usize, options: usize, paths: usize| {
            let mut fields: Vec<Value> = (0..count)
                .map(|i| {
                    let mut field = field(&format!("field{i}"), "picklist");
                    field["help"] = json!("h".repeat(help));
                    field["options"] = (0..options)
                        .map(|o| json!({"value": format!("v{o}"), "label": format!("Choice {o}")}))
                        .collect();
                    field
                })
                .collect();
            fields.push(field("amount", "money"));
            fields.push(field("amount.currency", "text"));
            fields.push(field("account", "reference"));
            fields.extend((0..paths).map(|i| field(&format!("account.field{i}"), "text")));
            card(fields)
        };
        for (attributes, left) in [
            (with(10, 20, 2, 5), json!(null)),
            (with(80, 200, 0, 5), json!(["help"])),
            (with(40, 200, 50, 5), json!(["help", "options"])),
            (with(40, 200, 50, 400), json!(["help", "options", "paths"])),
            (
                with(900, 200, 50, 400),
                json!(["help", "options", "paths", "fields"]),
            ),
        ] {
            let (result, _) = card_of(attributes).await;
            let size = result.structured.to_string().len();
            assert!(size <= MAX_ANSWER_BYTES, "{left}: {size}");
            assert_eq!(result.structured["leftOut"], left);
            let gone = |name: &str| {
                left.as_array()
                    .is_some_and(|left| left.iter().any(|l| l == name))
            };
            let fields = result.structured["fields"].as_array().unwrap();
            let has = |path: &str| fields.iter().any(|field| field["path"] == path);
            assert_eq!(fields[0].get("help").is_none(), gone("help"));
            assert_eq!(fields[0].get("options").is_none(), gone("options"));
            assert_eq!(fields[0]["moreOptions"] == true, gone("options"));
            assert_eq!(has("account.field0"), !gone("paths"));
            assert_eq!(has("amount.currency"), !gone("fields"));
            assert!(has("field0"));
        }
    }
}
