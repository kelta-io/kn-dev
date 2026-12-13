//! A collection's place in the org tree (kn-dev spec p9/03 R13, R14, R31): which records a
//! binding reaches, and where a unique key holds.

/// The `orgNode` relationship every record of a user collection serves (R16): a LOOKUP to
/// `org-nodes` on the system column `org_node_id`, declared by the registry beside the audit
/// fields. A field of a user collection never takes this name, nor [`RESERVED_NAMES`]'s others.
pub const ORG_NODE_FIELD: &str = "orgNode";

/// The column of [`ORG_NODE_FIELD`] (R15).
pub const ORG_NODE_COLUMN: &str = "org_node_id";

/// The collection [`ORG_NODE_FIELD`] references.
pub const ORG_NODES: &str = "org-nodes";

/// The field names a user collection's field may not take (R16: `400 reserved`).
pub const RESERVED_NAMES: [&str; 3] = [ORG_NODE_FIELD, ORG_NODE_COLUMN, "orgNodeId"];

/// The [`ORG_NODE_FIELD`] declaration.
pub fn org_node_field() -> crate::spec::FieldSpec {
    crate::spec::FieldSpec {
        description: Some("The org node the record sits at.".to_owned()),
        column: Some(ORG_NODE_COLUMN.to_owned()),
        reference: Some(crate::spec::ReferenceSpec {
            relationship_name: Some("Org Node".to_owned()),
            ..crate::spec::ReferenceSpec::to_collection(ORG_NODES)
        }),
        ..crate::spec::FieldSpec::new(ORG_NODE_FIELD, "LOOKUP")
    }
}

/// `collections.treeScope` (R13).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TreeScope {
    /// Rows belong to nodes: a binding reads its reach (the default of a user collection).
    #[default]
    Node,
    /// Shared reference data: every binding reads it, a root binding writes it, every row sits at
    /// the root.
    Tenant,
    /// A system collection: only a root binding reaches it through the API.
    Root,
}

impl TreeScope {
    /// Every value, in the contract's order.
    pub const ALL: [TreeScope; 3] = [TreeScope::Node, TreeScope::Tenant, TreeScope::Root];

    /// The stored and served value.
    pub fn as_str(self) -> &'static str {
        match self {
            TreeScope::Node => "node",
            TreeScope::Tenant => "tenant",
            TreeScope::Root => "root",
        }
    }

    /// The value `text` names, if any.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == text)
    }
}

/// `collections.treeReads` (R14): only a `node` collection has one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TreeReads {
    /// A binding reads its node and the nodes below it.
    #[default]
    Down,
    /// Also its ancestors' rows, read-only.
    DownAndUp,
}

impl TreeReads {
    /// Every value.
    pub const ALL: [TreeReads; 2] = [TreeReads::Down, TreeReads::DownAndUp];

    /// The stored and served value.
    pub fn as_str(self) -> &'static str {
        match self {
            TreeReads::Down => "down",
            TreeReads::DownAndUp => "down-and-up",
        }
    }

    /// The value `text` names, if any.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == text)
    }
}

/// A collection's tree settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Tree {
    /// `treeScope`.
    pub scope: TreeScope,
    /// `treeReads`; [`TreeReads::Down`] on a `tenant` or `root` collection, where it is served as
    /// `null`.
    pub reads: TreeReads,
}

impl Tree {
    /// A system collection's.
    pub const ROOT: Tree = Tree {
        scope: TreeScope::Root,
        reads: TreeReads::Down,
    };

    /// The settings the stored pair names; an unknown scope is `node` (the column has a check),
    /// and `treeReads` counts only on a `node` collection.
    pub fn stored(scope: Option<&str>, reads: Option<&str>) -> Self {
        let scope = scope.and_then(TreeScope::parse).unwrap_or_default();
        let reads = match scope {
            TreeScope::Node => reads.and_then(TreeReads::parse).unwrap_or_default(),
            _ => TreeReads::Down,
        };
        Tree { scope, reads }
    }

    /// Whether descendants also read an ancestor's rows.
    pub fn up(self) -> bool {
        self.scope == TreeScope::Node && self.reads == TreeReads::DownAndUp
    }

    /// The served `treeReads`: `null` off `node`.
    pub fn served_reads(self) -> Option<&'static str> {
        (self.scope == TreeScope::Node).then(|| self.reads.as_str())
    }
}

/// Where a unique key holds (R31, §5 Q1: per node by default).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UniqueScope {
    /// One value per node.
    #[default]
    Node,
    /// One value in the tenant: a duplicate out of the writer's reach is still refused, so the
    /// key tells every writer that the value exists somewhere.
    Tenant,
}

impl UniqueScope {
    /// The stored and served value.
    pub fn as_str(self) -> &'static str {
        match self {
            UniqueScope::Node => "node",
            UniqueScope::Tenant => "tenant",
        }
    }

    /// The value `text` names, if any.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "node" => Some(UniqueScope::Node),
            "tenant" => Some(UniqueScope::Tenant),
            _ => None,
        }
    }
}

/// One item of a collection's `uniqueConstraints` (spec p2/05; kn-dev spec p9/03 R31).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct UniqueItem {
    /// Its field names, in index column order.
    pub fields: Vec<String>,
    /// Where it holds; absent is `node`.
    pub scope: UniqueScope,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_reads_count_only_on_node() {
        assert_eq!(Tree::stored(None, None), Tree::default());
        assert!(Tree::stored(Some("node"), Some("down-and-up")).up());
        let tenant = Tree::stored(Some("tenant"), Some("down-and-up"));
        assert!(!tenant.up());
        assert_eq!(tenant.served_reads(), None);
        assert_eq!(Tree::ROOT.served_reads(), None);
    }
}
