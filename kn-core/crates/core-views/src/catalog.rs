//! What the validator needs of the component catalog and of the tenant's routes.

use core_formula::ValueType;
use serde_json::Value;

/// One slot of a descriptor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Slot {
    /// The slot's name.
    pub name: String,
    /// Whether it takes a list or at most one node.
    pub multiple: bool,
    /// Whether the block mounts the slot only under a condition of its own (a tab panel, a
    /// dialog): the descriptor's `conditional` (spec p2/41 R24). Absent reads as false.
    pub conditional: bool,
    /// The keys a node in the slot may have (kn-dev spec p2/44 R3); `None` takes any `view` key.
    pub accepts: Option<Vec<String>>,
}

/// The parts of a `components` record a view node is checked against.
#[derive(Clone, Debug, PartialEq)]
pub struct Descriptor {
    /// The natural key.
    pub key: String,
    /// The component's semver.
    pub version: String,
    /// `route`, `record-action`, `view`.
    pub placements: Vec<String>,
    /// `setup` when the code is the setup bundle's.
    pub bundle: Option<String>,
    /// `surface: authoring` (kn-dev spec ops/ui-portability R6; [`crate::portability::is_authoring`]).
    pub authoring: bool,
    /// The renderers that draw it (R8; [`crate::portability::renderers_of`]).
    pub renderers: Vec<String>,
    /// The props dialect's schema.
    pub props_schema: Value,
    /// Event names.
    pub events: Vec<String>,
    /// The slots.
    pub slots: Vec<Slot>,
    /// The permission an author must hold now to place it (`authorPermission`, spec p2/41 R16).
    pub author_permission: Option<String>,
    /// The state initializer the runtime runs before any source starts (`stateInit`, kn-dev
    /// spec p2/43 R31): `date-range` or none.
    pub state_init: Option<String>,
}

impl Descriptor {
    /// Reads a `components` record's attributes, as the catalog file spells them. Used for rows
    /// and fixtures alike; a malformed row is treated as absent by the caller.
    pub fn from_record(record: &Value) -> Option<Self> {
        let list = |name: &str| record.get(name)?.as_array();
        Some(Self {
            key: record.get("key")?.as_str()?.to_owned(),
            version: record.get("version")?.as_str()?.to_owned(),
            placements: list("placements")?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            bundle: record.get("bundle").and_then(Value::as_str).map(str::to_owned),
            authoring: crate::portability::is_authoring(record.as_object()?),
            renderers: crate::portability::renderers_of(record.as_object()?),
            props_schema: record.get("propsSchema")?.clone(),
            events: list("events")?
                .iter()
                .filter_map(|event| event.get("name")?.as_str().map(str::to_owned))
                .collect(),
            slots: list("slots")?
                .iter()
                .filter_map(|slot| {
                    Some(Slot {
                        name: slot.get("name")?.as_str()?.to_owned(),
                        multiple: slot.get("multiple")?.as_bool()?,
                        conditional: slot.get("conditional").and_then(Value::as_bool).unwrap_or(false),
                        accepts: slot
                            .get("accepts")
                            .and_then(Value::as_array)
                            .map(|keys| keys.iter().filter_map(Value::as_str).map(str::to_owned).collect()),
                    })
                })
                .collect(),
            author_permission: record
                .get("authorPermission")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            state_init: record.get("stateInit").and_then(Value::as_str).map(str::to_owned),
        })
    }
}

/// One field a record block may place.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CollectionField {
    /// The field's name.
    pub name: String,
    /// Its field type's key, `DATETIME` or `LOOKUP` (kn-dev spec p8/31 R14).
    pub type_key: String,
    /// A write must supply it: required, with no default, and not maintained by the server.
    pub must_supply: bool,
    /// The collection a reference field targets.
    pub references: Option<String>,
    /// Its storage is numeric: `integer`, `float` or `decimal`, a catalog entry over one of them
    /// included (spec p2/05). `_aggregate`'s `sumOf` and `avgOf` take it (kn-dev spec p8/15 R1).
    pub numeric: bool,
    /// It admits `gt`: `_aggregate`'s `minOf` and `maxOf` take it (kn-dev spec p8/15 R1).
    pub ordered: bool,
    /// A stored value a write supplies: not a formula, rollup, auto-number or other
    /// system-maintained field (kn-dev spec p8/15 R1: an order field).
    pub stored: bool,
    /// A formula field, computed on read: `_aggregate` refuses it (kn-dev spec p8/15 R1, Q2).
    pub formula: bool,
    /// The type a `visibleWhen` formula reads it as (kn-dev spec p8/24 R2); `None` reads as text.
    pub value_type: Option<ValueType>,
    /// Encrypted (a secret included): no layout formula reads it (kn-dev spec p8/24 R4).
    pub protected: bool,
    /// It has an `applicableWhen` (kn-dev spec p8/13), so a form may save without it.
    pub conditional: bool,
}

/// A module route as a `module-route` source needs it (kn-dev spec p4/16 G1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModuleRoute {
    /// The `*` segments of its path: a source fills each from `params`, in order. `None` when
    /// the caller may not learn it, so any count passes.
    pub stars: Option<usize>,
    /// An `auth: required` `http` route that takes `GET`: the only kind a view reads.
    pub readable: bool,
}

impl ModuleRoute {
    /// The facts of a route declared with `path`, `methods`, `auth` and `kind` (spec p4/06 C1;
    /// `kind` absent is `http`).
    pub fn of<'m>(path: &str, methods: impl IntoIterator<Item = &'m str>, auth: &str, kind: Option<&str>) -> Self {
        let get = methods.into_iter().any(|method| method == "GET");
        Self {
            stars: Some(path.split('/').filter(|segment| *segment == "*").count()),
            readable: get && auth == "required" && matches!(kind, None | Some("http")),
        }
    }
}

/// A metric as a `metric` source needs it (kn-dev spec p8/09 R18).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Metric {
    /// The dimension fields it declares, which a source may group and filter by. `None` when the
    /// caller may not learn them, so any field passes.
    pub dimensions: Option<Vec<String>>,
}

/// A report of the workspace as a `kn.report` needs it (kn-dev spec p11/07 R2).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Reported {
    /// The keys of its parameters. `None` when the caller does not know them, so any passes.
    pub parameters: Option<Vec<String>>,
}

/// The tenant facts a definition refers to, read by the caller under its fences.
pub trait Catalog {
    /// The settings a page's paths are checked against (kn-dev spec p8/40 R25, R26).
    fn path_limits(&self) -> crate::PathLimits {
        crate::PathLimits::default()
    }

    /// The descriptor of `key`.
    fn component(&self, key: &str) -> Option<&Descriptor>;
    /// Whether a `ui-routes` row `name` exists.
    fn route(&self, name: &str) -> bool;
    /// Whether a registered adapter (`module`, `service` or `flow`) offers `operation`. Slice 29
    /// registers none: their owning slices install them (Q2). kn-core offers `flow.launch`
    /// (kn-dev spec p3/12 C13) and, for `module`, the tenant's direct actions (kn-dev spec p6/06
    /// C15).
    fn adapter(&self, adapter: &str, operation: &str) -> bool;
    /// Whether a flow named `name` exists, for the `flow` adapter's `flow.launch` (kn-dev spec
    /// p3/12 C13). A caller that may not learn flow names answers true.
    fn flow(&self, name: &str) -> bool;
    /// The route `route` of the module `module` the tenant serves now: an active install's, or a
    /// platform module's (kn-dev spec p4/16 G1). `None`: not served.
    fn module_route(&self, module: &str, route: &str) -> Option<ModuleRoute>;
    /// The metric `name` (kn-dev spec p8/09 R18): any `metrics` row, active or not. `None`: no such
    /// metric. A caller who may not learn metrics is answered "exists, any dimensions".
    fn metric(&self, name: &str) -> Option<Metric>;
    /// The report `name` of the workspace (kn-dev spec p11/07 R2). `None`: no such report, or it is
    /// somebody's own. A caller that does not know answers "exists, any parameters".
    fn report(&self, _name: &str) -> Option<Reported> {
        Some(Reported::default())
    }
    /// The formula type of `collection.field`, when the caller knows it.
    fn field_type(&self, collection: &str, field: &str) -> Option<ValueType>;
    /// The fields of `collection`, for the record blocks (spec p2/34 R6, R11). `None`: no such
    /// collection, or the caller did not load it ([`crate::record_collections`] names them).
    fn collection_fields(&self, collection: &str) -> Option<&[CollectionField]>;
    /// Whether `collection.field` is a derived field the user cannot edit (kn-dev spec p8/16 R20,
    /// R26): the server derives it, so no form supplies it. A caller that does not know answers
    /// false.
    fn derived_fixed(&self, _collection: &str, _field: &str) -> bool {
        false
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::Descriptor;
    use serde_json::Value;

    /// The modules pages' blocks and record actions (kn-dev spec p4/09 Annex B).
    pub(crate) const MODULE_BLOCKS: [&str; 6] = [
        "kn.module-versions",
        "kn.module-plan",
        "kn.module-header",
        "kn.module-contents",
        "kn.module-settings",
        "kn.module-resources",
    ];
    pub(crate) const MODULE_ACTIONS: [&str; 2] =
        ["core.modules.dead-letter-replay", "core.modules.dead-letter-discard"];

    pub(crate) fn seeded() -> Vec<Value> {
        let file: Value =
            serde_json::from_str(include_str!("../../../metadata/system/records/components.json")).unwrap();
        file["records"].as_array().unwrap().clone()
    }

    /// kn-dev spec p4/09 C4, C18: each modules block and action is a setup-bundle catalog entry
    /// that only an author holding `MANAGE_MODULES` may place (spec p2/41 R16), a block in a view
    /// and an action as a record action. No setup block that writes is left without a permission:
    /// every `bundle: setup` entry of the two kinds names one.
    #[test]
    fn setup_blocks_have_author_permissions() {
        let records = seeded();
        let find = |key: &str| {
            let record = records
                .iter()
                .find(|record| record["key"] == key)
                .unwrap_or_else(|| panic!("{key} is not in the seeded catalog"));
            Descriptor::from_record(record).unwrap_or_else(|| panic!("{key} is malformed"))
        };
        for key in MODULE_BLOCKS {
            let entry = find(key);
            assert_eq!(entry.bundle.as_deref(), Some("setup"), "{key}");
            assert_eq!(entry.author_permission.as_deref(), Some("MANAGE_MODULES"), "{key}");
            assert_eq!(entry.placements, ["view"], "{key}");
        }
        for key in MODULE_ACTIONS {
            let entry = find(key);
            assert_eq!(entry.bundle.as_deref(), Some("setup"), "{key}");
            assert_eq!(entry.author_permission.as_deref(), Some("MANAGE_MODULES"), "{key}");
            assert_eq!(entry.placements, ["record-action"], "{key}");
        }
    }
}
