//! kn-mcp's instruments (kn-dev spec p5/14 C19, p5/15 C13): `kn_mcp_requests_total{method,
//! outcome}`, `kn_mcp_tool_calls_total{tool, outcome}`, `kn_mcp_tool_call_duration_seconds{tool}`
//! and `kn_mcp_catalog_reads_total{part, outcome}`. Every label is from a closed set: no tenant,
//! user, collection, config type, key or argument ever becomes one, so the cardinality never grows
//! with tenants or their data.

use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};

/// The methods C9 serves; any other is counted as [`OTHER`].
pub const METHODS: [&str; 7] = [
    "initialize",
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
}

impl RequestOutcome {
    /// The label value.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::RpcError => "rpc_error",
            Self::Accepted => "accepted",
            Self::Refused => "refused",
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
}

impl CatalogPart {
    /// Every part.
    pub const ALL: [Self; 3] = [Self::Definitions, Self::Permissions, Self::ConfigTypes];

    /// The label value.
    pub fn label(self) -> &'static str {
        match self {
            Self::Definitions => "definitions",
            Self::Permissions => "permissions",
            Self::ConfigTypes => "config-types",
        }
    }
}

/// The instruments.
#[derive(Clone, Debug)]
pub struct Metrics {
    requests: Counter<u64>,
    tool_calls: Counter<u64>,
    tool_duration: Histogram<f64>,
    catalog_reads: Counter<u64>,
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
        }
    }

    /// One request of `method` (any string: it is mapped to its label) ended as `outcome`.
    pub fn request(&self, method: &str, outcome: RequestOutcome) {
        self.requests.add(1, &request_labels(method, outcome));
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
}

/// The labels of `kn_mcp_catalog_reads_total`.
pub fn catalog_labels(part: CatalogPart, ok: bool) -> [KeyValue; 2] {
    [
        KeyValue::new("part", part.label()),
        KeyValue::new("outcome", if ok { "ok" } else { "error" }),
    ]
}

/// The labels of `kn_mcp_requests_total`.
pub fn request_labels(method: &str, outcome: RequestOutcome) -> [KeyValue; 2] {
    [
        KeyValue::new("method", method_label(method)),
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
        let keys: Vec<String> = request_labels("x", RequestOutcome::Ok)
            .iter()
            .chain(tool_labels("list_records", ToolOutcome::Ok).iter())
            .map(|kv| kv.key.to_string())
            .collect();
        assert_eq!(keys, ["method", "outcome", "tool", "outcome"]);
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
}
