//! kn-mcp's instruments (kn-dev spec p5/14 C19, p5/15 C13): `kn_mcp_requests_total{method, era,
//! outcome}` (`era`: `2025`, `2026` or `unknown`, kn-dev spec p8/12 C10), `kn_mcp_tool_calls_total{tool, outcome}`, `kn_mcp_tool_call_duration_seconds{tool}`
//! `kn_mcp_catalog_reads_total{part, outcome}` and kn-dev spec p8/08 R17's
//! `kn_mcp_view_requests_total{outcome}`, and kn-dev spec p8/21 R12's gauge `kn.mcp.in_flight` (no
//! label) and the request outcomes `busy-caller` and `busy`. Every label is from a closed set: no tenant,
//! user, collection, config type, key or argument ever becomes one, so the cardinality never grows
//! with tenants or their data.

use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Gauge, Histogram};

/// The methods C9 and kn-dev spec p8/12 C5 serve; any other is counted as [`OTHER`].
pub const METHODS: [&str; 8] = [
    "initialize",
    "server/discover",
    "ping",
    "tools/list",
    "tools/call",
    "resources/list",
    "resources/templates/list",
    "resources/read",
];

/// The `method` label of a method outside [`METHODS`], a notification and a refused message.
pub const OTHER: &str = "other";

/// The `method` label of `method`: itself when C9 serves it, else [`OTHER`].
pub fn method_label(method: &str) -> &'static str {
    METHODS
        .iter()
        .find(|known| **known == method)
        .copied()
        .unwrap_or(OTHER)
}

/// The `era` label values (kn-dev spec p8/12 C10): a request's era, or `unknown` for one refused
/// before its era is known.
pub const ERAS: [&str; 3] = ["2025", "2026", "unknown"];

/// The `era` label of `era`: itself when it is one of [`ERAS`], else `unknown`.
pub fn era_label(era: &str) -> &'static str {
    ERAS.iter()
        .find(|known| **known == era)
        .copied()
        .unwrap_or("unknown")
}

/// The `outcome` of an MCP request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    /// A JSON-RPC result.
    Ok,
    /// A JSON-RPC error response.
    RpcError,
    /// A notification or a response: `202`.
    Accepted,
    /// An HTTP refusal (`400`, `405`, `406`, `415`).
    Refused,
    /// Kn-dev spec p8/21 R6: the caller's bound, `429`.
    BusyCaller,
    /// Kn-dev spec p8/21 R7: the process's bound, `503`.
    Busy,
}

impl RequestOutcome {
    /// The label value.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::RpcError => "rpc_error",
            Self::Accepted => "accepted",
            Self::Refused => "refused",
            Self::BusyCaller => "busy-caller",
            Self::Busy => "busy",
        }
    }
}

/// The `outcome` of a tool call (C19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolOutcome {
    /// A `2xx` from the platform.
    Ok,
    /// A tool error kn-mcp decided: an argument outside the schema, a result too large.
    ToolError,
    /// A platform `4xx`/`5xx`, a transport failure or a deadline.
    PlatformError,
}

impl ToolOutcome {
    /// The label value.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::ToolError => "tool_error",
            Self::PlatformError => "platform_error",
        }
    }
}

/// One read of the per-request catalog (spec p5/15 C2, C13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogPart {
    /// `GET /api/collection-definitions`.
    Definitions,
    /// `GET /api/me/permissions`.
    Permissions,
    /// `GET /api/admin/config/types`.
    ConfigTypes,
    /// `GET /api/admin/config/types/components/items` (kn-dev spec p8/17 R8).
    Components,
}

impl CatalogPart {
    /// Every part.
    pub const ALL: [Self; 4] = [
        Self::Definitions,
        Self::Permissions,
        Self::ConfigTypes,
        Self::Components,
    ];

    /// The label value.
    pub fn label(self) -> &'static str {
        match self {
            Self::Definitions => "definitions",
            Self::Permissions => "permissions",
            Self::ConfigTypes => "config-types",
            Self::Components => "components",
        }
    }
}

/// One decision of the view app's relay (kn-dev spec p8/08 R17): `sent`, or the refusal's reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewRequestOutcome {
    /// Admitted and sent.
    Sent,
    /// R14.1: not a canonical path.
    Path,
    /// R14.2: no operation, or two that tie.
    UnknownOperation,
    /// R14.3: no tool of this caller's catalog serves it.
    NotInCatalog,
    /// R14.4: a `write` operation.
    WriteTier,
    /// R14.4: a `plan` operation.
    PlanTier,
    /// R14.4: an operation, path or collection of a security area.
    SecurityArea,
}

impl ViewRequestOutcome {
    /// Every outcome.
    pub const ALL: [Self; 7] = [
        Self::Sent,
        Self::Path,
        Self::UnknownOperation,
        Self::NotInCatalog,
        Self::WriteTier,
        Self::PlanTier,
        Self::SecurityArea,
    ];

    /// The label value, also a refusal's `meta.reason`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Path => "path",
            Self::UnknownOperation => "unknown-operation",
            Self::NotInCatalog => "not-in-catalog",
            Self::WriteTier => "write-tier",
            Self::PlanTier => "plan-tier",
            Self::SecurityArea => "security-area",
        }
    }
}

/// One answer of `show_view {view}` or `show_record` (kn-dev spec p8/10 R13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedViewOutcome {
    /// A saved view was shown.
    Shown,
    /// No offered view of that name for this caller.
    NotFound,
    /// The saved view or assigned page uses something the view app cannot show.
    NotShowable,
    /// `show_record` drew the default record page.
    DefaultPage,
    /// `show_record` drew an assigned record page.
    AssignedPage,
    /// `show_record` drew an agent's draft record page (kn-dev spec p8/17 R23).
    Draft,
    /// `show_record`'s draft did not check (kn-dev spec p8/17 R23).
    DraftInvalid,
}

impl SavedViewOutcome {
    /// Every outcome.
    pub const ALL: [Self; 7] = [
        Self::Shown,
        Self::NotFound,
        Self::NotShowable,
        Self::DefaultPage,
        Self::AssignedPage,
        Self::Draft,
        Self::DraftInvalid,
    ];

    /// The label value.
    pub fn label(self) -> &'static str {
        match self {
            Self::Shown => "shown",
            Self::NotFound => "not-found",
            Self::NotShowable => "not-showable",
            Self::DefaultPage => "default-page",
            Self::AssignedPage => "assigned-page",
            Self::Draft => "draft",
            Self::DraftInvalid => "draft-invalid",
        }
    }
}

/// The labels of `kn_mcp_saved_views_total`.
pub fn saved_view_labels(outcome: SavedViewOutcome) -> [KeyValue; 1] {
    [KeyValue::new("outcome", outcome.label())]
}

/// The labels of `kn_mcp_view_requests_total`.
pub fn view_request_labels(outcome: ViewRequestOutcome) -> [KeyValue; 1] {
    [KeyValue::new("outcome", outcome.label())]
}

/// The instruments.
#[derive(Clone, Debug)]
pub struct Metrics {
    requests: Counter<u64>,
    tool_calls: Counter<u64>,
    tool_duration: Histogram<f64>,
    catalog_reads: Counter<u64>,
    view_requests: Counter<u64>,
    saved_views: Counter<u64>,
    in_flight: Gauge<u64>,
}

impl Metrics {
    /// The instruments on the global meter provider.
    pub fn global() -> Self {
        let meter = opentelemetry::global::meter("kn-mcp");
        Self {
            requests: meter
                .u64_counter("kn.mcp.requests")
                .with_description("MCP requests by method and outcome (kn-dev spec p5/14 C19).")
                .build(),
            tool_calls: meter
                .u64_counter("kn.mcp.tool_calls")
                .with_description("MCP tool calls by tool and outcome (kn-dev spec p5/14 C19).")
                .build(),
            tool_duration: meter
                .f64_histogram("kn.mcp.tool_call.duration")
                .with_unit("s")
                .with_description("MCP tool call duration by tool (kn-dev spec p5/14 C19).")
                .build(),
            catalog_reads: meter
                .u64_counter("kn.mcp.catalog_reads")
                .with_description("Catalog reads by part and outcome (kn-dev spec p5/15 C2, C13).")
                .build(),
            view_requests: meter
                .u64_counter("kn.mcp.view_requests")
                .with_description(
                    "The view app's relay decisions by outcome (kn-dev spec p8/08 R17).",
                )
                .build(),
            saved_views: meter
                .u64_counter("kn.mcp.saved_views")
                .with_description(
                    "show_view {view} and show_record answers by outcome (kn-dev spec p8/10 R13).",
                )
                .build(),
            in_flight: meter
                .u64_gauge("kn.mcp.in_flight")
                .with_description(
                    "MCP requests holding a slot in this process (kn-dev spec p8/21 R12).",
                )
                .build(),
        }
    }

    /// One request of `method` (any string: it is mapped to its label) in `era` ended as
    /// `outcome`.
    pub fn request(&self, method: &str, era: &str, outcome: RequestOutcome) {
        self.requests.add(1, &request_labels(method, era, outcome));
    }

    /// One call of `tool` (a name of the catalog) ended as `outcome` after `elapsed`.
    pub fn tool_call(&self, tool: &'static str, outcome: ToolOutcome, elapsed: Duration) {
        self.tool_calls.add(1, &tool_labels(tool, outcome));
        self.tool_duration
            .record(elapsed.as_secs_f64(), &[KeyValue::new("tool", tool)]);
    }
}

impl Metrics {
    /// One read of `part` of the catalog, answered (`ok`) or not (`error`).
    pub fn catalog_read(&self, part: CatalogPart, ok: bool) {
        self.catalog_reads.add(1, &catalog_labels(part, ok));
    }

    /// One relay decision of `view_request` (kn-dev spec p8/08 R17).
    pub fn view_request(&self, outcome: ViewRequestOutcome) {
        self.view_requests.add(1, &view_request_labels(outcome));
    }

    /// The slots held in this process now (kn-dev spec p8/21 R12); no label.
    pub fn in_flight(&self, held: usize) {
        self.in_flight
            .record(u64::try_from(held).unwrap_or(u64::MAX), &[]);
    }

    /// One answer of a saved view or a record page (kn-dev spec p8/10 R13).
    pub fn saved_view(&self, outcome: SavedViewOutcome) {
        self.saved_views.add(1, &saved_view_labels(outcome));
    }
}

/// The labels of `kn_mcp_catalog_reads_total`.
pub fn catalog_labels(part: CatalogPart, ok: bool) -> [KeyValue; 2] {
    [
        KeyValue::new("part", part.label()),
        KeyValue::new("outcome", if ok { "ok" } else { "error" }),
    ]
}

/// The labels of `kn_mcp_requests_total`.
pub fn request_labels(method: &str, era: &str, outcome: RequestOutcome) -> [KeyValue; 3] {
    [
        KeyValue::new("method", method_label(method)),
        KeyValue::new("era", era_label(era)),
        KeyValue::new("outcome", outcome.label()),
    ]
}

/// The labels of `kn_mcp_tool_calls_total`.
pub fn tool_labels(tool: &'static str, outcome: ToolOutcome) -> [KeyValue; 2] {
    [
        KeyValue::new("tool", tool),
        KeyValue::new("outcome", outcome.label()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec p5/14 C19, p5/15 C13: a label value is a method of C9, a tool name, a catalog part
    /// or an outcome, never caller input; the tool names are the record and config tools.
    #[test]
    fn labels_are_bounded() {
        assert_eq!(method_label("tools/call"), "tools/call");
        assert_eq!(method_label("prompts/list"), OTHER);
        assert_eq!(method_label("acme-tenant-secret"), OTHER);
        assert_eq!(method_label("server/discover"), "server/discover");
        let keys: Vec<String> = request_labels("x", "2026", RequestOutcome::Ok)
            .iter()
            .chain(tool_labels("list_records", ToolOutcome::Ok).iter())
            .map(|kv| kv.key.to_string())
            .collect();
        assert_eq!(keys, ["method", "era", "outcome", "tool", "outcome"]);
        // Kn-dev spec p8/12 C10: the era is `2025`, `2026` or `unknown`; nothing else is a label.
        for era in ERAS {
            assert_eq!(
                request_labels("ping", era, RequestOutcome::Ok)[1]
                    .value
                    .as_str(),
                era
            );
        }
        for caller in ["2027-01-01", "acme-tenant-secret", ""] {
            assert_eq!(
                request_labels("ping", caller, RequestOutcome::Refused)[1]
                    .value
                    .as_str(),
                "unknown"
            );
        }
        for tool in crate::catalog::TOOL_NAMES {
            for outcome in [
                ToolOutcome::Ok,
                ToolOutcome::ToolError,
                ToolOutcome::PlatformError,
            ] {
                let labels = tool_labels(tool, outcome);
                assert!(crate::catalog::TOOL_NAMES.contains(&labels[0].value.as_str().as_ref()));
            }
        }
        assert_eq!(crate::catalog::TOOL_NAMES.len(), 15);
        // Spec p8/05 C13: an operation tool's label is `operation:<toolset>`, a closed list.
        for toolset in crate::operations::TOOLSET_NAMES.iter() {
            let labels = tool_labels(crate::operations::label_of(toolset), ToolOutcome::Ok);
            assert_eq!(labels[0].value.as_str(), format!("operation:{toolset}"));
        }
        assert_eq!(
            crate::operations::label_of("acme-tenant-secret"),
            "operation"
        );
        for tool in crate::catalog::CONFIG_TOOL_NAMES {
            assert!(crate::catalog::TOOL_NAMES.contains(&tool), "{tool}");
        }
        let parts: Vec<String> = CatalogPart::ALL
            .iter()
            .flat_map(|part| [catalog_labels(*part, true), catalog_labels(*part, false)])
            .map(|labels| format!("{}={}/{}", labels[0].key, labels[0].value, labels[1].value))
            .collect();
        assert_eq!(
            parts,
            [
                "part=definitions/ok",
                "part=definitions/error",
                "part=permissions/ok",
                "part=permissions/error",
                "part=config-types/ok",
                "part=config-types/error",
                "part=components/ok",
                "part=components/error",
            ]
        );
        // Spec p5/16 C19: this slice's tools label with their own names, and every module-action
        // tool with `module_action`, never its key.
        let known: Vec<&str> = crate::catalog::TOOL_NAMES
            .iter()
            .chain(crate::automation::AUTOMATION_TOOL_NAMES.iter())
            .copied()
            .chain([crate::automation::MODULE_ACTION])
            .collect();
        for tool in &known {
            let labels = tool_labels(tool, ToolOutcome::Ok);
            assert!(known.contains(&labels[0].value.as_str().as_ref()));
        }
        assert_eq!(crate::automation::MODULE_ACTION, "module_action");
        assert!(!crate::automation::MODULE_ACTION.contains('.'));
    }

    /// Kn-dev spec p8/08 R17: the relay's outcomes are a closed list, the reasons of R14 plus
    /// `sent`; no path, collection or id is a label, and the two view tools label as themselves.
    /// Kn-dev spec p8/17 R8: a component read is the part `components`, and the tool its name;
    /// no key is a label.
    #[test]
    fn component_reads_are_closed_labels() {
        let labels: Vec<String> = [true, false]
            .into_iter()
            .map(|ok| {
                catalog_labels(CatalogPart::Components, ok)
                    .iter()
                    .map(|kv| format!("{}={}", kv.key, kv.value))
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect();
        assert_eq!(
            labels,
            [
                "part=components,outcome=ok",
                "part=components,outcome=error"
            ]
        );
        let tool = tool_labels(crate::components::DESCRIBE_VIEW_COMPONENTS, ToolOutcome::Ok);
        assert_eq!(tool[0].value.as_str(), "describe_view_components");
    }

    /// Kn-dev spec p8/21 R12: the two shed outcomes join the closed `outcome` list; the request's
    /// labels stay method, era and outcome, never a tenant or a user.
    #[test]
    fn busy_outcomes_are_closed_labels() {
        let outcomes: Vec<&str> = [
            RequestOutcome::Ok,
            RequestOutcome::RpcError,
            RequestOutcome::Accepted,
            RequestOutcome::Refused,
            RequestOutcome::BusyCaller,
            RequestOutcome::Busy,
        ]
        .iter()
        .map(|outcome| outcome.label())
        .collect();
        assert_eq!(
            outcomes,
            [
                "ok",
                "rpc_error",
                "accepted",
                "refused",
                "busy-caller",
                "busy"
            ]
        );
        let labels = request_labels("tools/call", "2025", RequestOutcome::BusyCaller);
        let keys: Vec<String> = labels.iter().map(|kv| kv.key.to_string()).collect();
        assert_eq!(keys, ["method", "era", "outcome"]);
        assert_eq!(labels[2].value.as_str(), "busy-caller");
        assert_eq!(
            request_labels("tools/call", "2026", RequestOutcome::Busy)[2]
                .value
                .as_str(),
            "busy"
        );
    }

    #[test]
    fn view_request_outcomes_are_closed_labels() {
        let labels: Vec<String> = ViewRequestOutcome::ALL
            .iter()
            .map(|outcome| {
                let labels = view_request_labels(*outcome);
                assert_eq!(labels.len(), 1);
                assert_eq!(labels[0].key.as_str(), "outcome");
                labels[0].value.as_str().into_owned()
            })
            .collect();
        assert_eq!(
            labels,
            [
                "sent",
                "path",
                "unknown-operation",
                "not-in-catalog",
                "write-tier",
                "plan-tier",
                "security-area"
            ]
        );
        for tool in crate::view::VIEW_TOOL_NAMES {
            assert_eq!(tool_labels(tool, ToolOutcome::Ok)[0].value.as_str(), tool);
        }
    }

    /// Kn-dev spec p8/10 R13: the saved-view outcomes are a closed list; no name, collection or
    /// id is a label, and `show_record` labels as itself.
    #[test]
    fn saved_view_outcomes_are_closed_labels() {
        let labels: Vec<String> = SavedViewOutcome::ALL
            .iter()
            .map(|outcome| {
                let labels = saved_view_labels(*outcome);
                assert_eq!(labels.len(), 1);
                assert_eq!(labels[0].key.as_str(), "outcome");
                labels[0].value.as_str().into_owned()
            })
            .collect();
        assert_eq!(
            labels,
            [
                "shown",
                "not-found",
                "not-showable",
                "default-page",
                "assigned-page",
                "draft",
                "draft-invalid"
            ]
        );
        assert!(crate::view::VIEW_TOOL_NAMES.contains(&crate::view::SHOW_RECORD));
        assert_eq!(
            tool_labels(crate::view::SHOW_RECORD, ToolOutcome::Ok)[0]
                .value
                .as_str(),
            "show_record"
        );
    }
}
