//! The applied contract of a `(name, version)` (kn-dev spec p10/17 R19, R28): what `_columns`
//! lists, its hash for `_meta`, and the compatibility diff that decides whether a later write of
//! the same version is additive or breaking.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// One column of a view's contract (R19).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractColumn {
    /// The published name.
    pub name: String,
    /// The Postgres type as `_columns.data_type` shows it.
    pub data_type: String,
    /// The description.
    pub description: String,
    /// `none`, `pii` or `sensitive`: the field's, at apply time.
    pub classification: String,
    /// The redaction label (`none`, `null`, `mask(1,4)`, `truncate(month)`, `bucket(100)`, `hash`).
    pub redaction: String,
    /// Whether the column can be null.
    pub nullable: bool,
    /// The field it reads (or the system column).
    pub source_field: String,
}

/// One view of the contract.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractView {
    /// The view's name.
    pub name: String,
    /// The collection.
    pub collection: String,
    /// The row filter as declared.
    pub filter: Option<Value>,
    /// The columns, in order.
    pub columns: Vec<ContractColumn>,
}

/// The contract of one declaration version.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contract {
    /// The views.
    pub views: Vec<ContractView>,
}

impl Contract {
    /// The hash `_meta.contract_sha256` shows: SHA-256 over the canonical JSON of the contract.
    pub fn sha256(&self) -> String {
        let text = serde_json::to_string(self).unwrap_or_default();
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn view(&self, name: &str) -> Option<&ContractView> {
        self.views.iter().find(|v| v.name == name)
    }
}

/// What kind of change one difference is (R28, R33).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeKind {
    /// A new view (additive).
    ViewAdded,
    /// A column appended to a view (additive).
    ColumnAdded,
    /// A clearer description (additive, silent).
    DescriptionChanged,
    /// A value now null (allowed, reported: R28's tighter redaction).
    RedactionTightened,
    /// A view or column gone (breaking).
    Removed,
    /// A column moved, renamed or retyped (breaking).
    Retyped,
    /// A redaction that exposes more (breaking).
    RedactionLoosened,
    /// A different filter (breaking).
    FilterChanged,
    /// A classification that is not the same (breaking).
    ClassificationChanged,
}

impl ChangeKind {
    /// Whether the change breaks the version.
    pub fn breaking(self) -> bool {
        matches!(
            self,
            ChangeKind::Removed
                | ChangeKind::Retyped
                | ChangeKind::RedactionLoosened
                | ChangeKind::FilterChanged
                | ChangeKind::ClassificationChanged
        )
    }

    /// The `meta.changes[].kind` text.
    pub fn name(self) -> &'static str {
        match self {
            ChangeKind::ViewAdded => "viewAdded",
            ChangeKind::ColumnAdded => "columnAdded",
            ChangeKind::DescriptionChanged => "descriptionChanged",
            ChangeKind::RedactionTightened => "redactionTightened",
            ChangeKind::Removed => "removed",
            ChangeKind::Retyped => "retyped",
            ChangeKind::RedactionLoosened => "redactionLoosened",
            ChangeKind::FilterChanged => "filterChanged",
            ChangeKind::ClassificationChanged => "classificationChanged",
        }
    }
}

/// One difference between two contracts.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Change {
    /// What changed.
    pub kind: ChangeKind,
    /// The view.
    pub view: String,
    /// The column, if the change is one.
    pub column: Option<String>,
}

fn exposure(redaction: &str) -> u8 {
    // 0 withholds the value, 1 reduces it, 2 shows it.
    match redaction {
        "null" => 0,
        "none" => 2,
        _ => 1,
    }
}

/// Every difference of `new` from `old` (R28): additive ones (a view, a column at the end, a
/// clearer description), the tighter redaction that is allowed but reported, and the breaking ones.
pub fn diff(old: &Contract, new: &Contract) -> Vec<Change> {
    let mut changes = Vec::new();
    for view in &old.views {
        let Some(next) = new.view(&view.name) else {
            changes.push(Change {
                kind: ChangeKind::Removed,
                view: view.name.clone(),
                column: None,
            });
            continue;
        };
        if view.filter != next.filter || view.collection != next.collection {
            changes.push(Change {
                kind: ChangeKind::FilterChanged,
                view: view.name.clone(),
                column: None,
            });
        }
        for (index, column) in view.columns.iter().enumerate() {
            let Some(after) = next.columns.get(index) else {
                changes.push(Change {
                    kind: ChangeKind::Removed,
                    view: view.name.clone(),
                    column: Some(column.name.clone()),
                });
                continue;
            };
            let at = |kind| Change {
                kind,
                view: view.name.clone(),
                column: Some(column.name.clone()),
            };
            if after.name != column.name
                || after.data_type != column.data_type
                || after.source_field != column.source_field
            {
                changes.push(at(ChangeKind::Retyped));
                continue;
            }
            if after.classification != column.classification {
                changes.push(at(ChangeKind::ClassificationChanged));
            }
            match exposure(&after.redaction).cmp(&exposure(&column.redaction)) {
                std::cmp::Ordering::Greater => changes.push(at(ChangeKind::RedactionLoosened)),
                std::cmp::Ordering::Less => changes.push(at(ChangeKind::RedactionTightened)),
                std::cmp::Ordering::Equal if after.redaction != column.redaction => {
                    changes.push(at(ChangeKind::RedactionLoosened));
                }
                std::cmp::Ordering::Equal => {}
            }
            if after.description != column.description {
                changes.push(at(ChangeKind::DescriptionChanged));
            }
        }
        for column in next.columns.iter().skip(view.columns.len()) {
            changes.push(Change {
                kind: ChangeKind::ColumnAdded,
                view: view.name.clone(),
                column: Some(column.name.clone()),
            });
        }
    }
    for view in &new.views {
        if old.view(&view.name).is_none() {
            changes.push(Change {
                kind: ChangeKind::ViewAdded,
                view: view.name.clone(),
                column: None,
            });
        }
    }
    changes.sort();
    changes
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn column(name: &str, redaction: &str) -> ContractColumn {
        ContractColumn {
            name: name.into(),
            data_type: "text".into(),
            description: "d".into(),
            classification: "none".into(),
            redaction: redaction.into(),
            nullable: true,
            source_field: name.into(),
        }
    }

    fn contract(columns: Vec<ContractColumn>) -> Contract {
        Contract {
            views: vec![ContractView {
                name: "orders".into(),
                collection: "order".into(),
                filter: None,
                columns,
            }],
        }
    }

    /// Spec p10/17 R28: append-only; a tighter redaction is allowed but reported.
    #[test]
    fn append_only() {
        let old = contract(vec![column("a", "none"), column("b", "none")]);
        let mut grown = old.clone();
        grown.views[0].columns.push(column("c", "none"));
        grown.views[0].columns[0].description = "a clearer one".into();
        let changes = diff(&old, &grown);
        assert!(changes.iter().all(|c| !c.kind.breaking()), "{changes:?}");
        assert_eq!(changes.len(), 2);
        let mut more = grown.clone();
        more.views.push(ContractView {
            name: "lines".into(),
            collection: "line".into(),
            filter: None,
            columns: vec![column("x", "none")],
        });
        assert!(diff(&old, &more).iter().any(|c| c.kind == ChangeKind::ViewAdded));
        for broken in [
            contract(vec![column("a", "none")]),
            contract(vec![column("b", "none"), column("a", "none")]),
            contract(vec![
                column("a", "none"),
                ContractColumn {
                    data_type: "bigint".into(),
                    ..column("b", "none")
                },
            ]),
            contract(vec![column("a", "hash"), column("b", "none")]).clone(),
        ] {
            let found = diff(&old, &broken);
            assert!(
                found.iter().any(|c| c.kind.breaking())
                    || found.iter().any(|c| c.kind == ChangeKind::RedactionTightened),
                "{found:?}"
            );
        }
        let mut filtered = old.clone();
        filtered.views[0].filter = Some(serde_json::json!({"x": 1}));
        assert!(
            diff(&old, &filtered)
                .iter()
                .any(|c| c.kind == ChangeKind::FilterChanged)
        );
        assert_eq!(old.sha256(), old.clone().sha256());
        assert_ne!(old.sha256(), grown.sha256());
    }

    /// Spec p10/17 R28: nulling a value is allowed within a version and reported; exposing more is
    /// breaking.
    #[test]
    fn tighter_redaction_is_a_change() {
        let old = contract(vec![column("a", "none")]);
        let tighter = contract(vec![column("a", "null")]);
        let found = diff(&old, &tighter);
        assert_eq!(
            found.iter().map(|c| c.kind).collect::<Vec<_>>(),
            [ChangeKind::RedactionTightened]
        );
        assert!(!found[0].kind.breaking());
        let looser = diff(&tighter, &old);
        assert_eq!(
            looser.iter().map(|c| c.kind).collect::<Vec<_>>(),
            [ChangeKind::RedactionLoosened]
        );
        assert!(looser[0].kind.breaking());
        // hash to mask is a different reduction, not a tightening: breaking.
        let hashed = contract(vec![column("a", "hash")]);
        let masked = contract(vec![column("a", "mask(1,1)")]);
        assert!(diff(&hashed, &masked).iter().any(|c| c.kind.breaking()));
    }
}
