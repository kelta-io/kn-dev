//! The setup chrome's outlet (spec p2/41 → The setup chrome, R24): the router's page mounts in
//! the one `kn.outlet` of `core.chrome.setup`. A chrome that hid it would leave every setup screen
//! blank, so the outlet's rules are checked on every save, the same kind of lockout guard as
//! p2/22's. What mounts a slot conditionally is the catalog's data (a slot's `conditional`),
//! never a list of block keys here.

use serde_json::Value;

use crate::catalog::Catalog;
use crate::definition::Area;

/// The block the router's page mounts in.
pub const OUTLET: &str = "kn.outlet";

/// The view that arranges the setup chrome.
pub const CHROME_VIEW: &str = "core.chrome.setup";

/// Where one outlet sits.
#[derive(Clone, Copy, Debug, Default)]
struct Placed {
    /// It or an ancestor has a `visible` other than literal `true`.
    hidden: bool,
    /// It sits in a slot its block mounts conditionally.
    conditional: bool,
}

fn walk(nodes: &Value, around: Placed, catalog: &dyn Catalog, found: &mut Vec<Placed>) {
    for node in nodes.as_array().map(Vec::as_slice).unwrap_or_default() {
        let hidden = around.hidden || node.get("visible").is_some_and(|visible| visible != &Value::Bool(true));
        let here = Placed { hidden, ..around };
        let key = node.get("type").and_then(Value::as_str).unwrap_or_default();
        if node.get("kind").and_then(Value::as_str) == Some("component") && key == OUTLET {
            found.push(here);
        }
        let Some(slots) = node.get("slots").and_then(Value::as_object) else {
            continue;
        };
        let descriptor = catalog.component(key);
        for (name, children) in slots {
            let conditional = descriptor
                .and_then(|d| d.slots.iter().find(|slot| &slot.name == name))
                .is_some_and(|slot| slot.conditional);
            let inner = Placed {
                conditional: here.conditional || conditional,
                ..here
            };
            walk(children, inner, catalog, found);
        }
    }
}

/// What is wrong with `definition`'s outlets, or `None`: an outlet only in a view of area
/// `setup`, at most one per view, and, when `chrome` (the published `core.chrome.setup`), exactly
/// one, under no `visible` condition and in no slot a block mounts conditionally.
pub fn outlet_problem(definition: &Value, area: Area, chrome: bool, catalog: &dyn Catalog) -> Option<&'static str> {
    let mut found = Vec::new();
    walk(
        definition.get("nodes").unwrap_or(&Value::Null),
        Placed::default(),
        catalog,
        &mut found,
    );
    if !found.is_empty() && area != Area::Setup {
        return Some("kn.outlet is valid only in a view of area setup");
    }
    if found.len() > 1 {
        return Some("A view holds at most one kn.outlet");
    }
    if !chrome {
        return None;
    }
    match found.first() {
        None => Some("The setup chrome must keep exactly one kn.outlet"),
        Some(placed) if placed.hidden => Some("The setup chrome's kn.outlet may not sit under a visible condition"),
        Some(placed) if placed.conditional => {
            Some("The setup chrome's kn.outlet may not sit in a slot its block mounts conditionally")
        }
        Some(_) => None,
    }
}
