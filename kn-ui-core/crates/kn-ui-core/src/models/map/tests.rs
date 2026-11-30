//! `kn.map`'s math on kn-protocol `ui/conformance/map/*.json` (kn-dev spec p2/45 R25). Each case
//! names its `kind` (`fit`, `tiles`, `layout`, `screen`, `pan`, `zoom`) and its `expected`.
//! `KN_WRITE_MAP_VECTORS=1` records `expected` from this implementation; read the diff after.

use serde_json::{Value, json};

use super::*;

const FILES: [&str; 4] = [
    "fit.json",
    "tiles.json",
    "clusters.json",
    "antimeridian.json",
];

fn view_of_case(case: &Value) -> View {
    let view = &case["view"];
    View {
        latitude: view["latitude"].as_f64().unwrap_or(0.0),
        longitude: view["longitude"].as_f64().unwrap_or(0.0),
        zoom: u32::try_from(view["zoom"].as_u64().unwrap_or(1)).unwrap_or(1),
        width: view["width"].as_f64().unwrap_or(256.0),
        height: view["height"].as_f64().unwrap_or(256.0),
    }
}

fn view_json(view: &View) -> Value {
    json!({"latitude": number(view.latitude, 6), "longitude": number(view.longitude, 6), "zoom": view.zoom})
}

fn points_of_case(case: &Value) -> Vec<Point> {
    case["points"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, point)| Point {
            key: point["key"]
                .as_str()
                .map_or_else(|| format!("p{index}"), str::to_owned),
            label: String::new(),
            latitude: point["latitude"].as_f64().unwrap_or(0.0),
            longitude: point["longitude"].as_f64().unwrap_or(0.0),
        })
        .collect()
}

fn actual(case: &Value) -> Value {
    match case["kind"].as_str().unwrap_or_default() {
        "fit" => {
            let places: Vec<(f64, f64)> = points_of_case(case)
                .iter()
                .map(|point| (point.latitude, point.longitude))
                .collect();
            let single = u32::try_from(case["singleZoom"].as_u64().unwrap_or(14)).unwrap_or(14);
            let max = u32::try_from(case["maxZoom"].as_u64().unwrap_or(19)).unwrap_or(19);
            let (latitude, longitude, zoom) = fit_bounds(
                &places,
                case["width"].as_f64().unwrap_or(256.0),
                case["height"].as_f64().unwrap_or(256.0),
                single,
                max,
            );
            json!({"latitude": number(latitude, 6), "longitude": number(longitude, 6), "zoom": zoom})
        }
        "tiles" => Value::Array(
            tiles_for(&view_of_case(case))
                .iter()
                .map(|tile| {
                    json!({"z": tile.z, "x": tile.x, "y": tile.y, "left": js_value(tile.left), "top": js_value(tile.top)})
                })
                .collect(),
        ),
        "layout" => {
            let points = points_of_case(case);
            let (markers, clusters) = layout(&view_of_case(case), &points);
            json!({
                "markers": markers.iter().map(|(index, left, top)| json!({"key": points[*index].key, "left": js_value(*left), "top": js_value(*top)})).collect::<Vec<_>>(),
                "clusters": clusters.iter().map(|cluster| json!({
                    "id": cluster.id, "count": cluster.members.len(), "left": js_value(cluster.left), "top": js_value(cluster.top),
                    "keys": cluster.members.iter().map(|index| points[*index].key.clone()).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })
        }
        "screen" => {
            let view = view_of_case(case);
            Value::Array(
                points_of_case(case)
                    .iter()
                    .map(|point| {
                        let (left, top) = screen(&view, point.latitude, point.longitude);
                        json!({"key": point.key, "left": number(left, 2), "top": number(top, 2)})
                    })
                    .collect(),
            )
        }
        "pan" => {
            let moved = pan(
                &view_of_case(case),
                case["dx"].as_f64().unwrap_or(0.0),
                case["dy"].as_f64().unwrap_or(0.0),
            );
            view_json(&moved)
        }
        "zoom" => {
            let at = case["x"].as_f64().zip(case["y"].as_f64());
            let max = u32::try_from(case["maxZoom"].as_u64().unwrap_or(19)).unwrap_or(19);
            view_json(&zoom_by(
                &view_of_case(case),
                case["by"].as_i64().unwrap_or(0),
                at,
                max,
            ))
        }
        other => panic!("unknown kind {other}"),
    }
}

#[test]
fn map_vectors() {
    let record = std::env::var("KN_WRITE_MAP_VECTORS").as_deref() == Ok("1");
    for name in FILES {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/map/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        if record {
            let mut file: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).expect("vectors"))
                    .expect("JSON");
            for case in file["cases"].as_array_mut().expect("cases") {
                case["expected"] = actual(case);
            }
            let text = serde_json::to_string_pretty(&file).expect("JSON") + "\n";
            std::fs::write(&path, text).expect("written");
            continue;
        }
        let cases = crate::models::tests::vectors(&format!("map/{name}"));
        assert!(!cases.is_empty(), "{name}");
        for case in cases {
            assert_eq!(actual(&case), case["expected"], "{name}: {}", case["name"]);
        }
    }
}

#[test]
fn the_world_projects_to_its_square() {
    assert_eq!(world(0.0, 0.0), (0.5, 0.5));
    let (x, y) = world(MAX_LATITUDE, -180.0);
    assert_eq!(x, 0.0);
    assert!(y.abs() < 1e-9);
    let (latitude, longitude) = unworld(0.25, 0.5);
    assert!((latitude).abs() < 1e-9);
    assert!((longitude + 90.0).abs() < 1e-9);
}

#[test]
fn a_view_loads_at_most_sixty_four_tiles() {
    let view = View {
        latitude: 0.0,
        longitude: 0.0,
        zoom: 10,
        width: 4096.0,
        height: 4096.0,
    };
    let tiles = tiles_for(&view);
    assert_eq!(tiles.len(), MAX_TILES);
    // The ones kept are the centre's.
    assert!(
        tiles
            .iter()
            .all(|tile| (tile.left - 2048.0).abs() < 1400.0 && (tile.top - 2048.0).abs() < 1400.0)
    );
}

#[test]
fn fifty_points_in_view_do_not_cluster_fifty_one_do() {
    let view = View {
        latitude: 0.0,
        longitude: 0.0,
        zoom: 3,
        width: 800.0,
        height: 600.0,
    };
    let points = |count: usize| -> Vec<Point> {
        (0..count)
            .map(|index| Point {
                key: format!("p{index}"),
                label: String::new(),
                latitude: 0.0,
                longitude: index as f64 * 0.001,
            })
            .collect()
    };
    let (markers, clusters) = layout(&view, &points(50));
    assert_eq!((markers.len(), clusters.len()), (50, 0));
    let (markers, clusters) = layout(&view, &points(51));
    assert_eq!((markers.len(), clusters.len()), (0, 1));
    assert_eq!(clusters[0].members.len(), 51);
}
