//! The size of a tool's result (kn-dev spec p8/41 R18–R20). A result the model reads is bounded by
//! `max-model-result-bytes`; one a person must see whole, the view app's own and a file by
//! `max-result-bytes` alone, and so is a read that no argument can make smaller. A read over its
//! bound names the arguments that make it smaller; a write over it still says it was done.

use http::StatusCode;
use serde_json::{Map, Value, json};

use crate::tools::{RESULT_TOO_LARGE, ToolResult};
use crate::{automation, catalog, components, describe, open, operations, reports, tree, view};

/// The default of the module setting `max-model-result-bytes` (R18).
pub const DEFAULT_MAX_MODEL_RESULT_BYTES: usize = 49_152;

/// The tools whose result `max-model-result-bytes` never bounds (R18): the view app's, a view's
/// definition, and what a person must see whole. Every draft and every file is one too.
pub const WHOLE: [&str; 8] = [
    view::VIEW_REQUEST,
    open::VIEW_OPEN,
    view::SHOW_VIEW,
    view::SHOW_RECORD,
    reports::SHOW_REPORT,
    catalog::PLAN_CONFIG,
    catalog::APPLY_CONFIG,
    "get_operation_plan",
];

/// The arguments of `tool` that make its result smaller, `page.size` for the member of `page`
/// (R19). Empty for a tool that has none.
pub fn narrowing(tool: &str) -> Vec<&'static str> {
    match tool {
        catalog::LIST_COLLECTIONS => vec!["search"],
        catalog::LIST_RECORDS => vec!["fields", "page.size", "filter"],
        catalog::GET_RECORD => vec!["fields"],
        catalog::LIST_CONFIG_ITEMS => vec!["page.size", "key"],
        catalog::EXPORT_CONFIG => vec!["roots"],
        components::DESCRIBE_VIEW_COMPONENTS => vec!["keys"],
        describe::DESCRIBE_TOOL => vec!["argument"],
        automation::LIST_FLOW_RUNS => vec!["page.size", "status"],
        automation::LIST_APPROVALS => vec!["page.size", "status"],
        automation::SEARCH => vec!["size"],
        // Kn-dev spec p11/01 R47.
        reports::PREVIEW_REPORT => vec!["attributes.definition", "attributes.datasets"],
        // Kn-dev spec p11/02 R44: a saved report is what it is, so fewer of its datasets.
        reports::RUN_REPORT => vec!["attributes.datasets"],
        _ => operations::generated(tool)
            .map(operations::Operation::narrowing)
            .unwrap_or_default(),
    }
}

/// Whether a call of `tool` changes data: its result over the bound is no error (R20).
fn writes(tool: &str) -> bool {
    matches!(
        tool,
        catalog::CREATE_RECORD
            | catalog::UPDATE_RECORD
            | catalog::DELETE_RECORD
            | catalog::APPLY_CONFIG
            | catalog::SEED_RECORDS
            | automation::RUN_FLOW
            | automation::SUBMIT_FOR_APPROVAL
    ) || automation::is_action_name(tool)
        || operations::draft(tool).is_some()
        || operations::generated(tool).is_some_and(|op| op.tier != operations::Tier::Read)
}

/// The bytes a result of `tool` may be, of the install's `max-model-result-bytes` and
/// `max-result-bytes` (R18, R19).
pub fn bound(tool: &str, model: usize, all: usize) -> usize {
    let whole = WHOLE.contains(&tool)
        || automation::is_action_name(tool)
        || operations::draft(tool).is_some()
        || operations::generated(tool).is_some_and(|op| op.blob);
    if whole || !writes(tool) && narrowing(tool).is_empty() {
        all
    } else {
        model.min(all)
    }
}

/// What becomes of a result of one call that is over its bound.
#[derive(Clone, Debug)]
pub(crate) struct Over {
    hint: String,
    /// A write's operation and the id its arguments name.
    done: Option<(String, Option<String>)>,
}

impl Over {
    /// Of a call of `tool` with `arguments`.
    pub(crate) fn of(tool: &str, arguments: &Value) -> Self {
        let done = writes(tool).then(|| {
            let operation = if operations::draft(tool).is_some() {
                // What was done is the plan, not the change it drafts.
                tree::CREATE_OPERATION_PLAN.to_owned()
            } else {
                tree::operations_of(tool)
                    .and_then(|mut operations| operations.pop())
                    .unwrap_or_else(|| tool.to_owned())
            };
            let id = arguments.get("id").and_then(Value::as_str);
            (operation, id.map(str::to_owned))
        });
        Self {
            hint: hint(&narrowing(tool)),
            done,
        }
    }

    /// Of a read whose refusal says `hint`.
    pub(crate) fn hint(hint: &str) -> Self {
        Self {
            hint: hint.to_owned(),
            done: None,
        }
    }

    /// The answer in place of `result`, `bytes` long when that is known, over `max_bytes`.
    pub(crate) fn answer(
        &self,
        result: Option<&Value>,
        bytes: Option<usize>,
        max_bytes: usize,
    ) -> ToolResult {
        let mut size = Map::new();
        if let Some(bytes) = bytes {
            size.insert("bytes".into(), json!(bytes));
        }
        size.insert("maxBytes".into(), json!(max_bytes));
        let Some((operation, named)) = &self.done else {
            let mut extra = Map::new();
            extra.insert("meta".into(), Value::Object(size));
            return ToolResult::local(
                StatusCode::PAYLOAD_TOO_LARGE,
                RESULT_TOO_LARGE,
                format!("The result is over {max_bytes} bytes. {}", self.hint),
                extra,
            );
        };
        let mut done = Map::new();
        done.insert("operation".into(), json!(operation));
        let id = result
            .and_then(|result| result.pointer("/data/id"))
            .and_then(Value::as_str)
            .or(named.as_deref());
        if let Some(id) = id {
            done.insert("id".into(), json!(id));
        }
        let mut answer = json!({"done": done, "omitted": size});
        // A draft's command is what the person needs next.
        if let Some(approval) = result.and_then(|result| result.get("approval")) {
            answer["approval"] = approval.clone();
        }
        ToolResult::ok(answer)
    }
}

/// The sentence that names `arguments` (R19).
fn hint(arguments: &[&str]) -> String {
    let asks: Vec<&str> = arguments
        .iter()
        .map(|argument| match *argument {
            "fields" => "name only the fields you need in fields",
            "page.size" => "ask for a smaller page.size",
            "filter" => "narrow filter",
            "key" => "name one item's key",
            "keys" => "name the blocks you need in keys",
            "roots" => "select items with roots and a closure",
            "search" => "search for part of a name with search",
            "size" => "ask for a smaller size",
            "status" => "choose one status",
            "argument" => "read one part of it with argument",
            "attributes.definition" => "set a limit in attributes.definition",
            "attributes.datasets" => "name the datasets you need in attributes.datasets",
            _ => "ask for less",
        })
        .collect();
    let Some((last, first)) = asks.split_last() else {
        return "No argument of this tool makes it smaller.".to_owned();
    };
    let text = if first.is_empty() {
        (*last).to_owned()
    } else {
        format!("{} or {last}", first.join(", "))
    };
    let mut letters = text.chars();
    match letters.next() {
        Some(letter) => format!("{}{}.", letter.to_uppercase(), letters.as_str()),
        None => text,
    }
}
