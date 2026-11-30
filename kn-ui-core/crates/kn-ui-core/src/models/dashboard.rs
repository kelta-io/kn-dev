//! `kn.dashboard` and `kn.dashboard-tile` (kn-dev spec p2/45 R41–R44, p2/46 R48): the dashboard
//! reads nothing; it only places its tiles. `dashboard_layout` flows the tiles in slot order, left
//! to right, each at the first free place at or after the previous tile's (CSS grid's sparse
//! auto-placement, never dense), so reading order is visual order. The model gives the placements
//! for every size class and the renderer picks by its own container's class (p2/44 R2): compact
//! has 2 tracks, a `kn.stat` tile taking one and any other tile both; medium has 2 tracks, spans
//! halved and rounded up; expanded has the dashboard's `columns`. Vectors:
//! kn-protocol `ui/conformance/dashboard/layout.json`.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env, Resolved};
use crate::json::{object, str_of};

pub(crate) const KEY: &str = "kn.dashboard";
pub(crate) const TILE_KEY: &str = "kn.dashboard-tile";
const SIZE_CLASSES: [&str; 3] = ["compact", "medium", "expanded"];
const MAX_ROWS: u64 = 4;

/// One tile as the layout sees it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Tile {
    pub(crate) key: String,
    pub(crate) span: u64,
    pub(crate) rows: u64,
    /// Its child is a `kn.stat` (two share a compact row).
    pub(crate) stat: bool,
}

/// Where one tile goes: 1-based `column` and `row`, its `span` and `rows` in this size class.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Placement {
    pub(crate) key: String,
    pub(crate) column: u64,
    pub(crate) row: u64,
    pub(crate) span: u64,
    pub(crate) rows: u64,
}

/// The grid's tracks in a size class.
pub(crate) fn tracks(columns: u64, size_class: &str) -> u64 {
    match size_class {
        "compact" | "medium" => 2,
        _ => columns.max(1),
    }
}

fn span_in(tile: &Tile, columns: u64, size_class: &str) -> u64 {
    let span = tile.span.max(1);
    match size_class {
        "compact" => {
            if tile.stat {
                1
            } else {
                2
            }
        }
        "medium" => span.div_ceil(2).min(2),
        _ => span.min(columns.max(1)),
    }
}

/// `dashboardLayout(tiles, columns, sizeClass)`: the placements in slot order.
pub(crate) fn dashboard_layout(tiles: &[Tile], columns: u64, size_class: &str) -> Vec<Placement> {
    let width = tracks(columns, size_class);
    // Occupied cells, by row (0-based) then column.
    let mut taken: Vec<Vec<bool>> = Vec::new();
    let (mut row, mut column) = (0_u64, 0_u64);
    let mut out = Vec::with_capacity(tiles.len());
    for tile in tiles {
        let span = span_in(tile, columns, size_class);
        let rows = tile.rows.clamp(1, MAX_ROWS);
        // The first place at or after the cursor where `span × rows` cells are free.
        loop {
            if column + span > width {
                row += 1;
                column = 0;
                continue;
            }
            let free = (row..row + rows).all(|r| {
                (column..column + span).all(|c| {
                    taken
                        .get(usize::try_from(r).unwrap_or(usize::MAX))
                        .and_then(|cells| cells.get(usize::try_from(c).unwrap_or(usize::MAX)))
                        != Some(&true)
                })
            });
            if free {
                break;
            }
            column += 1;
        }
        for r in row..row + rows {
            let r = usize::try_from(r).unwrap_or(0);
            while taken.len() <= r {
                taken.push(vec![false; usize::try_from(width).unwrap_or(0)]);
            }
            for c in column..column + span {
                if let Some(cell) = taken[r].get_mut(usize::try_from(c).unwrap_or(usize::MAX)) {
                    *cell = true;
                }
            }
        }
        out.push(Placement {
            key: tile.key.clone(),
            column: column + 1,
            row: row + 1,
            span,
            rows,
        });
        column += span;
    }
    out
}

fn placement_json(placement: &Placement) -> Value {
    object([
        ("key", Value::from(placement.key.as_str())),
        ("column", Value::from(placement.column)),
        ("row", Value::from(placement.row)),
        ("span", Value::from(placement.span)),
        ("rows", Value::from(placement.rows)),
    ])
}

/// The tiles of a dashboard node that show (their `visible` rule true), in slot order.
fn tiles_of(controller: &Controller, env: &Env<'_>, node: &Value, columns: u64) -> Vec<Tile> {
    node["slots"]["tiles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|tile| str_of(tile, "type") == Some(TILE_KEY))
        .filter(|tile| {
            matches!(
                controller.visibility(tile, env),
                Resolved::Value(Value::Bool(true))
            )
        })
        .map(|tile| Tile {
            key: str_of(tile, "id").unwrap_or_default().to_owned(),
            span: tile["props"]["span"]
                .as_u64()
                .unwrap_or(1)
                .clamp(1, columns.max(1)),
            rows: tile["props"]["rows"].as_u64().unwrap_or(1),
            stat: tile["slots"]["child"]
                .as_array()
                .and_then(|child| child.first())
                .and_then(|child| str_of(child, "type"))
                == Some("kn.stat"),
        })
        .collect()
}

/// `kn.dashboard`'s model: the tracks and the placements of every size class.
pub(crate) fn model(
    controller: &Controller,
    env: &Env<'_>,
    node: &Value,
    props: &Map<String, Value>,
) -> Value {
    let columns = props
        .get("columns")
        .and_then(Value::as_u64)
        .filter(|n| matches!(n, 3 | 4 | 6))
        .unwrap_or(4);
    let tiles = tiles_of(controller, env, node, columns);
    let mut tracks_of = Map::new();
    let mut placements = Map::new();
    for size_class in SIZE_CLASSES {
        tracks_of.insert(
            size_class.to_owned(),
            Value::from(tracks(columns, size_class)),
        );
        placements.insert(
            size_class.to_owned(),
            Value::Array(
                dashboard_layout(&tiles, columns, size_class)
                    .iter()
                    .map(placement_json)
                    .collect(),
            ),
        );
    }
    object([
        ("columns", Value::Object(tracks_of)),
        ("placements", Value::Object(placements)),
    ])
}

/// `kn.dashboard-tile`'s model: its heading, its own `title` or its child's (a chart's `title`,
/// a stat's `label`).
pub(crate) fn tile_model(
    controller: &Controller,
    env: &Env<'_>,
    node: &Value,
    props: &Map<String, Value>,
) -> Value {
    let own = props
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let title = own.or_else(|| {
        let child = node["slots"]["child"].as_array()?.first()?;
        ["title", "label"].iter().find_map(|name| {
            match controller.resolve(child["props"].get(*name)?, env) {
                Resolved::Value(Value::String(text)) => Some(text),
                _ => None,
            }
        })
    });
    object([("title", title.map_or(Value::Null, Value::from))])
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn tile_of(value: &Value) -> Tile {
        Tile {
            key: value["key"].as_str().unwrap_or_default().to_owned(),
            span: value["span"].as_u64().unwrap_or(1),
            rows: value["rows"].as_u64().unwrap_or(1),
            stat: value["stat"] == json!(true),
        }
    }

    #[test]
    fn layout_vectors() {
        let cases = crate::models::tests::vectors("dashboard/layout.json");
        assert!(cases.len() >= 6);
        for case in cases {
            let tiles: Vec<Tile> = case["tiles"]
                .as_array()
                .into_iter()
                .flatten()
                .map(tile_of)
                .collect();
            let got: Vec<Value> = dashboard_layout(
                &tiles,
                case["columns"].as_u64().unwrap_or(4),
                case["sizeClass"].as_str().unwrap_or_default(),
            )
            .iter()
            .map(placement_json)
            .collect();
            assert_eq!(Value::Array(got), case["expected"], "{}", case["name"]);
        }
    }

    #[test]
    fn reading_order_is_slot_order() {
        let tiles: Vec<Tile> = (0..12)
            .map(|n| Tile {
                key: format!("t{n}"),
                span: 1 + n % 3,
                rows: 1 + n % 2,
                stat: n % 4 == 0,
            })
            .collect();
        for size_class in SIZE_CLASSES {
            let placed = dashboard_layout(&tiles, 6, size_class);
            let order: Vec<(u64, u64)> = placed.iter().map(|p| (p.row, p.column)).collect();
            let mut sorted = order.clone();
            sorted.sort_unstable();
            assert_eq!(order, sorted, "{size_class}");
        }
    }
}
