//! What a caller bound below the tenant's root may see (kn-dev spec p9/06 R54, R67; a security
//! path).
//!
//! A route call's `caller.nid` names the node the request is bound to (R43): a node other than the
//! tenant's id is below the root. Below the root, `tools/list` leaves out each tool whose core
//! operations are not all `reach` or `self` in kn-protocol's `generated/tree-operations.json`
//! (embedded through the link `crates/kn-mcp/agent`, `monorepo/symlinks.txt`), so a
//! `subtree-admin` operation's tool is left out too (R67), and each tool that needs the catalog
//! read (`listCollectionDefinitions`) while that read is refused. A `tools/call` of a left-out
//! tool is the unknown-tool error. The list is a convenience, not the check: every call still goes
//! through the caller-bound delegated token, and core enforces the reach (C11).
//!
//! A tool whose operations kn-mcp cannot name is left out below the root (fail closed).

use std::collections::HashMap;
use std::sync::LazyLock;

use kn_routes::tree::{Scope, TreeTable};
use uuid::Uuid;

/// kn-protocol `generated/tree-operations.json`.
pub const TREE_OPERATIONS: &str = include_str!("../agent/tree-operations.json");

/// The catalog's definitions read: refused below the root while its operation is `root-only`.
pub const CATALOG_READ: &str = "listCollectionDefinitions";

/// The operation a draft tool calls (spec p8/06 R17).
pub const CREATE_OPERATION_PLAN: &str = "createOperationPlan";

/// Every operation's scope, by `operationId`; empty when the table does not parse (then nothing
/// is admitted below the root).
static SCOPES: LazyLock<HashMap<String, Scope>> = LazyLock::new(|| {
    TreeTable::parse(TREE_OPERATIONS)
        .map(|table| {
            table
                .entries()
                .map(|entry| (entry.operation_id.clone(), entry.tree.scope))
                .collect()
        })
        .unwrap_or_default()
});

/// The scope of `operation_id`, from the embedded table.
pub fn scope_of(operation_id: &str) -> Option<Scope> {
    SCOPES.get(operation_id).copied()
}

/// Whether the embedded table parsed.
pub fn table_loads() -> bool {
    TreeTable::parse(TREE_OPERATIONS).is_ok()
}

/// Where a call's caller is bound: at the root, or below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reach {
    below_root: bool,
}

impl Reach {
    /// The root: every tool the catalog gives.
    pub const ROOT: Self = Self { below_root: false };
    /// Below the root.
    pub const BELOW_ROOT: Self = Self { below_root: true };

    /// The reach of a call of `tenant` whose caller is bound to `node` (the claim's `caller.nid`):
    /// below the root when `node` is not the tenant's id. A call without a node is at the root
    /// (a caller core signs no binding for).
    pub fn of(tenant: Option<Uuid>, node: Option<Uuid>) -> Self {
        Self {
            below_root: node.is_some_and(|node| Some(node) != tenant),
        }
    }

    /// Whether the caller is bound below the root.
    pub fn is_below_root(self) -> bool {
        self.below_root
    }

    /// Whether the catalog read is refused to this caller.
    pub fn catalog_refused(self) -> bool {
        catalog_refused_with(self.below_root, &scope_of)
    }

    /// Whether `tool` is listed and callable for this caller.
    pub fn admits_tool(self, tool: &str) -> bool {
        admits_tool_with(self.below_root, tool, &scope_of)
    }
}

/// Whether `scope` opens an operation to a kn-mcp caller below the root: `reach` or `self` only,
/// never `subtree-admin` (R67).
pub fn opens(scope: Scope) -> bool {
    matches!(scope, Scope::Reach | Scope::Own)
}

/// [`Reach::catalog_refused`] with `scope_of` for the table.
pub fn catalog_refused_with(below_root: bool, scope_of: &dyn Fn(&str) -> Option<Scope>) -> bool {
    below_root && !scope_of(CATALOG_READ).is_some_and(opens)
}

/// [`Reach::admits_tool`] with `scope_of` for the table.
pub fn admits_tool_with(
    below_root: bool,
    tool: &str,
    scope_of: &dyn Fn(&str) -> Option<Scope>,
) -> bool {
    if !below_root {
        return true;
    }
    if needs_catalog(tool) && catalog_refused_with(below_root, scope_of) {
        return false;
    }
    operations_of(tool).is_some_and(|operations| {
        operations
            .iter()
            .all(|operation| scope_of(operation).is_some_and(opens))
    })
}

/// Whether `tool` is built from the record catalog: the record and config tools, the view tools
/// and `describe_view_components`.
pub fn needs_catalog(tool: &str) -> bool {
    crate::catalog::TOOL_NAMES.contains(&tool)
        || crate::view::VIEW_TOOL_NAMES.contains(&tool)
        || tool == crate::components::DESCRIBE_VIEW_COMPONENTS
}

/// The core operations `tool` calls, `None` when kn-mcp cannot name them.
pub fn operations_of(tool: &str) -> Option<Vec<String>> {
    let owned = |operations: &[&str]| {
        operations
            .iter()
            .map(|o| (*o).to_owned())
            .collect::<Vec<_>>()
    };
    if let Some((_, operations)) = crate::operations::CLAIMS
        .iter()
        .find(|(name, _)| *name == tool)
    {
        return Some(owned(operations));
    }
    if crate::automation::is_action_name(tool) {
        return crate::operations::CLAIMS
            .iter()
            .find(|(name, _)| *name == crate::automation::MODULE_ACTION)
            .map(|(_, operations)| owned(operations));
    }
    if tool == crate::catalog::SEED_RECORDS {
        return Some(owned(&["createRecord"]));
    }
    if tool == crate::view::VIEW_REQUEST || tool == crate::open::VIEW_OPEN {
        return Some(owned(&[CATALOG_READ]));
    }
    // Kn-dev spec p11/01 R47: it describes that operation's definition and calls nothing.
    if tool == crate::reports::DESCRIBE_REPORT_FORMAT {
        return Some(owned(&[crate::reports::PREVIEW]));
    }
    if let Some(operation) = crate::operations::generated(tool) {
        return Some(vec![operation.operation_id.clone()]);
    }
    if let Some(operation) = crate::operations::draft(tool) {
        return Some(vec![
            CREATE_OPERATION_PLAN.to_owned(),
            operation.operation_id.clone(),
        ]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open::VIEW_OPEN;
    use crate::view::VIEW_REQUEST;

    /// Kn-dev spec p8/37 R16: below the root `view_open` is left out and let in as
    /// `view_request` is.
    #[test]
    fn view_open_is_admitted_as_view_request() {
        assert!(needs_catalog(VIEW_OPEN));
        assert_eq!(operations_of(VIEW_OPEN), operations_of(VIEW_REQUEST));
        assert!(operations_of(VIEW_OPEN).is_some());
        for scope in [None, scope_of("getMyPermissions"), scope_of(CATALOG_READ)] {
            for below_root in [false, true] {
                let admits = |tool| admits_tool_with(below_root, tool, &|_| scope);
                assert_eq!(admits(VIEW_OPEN), admits(VIEW_REQUEST));
            }
        }
        assert!(!admits_tool_with(true, VIEW_OPEN, &|_| None));
    }
}
