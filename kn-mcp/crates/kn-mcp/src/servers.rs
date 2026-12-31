//! The two addresses of kn-mcp (kn-dev spec p8/41 R14–R17, R25–R28; a security path): one module,
//! one install, two MCP servers to a client.
//!
//! - **user** (`/{slug}/modules/kn-mcp`, route `mcp`, permission `KN_MCP__USE`): the person's
//!   everyday work.
//! - **admin** (`/{slug}/modules/kn-mcp/admin`, route `mcp-admin`, permission `KN_MCP__ADMIN`):
//!   the workspace's setup and security administration.
//!
//! Core sees the same delegated token from either, so kn-mcp holds this line: a tool that is not
//! on the called address is refused before any platform request, whatever the caller may do. A
//! hand-written tool's address is its row of [`ADDRESSES`]; a generated tool's is its toolset's
//! `server` (kn-protocol `schemas/agent/toolsets.json`). A tool that neither names is on none.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde_json::Value;

use crate::{automation, catalog, components, describe, open, operations, reports, view};

/// An address of the module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Address {
    /// Everyday work: route `mcp`.
    #[default]
    User,
    /// Workspace setup: route `mcp-admin`.
    Admin,
}

const BOTH: &[Address] = &[Address::User, Address::Admin];
const USER: &[Address] = &[Address::User];
const ADMIN: &[Address] = &[Address::Admin];

/// Each hand-written tool's addresses, and the two generated tools that are on both (R15).
pub const ADDRESSES: &[(&str, &[Address])] = &[
    (catalog::LIST_COLLECTIONS, BOTH),
    (catalog::DESCRIBE_COLLECTION, BOTH),
    (catalog::LIST_RECORDS, BOTH),
    (catalog::GET_RECORD, BOTH),
    (catalog::CREATE_RECORD, USER),
    (catalog::UPDATE_RECORD, USER),
    (catalog::DELETE_RECORD, USER),
    (catalog::LIST_CONFIG_TYPES, ADMIN),
    (catalog::DESCRIBE_CONFIG_TYPE, ADMIN),
    (catalog::LIST_CONFIG_ITEMS, ADMIN),
    (catalog::GET_CONFIG_ITEM, ADMIN),
    (catalog::PLAN_CONFIG, ADMIN),
    (catalog::APPLY_CONFIG, ADMIN),
    (catalog::EXPORT_CONFIG, ADMIN),
    (catalog::SEED_RECORDS, ADMIN),
    (view::SHOW_VIEW, BOTH),
    (view::SHOW_RECORD, BOTH),
    (view::VIEW_REQUEST, BOTH),
    (open::VIEW_OPEN, BOTH),
    (components::DESCRIBE_VIEW_COMPONENTS, BOTH),
    (describe::DESCRIBE_TOOL, BOTH),
    (automation::DESCRIBE_FLOW, USER),
    (automation::RUN_FLOW, USER),
    (automation::GET_FLOW_RUN, USER),
    (automation::LIST_FLOW_RUNS, USER),
    (automation::SUBMIT_FOR_APPROVAL, USER),
    (automation::LIST_APPROVALS, USER),
    (automation::SEARCH, BOTH),
    (reports::DESCRIBE_REPORT_FORMAT, USER),
    (reports::SHOW_REPORT, USER),
    ("get_me", BOTH),
    ("get_my_permissions", BOTH),
];

/// Each toolset's address, from `toolsets.json`'s `server`.
static TOOLSETS: LazyLock<BTreeMap<String, Address>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(operations::TOOLSETS)
        .ok()
        .and_then(|doc| doc.get("toolsets").and_then(Value::as_array).cloned())
        .into_iter()
        .flatten()
        .filter_map(|toolset| {
            let name = toolset.get("name")?.as_str()?.to_owned();
            let address = match toolset.get("server")?.as_str()? {
                "user" => Address::User,
                "admin" => Address::Admin,
                _ => return None,
            };
            Some((name, address))
        })
        .collect()
});

/// The addresses of packaged tool `tool`: empty for a tool no row names, and for a module's
/// action, which is not packaged ([`Address::admits`] puts every one on the user address).
pub fn addresses(tool: &str) -> &'static [Address] {
    if let Some((_, addresses)) = ADDRESSES.iter().find(|(name, _)| *name == tool) {
        return addresses;
    }
    let toolset = operations::generated(tool)
        .or_else(|| operations::draft(tool))
        .and_then(|operation| operation.toolset.as_ref())
        .and_then(|toolset| TOOLSETS.get(toolset));
    match toolset {
        Some(Address::User) => USER,
        Some(Address::Admin) => ADMIN,
        None => &[],
    }
}

impl Address {
    /// Both, the user address first.
    pub const ALL: [Self; 2] = [Self::User, Self::Admin];

    /// The route's key in the module's package.
    pub fn route(self) -> &'static str {
        match self {
            Self::User => "mcp",
            Self::Admin => "mcp-admin",
        }
    }

    /// The path below the tenant's slug.
    pub fn path(self) -> &'static str {
        match self {
            Self::User => "/modules/kn-mcp",
            Self::Admin => "/modules/kn-mcp/admin",
        }
    }

    /// `serverInfo`'s `name` (R28).
    pub fn server_name(self) -> &'static str {
        match self {
            Self::User => "kn-mcp",
            Self::Admin => "kn-mcp-admin",
        }
    }

    /// `serverInfo`'s `title` (R28).
    pub fn server_title(self) -> &'static str {
        match self {
            Self::User => "Kelta MCP",
            Self::Admin => "Kelta MCP: workspace setup",
        }
    }

    /// Its name in a package file (`toolsets.json`'s `server`, `docs/agents/index.json`'s
    /// `addresses`).
    pub fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Admin => "admin",
        }
    }

    /// The other one.
    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Self::User => Self::Admin,
            Self::Admin => Self::User,
        }
    }

    /// Whether `tool` is on this address (R16).
    pub fn admits(self, tool: &str) -> bool {
        if automation::is_action_name(tool) {
            return self == Self::User;
        }
        addresses(tool).contains(&self)
    }

    /// What a refused `tool` says when it is packaged at the other address: the same words for
    /// every caller of the workspace, so they tell nothing of what a caller may do. `None` for a
    /// name that is no packaged tool.
    pub fn elsewhere(self, tool: &str, workspace: &crate::transport::Workspace) -> Option<String> {
        let other = self.other();
        if self.admits(tool) || !addresses(tool).contains(&other) {
            return None;
        }
        Some(format!(
            "Unknown tool: {tool} is a tool of this workspace's {} server, at {}. It is a separate connection, which the person adds to their client.",
            other.server_title(),
            other.url(workspace)
        ))
    }

    /// Its URL in `workspace`, or its path below the slug when the origin is unknown.
    pub fn url(self, workspace: &crate::transport::Workspace) -> String {
        if workspace.origin.is_empty() || workspace.slug.is_empty() {
            self.path().to_owned()
        } else {
            format!("{}/{}{}", workspace.origin, workspace.slug, self.path())
        }
    }
}

#[cfg(test)]
#[path = "servers_tests.rs"]
mod tests;
