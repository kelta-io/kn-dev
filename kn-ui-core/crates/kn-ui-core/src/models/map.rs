//! `kn.map` (kn-dev spec p2/45 R23–R28, p2/46 R48): points from a source's rows or a record's
//! `GEOLOCATION` field, always as a list, and over raster tiles when the workspace names a tile
//! provider (`ui.map.tile-url` with `ui.map.attribution`). The map math is pure: Web Mercator,
//! `fit_bounds`, `tiles_for` (at most 64), grid clustering above 50 points in view; on kn-protocol
//! `ui/conformance/map/` (fit, tiles, clusters, antimeridian).
//!
//! The core never sees pixels of its own: the renderer reports the map area's size with
//! `viewport {width, height, scale}`, and the core keeps it, the centre and the zoom as the node's
//! local state. Pan and zoom are events (`pan {dx, dy}`, `zoom {by, x?, y?}`); the model places
//! every tile, marker and cluster in the area's pixels, so a renderer only draws.

use std::f64::consts::PI;

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::display::message;
use crate::egress::image_url;
use crate::io::Io;
use crate::json::{js_value, object, path_value, str_of, text_of};
use crate::models::chart::SourceData;

pub(crate) const KEY: &str = "kn.map";
/// A raster tile's side in CSS pixels.
pub(crate) const TILE: f64 = 256.0;
/// Web Mercator's latitude bound: the square world.
const MAX_LATITUDE: f64 = 85.051_128_779_806_59;
/// The most tiles one view loads (R25).
pub(crate) const MAX_TILES: usize = 64;
/// Points in view above which they cluster (R25).
pub(crate) const CLUSTER_ABOVE: usize = 50;
/// The clustering grid's cell, in pixels.
const CLUSTER_CELL: f64 = 64.0;
/// The space `fit_bounds` keeps around the points, in pixels per side.
const FIT_PADDING: f64 = 32.0;
/// How far outside the area a marker is still placed (its own size).
const IN_VIEW_MARGIN: f64 = 16.0;
/// `ui.map.zoom`'s default: one point's zoom.
pub(crate) const DEFAULT_ZOOM: u32 = 14;
/// `ui.map.max-zoom`'s default.
pub(crate) const DEFAULT_MAX_ZOOM: u32 = 19;
/// The widest view: the world at zoom 1.
pub(crate) const MIN_ZOOM: u32 = 1;
const DEFAULT_MAX_POINTS: usize = 500;
const LIMIT_MAX_POINTS: usize = 2000;
/// The largest map area the core places tiles for, per side.
const MAX_SIDE: f64 = 4096.0;
/// `location.locate`'s timeout (R2: 10 s).
pub(crate) const LOCATE_TIMEOUT_MS: u64 = 10_000;

/// One drawable point.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Point {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) latitude: f64,
    pub(crate) longitude: f64,
}

/// What the map shows: its centre, integer zoom and size in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct View {
    pub(crate) latitude: f64,
    pub(crate) longitude: f64,
    pub(crate) zoom: u32,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// One tile of a view, placed in the area's pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tile {
    pub(crate) z: u32,
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) left: f64,
    pub(crate) top: f64,
}

/// A group of points one grid cell holds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cluster {
    pub(crate) id: String,
    pub(crate) left: f64,
    pub(crate) top: f64,
    /// Indexes into the points laid out.
    pub(crate) members: Vec<usize>,
}

/// `value` rounded to `digits` decimals, so the native and WASM builds (whose `ln` and `tan` may
/// differ in the last bit) answer the same numbers.
fn round(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    let rounded = (value * factor).round() / factor;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn number(value: f64, digits: i32) -> Value {
    js_value(round(value, digits))
}

/// The world's side in pixels at `zoom`.
fn world_size(zoom: u32) -> f64 {
    TILE * 2f64.powi(i32::try_from(zoom).unwrap_or(0))
}

/// A point's Web Mercator position, both in 0..1 (x from the antimeridian east, y from the north).
pub(crate) fn world(latitude: f64, longitude: f64) -> (f64, f64) {
    let x = (longitude + 180.0) / 360.0;
    let phi = latitude.clamp(-MAX_LATITUDE, MAX_LATITUDE).to_radians();
    let y = (1.0 - (phi.tan() + 1.0 / phi.cos()).ln() / PI) / 2.0;
    (x, y)
}

/// The latitude and longitude of a Web Mercator position; x wraps, y is clamped to the world.
fn unworld(x: f64, y: f64) -> (f64, f64) {
    let longitude = x.rem_euclid(1.0) * 360.0 - 180.0;
    let n = PI * (1.0 - 2.0 * y.clamp(0.0, 1.0));
    let latitude = n.sinh().atan().to_degrees();
    (latitude, longitude)
}

/// The view that shows every point (R25): its centre and the largest whole zoom at which the
/// points fit inside the area less [`FIT_PADDING`] per side, crossing the antimeridian when that is
/// the shorter way. One point (or many in one place) takes `single_zoom`; none, the world.
pub(crate) fn fit_bounds(
    points: &[(f64, f64)],
    width: f64,
    height: f64,
    single_zoom: u32,
    max_zoom: u32,
) -> (f64, f64, u32) {
    if points.is_empty() {
        return (0.0, 0.0, MIN_ZOOM);
    }
    let mut xs: Vec<f64> = Vec::with_capacity(points.len());
    let (mut north, mut south) = (f64::INFINITY, f64::NEG_INFINITY);
    for (latitude, longitude) in points {
        let (x, y) = world(*latitude, *longitude);
        xs.push(x);
        north = north.min(y);
        south = south.max(y);
    }
    xs.sort_by(f64::total_cmp);
    // The widest gap between neighbours; the points span the rest of the circle.
    let last = xs.len() - 1;
    let mut widest = xs[0] + 1.0 - xs[last];
    let mut west = xs[0];
    for pair in xs.windows(2) {
        let gap = pair[1] - pair[0];
        if gap > widest {
            widest = gap;
            west = pair[1];
        }
    }
    let span = 1.0 - widest;
    let centre_x = (west + span / 2.0).rem_euclid(1.0);
    let centre_y = f64::midpoint(north, south);
    let rise = south - north;
    let room_x = (width - 2.0 * FIT_PADDING).max(1.0);
    let room_y = (height - 2.0 * FIT_PADDING).max(1.0);
    let fit = |room: f64, extent: f64| {
        if extent > 1e-12 {
            (room / (extent * TILE)).log2()
        } else {
            f64::INFINITY
        }
    };
    let zoom = fit(room_x, span).min(fit(room_y, rise));
    let zoom = if zoom.is_infinite() {
        single_zoom
    } else {
        // A finite log2 of a positive ratio: a small whole number once floored and clamped.
        zoom.floor().clamp(0.0, 30.0) as u32
    };
    let (latitude, longitude) = unworld(centre_x, centre_y);
    (
        latitude,
        longitude,
        zoom.clamp(MIN_ZOOM, max_zoom.max(MIN_ZOOM)),
    )
}

/// The view's centre in world pixels at its zoom.
fn centre_pixels(view: &View) -> (f64, f64) {
    let size = world_size(view.zoom);
    let (x, y) = world(view.latitude, view.longitude);
    (x * size, y * size)
}

/// Where a point falls in the area's pixels: x the shortest way round the world.
pub(crate) fn screen(view: &View, latitude: f64, longitude: f64) -> (f64, f64) {
    let size = world_size(view.zoom);
    let (cx, cy) = centre_pixels(view);
    let (x, y) = world(latitude, longitude);
    let dx = (x * size - cx + size / 2.0).rem_euclid(size) - size / 2.0;
    (dx + view.width / 2.0, y * size - cy + view.height / 2.0)
}

/// The tiles that cover the view (R25), row by row: x wraps round the world, y stays inside it;
/// past [`MAX_TILES`] only those nearest the centre.
pub(crate) fn tiles_for(view: &View) -> Vec<Tile> {
    let side = 1i64 << view.zoom.min(30);
    let (cx, cy) = centre_pixels(view);
    let left = cx - view.width / 2.0;
    let top = cy - view.height / 2.0;
    // Tile indexes of a view at most MAX_SIDE wide at zoom ≤ 30: well inside i64.
    let first_x = (left / TILE).floor() as i64;
    let last_x = ((left + view.width) / TILE).ceil() as i64 - 1;
    let first_y = ((top / TILE).floor() as i64).max(0);
    let last_y = (((top + view.height) / TILE).ceil() as i64 - 1).min(side - 1);
    let mut tiles = Vec::new();
    for ty in first_y..=last_y {
        for tx in first_x..=last_x {
            tiles.push(Tile {
                z: view.zoom,
                x: tx.rem_euclid(side),
                y: ty,
                left: round(tx as f64 * TILE - left, 2),
                top: round(ty as f64 * TILE - top, 2),
            });
        }
    }
    if tiles.len() > MAX_TILES {
        let distance = |tile: &Tile| {
            let dx = tile.left + TILE / 2.0 - view.width / 2.0;
            let dy = tile.top + TILE / 2.0 - view.height / 2.0;
            dx * dx + dy * dy
        };
        let mut order: Vec<usize> = (0..tiles.len()).collect();
        order.sort_by(|a, b| distance(&tiles[*a]).total_cmp(&distance(&tiles[*b])));
        let mut kept: Vec<usize> = order.into_iter().take(MAX_TILES).collect();
        kept.sort_unstable();
        tiles = kept.into_iter().map(|index| tiles[index].clone()).collect();
    }
    tiles
}

/// A point placed in the area: its index, left and top.
type Placed = (usize, f64, f64);

/// The points in view, as markers (index, left, top) and, above [`CLUSTER_ABOVE`] of them, grid
/// clusters of [`CLUSTER_CELL`] pixels (R25): a cell with one point keeps its marker. Markers keep
/// the points' order; clusters follow their first member.
pub(crate) fn layout(view: &View, points: &[Point]) -> (Vec<Placed>, Vec<Cluster>) {
    let mut shown = Vec::new();
    for (index, point) in points.iter().enumerate() {
        let (left, top) = screen(view, point.latitude, point.longitude);
        if (-IN_VIEW_MARGIN..=view.width + IN_VIEW_MARGIN).contains(&left)
            && (-IN_VIEW_MARGIN..=view.height + IN_VIEW_MARGIN).contains(&top)
        {
            shown.push((index, left, top));
        }
    }
    if shown.len() <= CLUSTER_ABOVE {
        let markers = shown
            .into_iter()
            .map(|(index, left, top)| (index, round(left, 2), round(top, 2)))
            .collect();
        return (markers, Vec::new());
    }
    let mut cells: Vec<((i64, i64), Vec<Placed>)> = Vec::new();
    let mut at: std::collections::HashMap<(i64, i64), usize> = std::collections::HashMap::new();
    for (index, left, top) in shown {
        // Cells of a view at most MAX_SIDE wide: small integers.
        let cell = (
            (left / CLUSTER_CELL).floor() as i64,
            (top / CLUSTER_CELL).floor() as i64,
        );
        let slot = *at.entry(cell).or_insert_with(|| {
            cells.push((cell, Vec::new()));
            cells.len() - 1
        });
        cells[slot].1.push((index, left, top));
    }
    let mut markers = Vec::new();
    let mut clusters = Vec::new();
    for ((gx, gy), members) in cells {
        if let [(index, left, top)] = members[..] {
            markers.push((index, round(left, 2), round(top, 2)));
            continue;
        }
        let count = members.len() as f64;
        let left = members.iter().map(|member| member.1).sum::<f64>() / count;
        let top = members.iter().map(|member| member.2).sum::<f64>() / count;
        clusters.push(Cluster {
            id: format!("{}:{gx}:{gy}", view.zoom),
            left: round(left, 2),
            top: round(top, 2),
            members: members.iter().map(|member| member.0).collect(),
        });
    }
    markers.sort_by_key(|marker| marker.0);
    (markers, clusters)
}

/// The view moved by `dx`, `dy` pixels (a drag or an arrow key): x wraps, y stays in the world.
pub(crate) fn pan(view: &View, dx: f64, dy: f64) -> View {
    let size = world_size(view.zoom);
    let (cx, cy) = centre_pixels(view);
    let (latitude, longitude) = unworld((cx + dx) / size, ((cy + dy) / size).clamp(0.0, 1.0));
    View {
        latitude: round(latitude, 6),
        longitude: round(longitude, 6),
        ..*view
    }
}

/// The view zoomed by `by` whole levels inside `min..=max`, keeping the point under `at` (area
/// pixels; the centre by default) where it is.
pub(crate) fn zoom_by(view: &View, by: i64, at: Option<(f64, f64)>, max_zoom: u32) -> View {
    let zoom = (i64::from(view.zoom) + by).clamp(i64::from(MIN_ZOOM), i64::from(max_zoom.max(1)));
    let zoom = u32::try_from(zoom).unwrap_or(MIN_ZOOM);
    let (ax, ay) = at.unwrap_or((view.width / 2.0, view.height / 2.0));
    let (ox, oy) = (ax - view.width / 2.0, ay - view.height / 2.0);
    let (cx, cy) = world(view.latitude, view.longitude);
    let (old, new) = (world_size(view.zoom), world_size(zoom));
    let (px, py) = (cx + ox / old, cy + oy / old);
    let (latitude, longitude) = unworld(px - ox / new, (py - oy / new).clamp(0.0, 1.0));
    View {
        latitude: round(latitude, 6),
        longitude: round(longitude, 6),
        zoom,
        ..*view
    }
}

// ---- the node ----

/// The points the node shows, and how many rows it left out.
struct Points {
    points: Vec<Point>,
    missing: usize,
    truncated: usize,
}

enum Data {
    Ready(Points),
    Pending,
    Error,
}

/// A row's `{latitude, longitude}` when both are finite numbers in range.
fn location_of(value: Option<&Value>) -> Option<(f64, f64)> {
    let value = value?;
    let latitude = value.get("latitude")?.as_f64()?;
    let longitude = value.get("longitude")?.as_f64()?;
    ((-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude))
        .then_some((latitude, longitude))
}

fn path<'a>(props: &'a Map<String, Value>, name: &str) -> Option<&'a [Value]> {
    props.get(name).and_then(Value::as_array).map(Vec::as_slice)
}

fn key_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(_) => Some(text_of(value)),
        _ => None,
    }
}

fn max_points(props: &Map<String, Value>) -> usize {
    props
        .get("maxPoints")
        .and_then(Value::as_u64)
        .and_then(|max| usize::try_from(max).ok())
        .map_or(DEFAULT_MAX_POINTS, |max| max.clamp(1, LIMIT_MAX_POINTS))
}

fn points_of(rows: &[Value], props: &Map<String, Value>) -> Points {
    let limit = max_points(props);
    let key_path = path(props, "key").map_or_else(|| vec![Value::from("id")], <[Value]>::to_vec);
    let location_path = path(props, "location").unwrap_or_default();
    let label_path = path(props, "label");
    let mut out = Points {
        points: Vec::new(),
        missing: 0,
        truncated: 0,
    };
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        let key = key_text(path_value(row, &key_path));
        let location = location_of(path_value(row, location_path));
        let (Some(key), Some((latitude, longitude))) = (key, location) else {
            out.missing += 1;
            continue;
        };
        if !seen.insert(key.clone()) {
            continue;
        }
        if out.points.len() >= limit {
            out.truncated += 1;
            continue;
        }
        let label = label_path
            .and_then(|label| path_value(row, label))
            .filter(|label| label.is_string() || label.is_number())
            .map_or_else(|| key.clone(), |label| text_of(Some(label)));
        out.points.push(Point {
            key,
            label,
            latitude,
            longitude,
        });
    }
    out
}

fn data_of(controller: &Controller, node: &str, props: &Map<String, Value>) -> Data {
    if let Some(field) = props.get("field").and_then(Value::as_str) {
        let Some(detail) = controller.ancestor(node, &[crate::models::record_detail::KEY]) else {
            return Data::Ready(points_of(&[], props));
        };
        let Some(record) = crate::models::record_detail::record_of(controller, &detail) else {
            return Data::Pending;
        };
        let row = object([
            ("id", record.get("id").cloned().unwrap_or(Value::Null)),
            (
                "location",
                record
                    .get("attributes")
                    .and_then(|attributes| attributes.get(field))
                    .cloned()
                    .unwrap_or(Value::Null),
            ),
            (
                "label",
                props
                    .get("label")
                    .and_then(Value::as_array)
                    .and_then(|label| path_value(&record, label))
                    .cloned()
                    .unwrap_or(Value::Null),
            ),
        ]);
        let mut own = props.clone();
        own.insert("key".into(), Value::Array(vec![Value::from("id")]));
        own.insert(
            "location".into(),
            Value::Array(vec![Value::from("location")]),
        );
        own.insert("label".into(), Value::Array(vec![Value::from("label")]));
        return Data::Ready(points_of(&[row], &own));
    }
    match crate::project::source_data(controller, props.get("source")) {
        SourceData::Ready(result) => {
            let rows = path(props, "rows")
                .and_then(|rows| path_value(result, rows))
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            Data::Ready(points_of(rows, props))
        }
        SourceData::Pending => Data::Pending,
        SourceData::Error => Data::Error,
    }
}

fn selected<'a>(controller: &'a Controller, props: &Map<String, Value>) -> Option<&'a str> {
    props
        .get("selectState")
        .and_then(Value::as_str)
        .and_then(|state| controller.state_value(state))
        .and_then(Value::as_str)
}

/// The workspace's tile provider: the template and its attribution, both set (R24).
fn provider<'a>(env: &'a Env<'_>) -> Option<(&'a str, &'a str)> {
    let template = env
        .setting("ui.map.tile-url")
        .and_then(Value::as_str)
        .filter(|template| !template.is_empty())?;
    let attribution = env
        .setting("ui.map.attribution")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())?;
    Some((template, attribution))
}

fn zoom_setting(env: &Env<'_>, name: &str, fallback: u32, max: u32) -> u32 {
    env.setting(name)
        .and_then(Value::as_u64)
        .and_then(|zoom| u32::try_from(zoom).ok())
        .unwrap_or(fallback)
        .min(max)
}

/// `ui.map.max-zoom` (1–22, default 19) and `ui.map.zoom` (one point's zoom, default 14).
fn zooms(env: &Env<'_>) -> (u32, u32) {
    let max = zoom_setting(env, "ui.map.max-zoom", DEFAULT_MAX_ZOOM, 22).max(MIN_ZOOM);
    let single = zoom_setting(env, "ui.map.zoom", DEFAULT_ZOOM, max).max(MIN_ZOOM);
    (max, single)
}

/// The area's size the renderer reported: `(width, height, scale)`.
fn size_of(controller: &Controller, node: &str) -> Option<(f64, f64, u64)> {
    let size = controller.local(node, "size")?;
    let width = size.get("width")?.as_f64()?;
    let height = size.get("height")?.as_f64()?;
    let scale = size.get("scale").and_then(Value::as_u64).unwrap_or(1);
    Some((width, height, scale))
}

/// The view the node shows now: what the user last moved it to, else the points' fit; a key
/// another control wrote since centres it (R23).
fn view_of(
    controller: &Controller,
    node: &str,
    points: &[Point],
    chosen: Option<&str>,
    env: &Env<'_>,
) -> Option<View> {
    let (width, height, _) = size_of(controller, node)?;
    let (max_zoom, single) = zooms(env);
    let stored = controller.local(node, "view");
    let mut view = match stored {
        Some(view) => View {
            latitude: view["latitude"].as_f64().unwrap_or(0.0),
            longitude: view["longitude"].as_f64().unwrap_or(0.0),
            zoom: view["zoom"]
                .as_u64()
                .and_then(|zoom| u32::try_from(zoom).ok())
                .unwrap_or(single)
                .clamp(MIN_ZOOM, max_zoom),
            width,
            height,
        },
        None => {
            let places: Vec<(f64, f64)> = points
                .iter()
                .map(|point| (point.latitude, point.longitude))
                .collect();
            let (latitude, longitude, zoom) = fit_bounds(&places, width, height, single, max_zoom);
            View {
                latitude: round(latitude, 6),
                longitude: round(longitude, 6),
                zoom,
                width,
                height,
            }
        }
    };
    let followed = stored
        .and_then(|view| view.get("followed"))
        .and_then(Value::as_str);
    if let Some(key) = chosen
        && followed != Some(key)
        && let Some(point) = points.iter().find(|point| point.key == key)
    {
        view.latitude = point.latitude;
        view.longitude = point.longitude;
    }
    Some(view)
}

fn keep_view(
    controller: &mut Controller,
    io: &mut Io,
    node: &str,
    view: &View,
    followed: Option<&str>,
) {
    let kept = object([
        ("latitude", number(view.latitude, 6)),
        ("longitude", number(view.longitude, 6)),
        ("zoom", Value::from(view.zoom)),
        ("followed", followed.map_or(Value::Null, Value::from)),
    ]);
    controller.set_local(io, node, "view", kept);
}

/// `encodeURIComponent`: a style id or token filled into a tile URL.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A tile's URL from the template (R24): `{z}`, `{x}`, `{y}`, `{style}` and `{token}` (from
/// `ui.map.style` and `ui.map.access-token`, URL-encoded) and `{scale}` (`@2x` on a high-density
/// screen, else empty). `None` unless the result is an `https` URL ([`image_url`]).
pub(crate) fn tile_src(template: &str, tile: &Tile, env: &Env<'_>, scale: u64) -> Option<String> {
    let text = |name: &str| {
        env.setting(name)
            .and_then(Value::as_str)
            .map(encode)
            .unwrap_or_default()
    };
    let filled = template
        .replace("{z}", &tile.z.to_string())
        .replace("{x}", &tile.x.to_string())
        .replace("{y}", &tile.y.to_string())
        .replace("{style}", &text("ui.map.style"))
        .replace("{token}", &text("ui.map.access-token"))
        .replace("{scale}", if scale >= 2 { "@2x" } else { "" });
    image_url(&filled).map(str::to_owned)
}

/// The web's maps link for a point (R24: "Open in maps"; native hosts use `geo:`).
fn maps_url(point: &Point) -> String {
    format!(
        "https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=16/{lat}/{lon}",
        lat = round(point.latitude, 6),
        lon = round(point.longitude, 6)
    )
}

fn located_of(controller: &Controller, node: &str) -> Option<(f64, f64)> {
    let locate = controller.local(node, "locate")?;
    (locate["status"] == "located")
        .then(|| Some((locate["latitude"].as_f64()?, locate["longitude"].as_f64()?)))
        .flatten()
}

/// The drawn map (R25): its view, tiles, markers and clusters; `view` null until the renderer
/// reported the area's size.
fn map_member(
    controller: &Controller,
    node: &str,
    points: &[Point],
    chosen: Option<&str>,
    env: &Env<'_>,
    (template, attribution): (&str, &str),
) -> Value {
    let (max_zoom, _) = zooms(env);
    let Some(view) = view_of(controller, node, points, chosen, env) else {
        return object([
            ("attribution", Value::from(attribution)),
            ("view", Value::Null),
            ("canZoomIn", Value::Bool(false)),
            ("canZoomOut", Value::Bool(false)),
            ("tiles", Value::Array(Vec::new())),
            ("markers", Value::Array(Vec::new())),
            ("clusters", Value::Array(Vec::new())),
            ("located", Value::Null),
        ]);
    };
    let scale = size_of(controller, node).map_or(1, |size| size.2);
    let tiles: Vec<Value> = tiles_for(&view)
        .iter()
        .filter_map(|tile| {
            let src = tile_src(template, tile, env, scale)?;
            Some(object([
                (
                    "key",
                    Value::from(format!("{}/{}/{}:{}", tile.z, tile.x, tile.y, tile.left)),
                ),
                ("src", Value::from(src)),
                ("left", js_value(tile.left)),
                ("top", js_value(tile.top)),
            ]))
        })
        .collect();
    let (markers, clusters) = layout(&view, points);
    let markers: Vec<Value> = markers
        .into_iter()
        .map(|(index, left, top)| {
            let point = &points[index];
            object([
                ("key", Value::from(point.key.as_str())),
                ("label", Value::from(point.label.as_str())),
                ("left", js_value(left)),
                ("top", js_value(top)),
                ("selected", Value::Bool(chosen == Some(point.key.as_str()))),
            ])
        })
        .collect();
    let clusters: Vec<Value> = clusters
        .into_iter()
        .map(|cluster| {
            object([
                ("id", Value::from(cluster.id)),
                ("count", Value::from(cluster.members.len())),
                ("left", js_value(cluster.left)),
                ("top", js_value(cluster.top)),
            ])
        })
        .collect();
    let located = located_of(controller, node).map_or(Value::Null, |(latitude, longitude)| {
        let (left, top) = screen(&view, latitude, longitude);
        object([("left", number(left, 2)), ("top", number(top, 2))])
    });
    object([
        ("attribution", Value::from(attribution)),
        (
            "view",
            object([
                ("latitude", number(view.latitude, 6)),
                ("longitude", number(view.longitude, 6)),
                ("zoom", Value::from(view.zoom)),
                ("width", number(view.width, 2)),
                ("height", number(view.height, 2)),
            ]),
        ),
        ("canZoomIn", Value::Bool(view.zoom < max_zoom)),
        ("canZoomOut", Value::Bool(view.zoom > MIN_ZOOM)),
        ("tiles", Value::Array(tiles)),
        ("markers", Value::Array(markers)),
        ("clusters", Value::Array(clusters)),
        ("located", located),
    ])
}

fn locate_offered(props: &Map<String, Value>, env: &Env<'_>) -> bool {
    props.get("locate") == Some(&Value::Bool(true)) && env.offers("location")
}

/// `kn.map`'s model (`render-models/kn.map.v1`).
pub(crate) fn model(
    controller: &Controller,
    node: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    let locate = if locate_offered(props, env) {
        let kept = controller.local(node, "locate");
        let status = kept
            .and_then(|kept| str_of(kept, "status"))
            .unwrap_or("idle");
        let text = match status {
            "denied" | "timeout" | "unavailable" => {
                Value::from(message(env, &format!("kn.map.locate-{status}"), &[]))
            }
            _ => Value::Null,
        };
        object([("status", Value::from(status)), ("message", text)])
    } else {
        Value::Null
    };
    let points = match data_of(controller, node, props) {
        Data::Ready(points) => points,
        unread => {
            let status = if matches!(unread, Data::Pending) {
                "pending"
            } else {
                "error"
            };
            return object([
                ("data", Value::from(status)),
                ("points", Value::Array(Vec::new())),
                ("selected", Value::Null),
                ("notes", Value::Array(Vec::new())),
                ("map", Value::Null),
                ("locate", locate),
            ]);
        }
    };
    let chosen = selected(controller, props);
    let unavailable = controller.local(node, "unavailable") == Some(&Value::Bool(true));
    let provider = provider(env).filter(|_| !unavailable);
    let mut notes = Vec::new();
    if points.truncated > 0 {
        let shown = points.points.len();
        notes.push(Value::from(message(
            env,
            "kn.map.truncated",
            &[
                ("count", Value::from(points.truncated)),
                ("shown", Value::from(shown)),
                ("total", Value::from(shown + points.truncated)),
            ],
        )));
    }
    if points.missing > 0 {
        notes.push(Value::from(message(
            env,
            "kn.map.missing",
            &[("count", Value::from(points.missing))],
        )));
    }
    if unavailable {
        notes.push(Value::from(message(env, "kn.map.unavailable", &[])));
    }
    let list: Vec<Value> = points
        .points
        .iter()
        .map(|point| {
            object([
                ("key", Value::from(point.key.as_str())),
                ("label", Value::from(point.label.as_str())),
                ("latitude", js_value(point.latitude)),
                ("longitude", js_value(point.longitude)),
                (
                    "coordinates",
                    Value::from(message(
                        env,
                        "blocks.value.geolocation",
                        &[
                            ("lat", js_value(point.latitude)),
                            ("lng", js_value(point.longitude)),
                        ],
                    )),
                ),
                ("selected", Value::Bool(chosen == Some(point.key.as_str()))),
                (
                    "mapsUrl",
                    if provider.is_some() {
                        Value::Null
                    } else {
                        Value::from(maps_url(point))
                    },
                ),
            ])
        })
        .collect();
    let map = provider.map_or(Value::Null, |provider| {
        map_member(controller, node, &points.points, chosen, env, provider)
    });
    object([
        ("data", Value::from("ready")),
        ("points", Value::Array(list)),
        (
            "selected",
            chosen
                .filter(|key| points.points.iter().any(|point| point.key == *key))
                .map_or(Value::Null, Value::from),
        ),
        ("notes", Value::Array(notes)),
        ("map", map),
        ("locate", locate),
    ])
}

fn points_now(controller: &Controller, node: &str, props: &Map<String, Value>) -> Vec<Point> {
    match data_of(controller, node, props) {
        Data::Ready(points) => points.points,
        _ => Vec::new(),
    }
}

fn payload_f64(payload: &Value, name: &str) -> Option<f64> {
    payload
        .get(name)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

/// A map event (R25–R27); `true` when the map took it.
#[allow(clippy::too_many_lines)]
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    let points = points_now(controller, node, props);
    let chosen = selected(controller, props).map(str::to_owned);
    let (max_zoom, _) = zooms(env);
    match name {
        "viewport" => {
            let (Some(width), Some(height)) = (
                payload_f64(payload, "width"),
                payload_f64(payload, "height"),
            ) else {
                return true;
            };
            let scale = if payload_f64(payload, "scale").unwrap_or(1.0) >= 1.5 {
                2
            } else {
                1
            };
            let size = object([
                ("width", number(width.clamp(1.0, MAX_SIDE), 2)),
                ("height", number(height.clamp(1.0, MAX_SIDE), 2)),
                ("scale", Value::from(scale)),
            ]);
            controller.set_local(io, node, "size", size);
        }
        "pan" => {
            if let Some(view) = view_of(controller, node, &points, chosen.as_deref(), env) {
                let dx = payload_f64(payload, "dx")
                    .unwrap_or(0.0)
                    .clamp(-MAX_SIDE, MAX_SIDE);
                let dy = payload_f64(payload, "dy")
                    .unwrap_or(0.0)
                    .clamp(-MAX_SIDE, MAX_SIDE);
                keep_view(controller, io, node, &pan(&view, dx, dy), chosen.as_deref());
            }
        }
        "zoom" => {
            if let Some(view) = view_of(controller, node, &points, chosen.as_deref(), env) {
                let by = payload
                    .get("by")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    .signum();
                let at = payload_f64(payload, "x").zip(payload_f64(payload, "y"));
                let zoomed = zoom_by(&view, by, at, max_zoom);
                keep_view(controller, io, node, &zoomed, chosen.as_deref());
            }
        }
        "select" => {
            let Some(point) = points
                .iter()
                .find(|point| payload.get("key").and_then(Value::as_str) == Some(&point.key))
            else {
                return true;
            };
            let key = point.key.clone();
            if let Some(view) = view_of(controller, node, &points, chosen.as_deref(), env) {
                let centred = View {
                    latitude: point.latitude,
                    longitude: point.longitude,
                    ..view
                };
                keep_view(controller, io, node, &centred, Some(&key));
            }
            if let Some(state) = props.get("selectState").and_then(Value::as_str) {
                controller.write_state(io, state, Value::from(key));
            }
            let wired = controller
                .node(node)
                .and_then(|definition| definition.get("events"))
                .and_then(|events| events.get("select"))
                .is_some();
            if wired {
                controller.dispatch(io, env, node, "select");
            }
        }
        "cluster" => {
            let Some(view) = view_of(controller, node, &points, chosen.as_deref(), env) else {
                return true;
            };
            let (_, clusters) = layout(&view, &points);
            let Some(cluster) = clusters
                .iter()
                .find(|cluster| payload.get("id").and_then(Value::as_str) == Some(&cluster.id))
            else {
                return true;
            };
            let places: Vec<(f64, f64)> = cluster
                .members
                .iter()
                .map(|index| (points[*index].latitude, points[*index].longitude))
                .collect();
            let (latitude, longitude, zoom) =
                fit_bounds(&places, view.width, view.height, max_zoom, max_zoom);
            let zoomed = View {
                latitude: round(latitude, 6),
                longitude: round(longitude, 6),
                zoom: zoom.max(view.zoom + 1).min(max_zoom),
                ..view
            };
            keep_view(controller, io, node, &zoomed, chosen.as_deref());
        }
        "locate" => {
            let busy = controller
                .local(node, "locate")
                .and_then(|kept| str_of(kept, "status"))
                == Some("busy");
            if locate_offered(props, env) && !busy {
                let members = Map::from_iter([
                    ("accuracy".to_owned(), Value::from("fine")),
                    ("timeoutMs".to_owned(), Value::from(LOCATE_TIMEOUT_MS)),
                ]);
                if controller.block_device(
                    io,
                    node,
                    "locate",
                    "location.locate",
                    Value::Object(members),
                ) {
                    controller.set_local(
                        io,
                        node,
                        "locate",
                        object([("status", Value::from("busy"))]),
                    );
                }
            }
        }
        "openMaps" => {
            if provider(env).is_none()
                && let Some(point) = points
                    .iter()
                    .find(|point| payload.get("key").and_then(Value::as_str) == Some(&point.key))
            {
                io.open_external(&maps_url(point), true);
            }
        }
        "tilesFailed" => controller.set_local(io, node, "unavailable", Value::Bool(true)),
        _ => return false,
    }
    true
}

/// `location.locate`'s answer (R2, R27): a position centres the map and marks it; a refusal
/// (`denied`, `unavailable`, `timeout`) shows its copy and changes nothing else.
pub(crate) fn device_answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    step: &str,
    value: &Value,
) {
    if step != "locate" {
        return;
    }
    let Some(props) = controller.block_props(node).cloned() else {
        return;
    };
    let Some((latitude, longitude)) = location_of(Some(value)) else {
        let status = str_of(value, "refused")
            .filter(|refused| matches!(*refused, "denied" | "timeout"))
            .unwrap_or("unavailable");
        controller.set_local(
            io,
            node,
            "locate",
            object([("status", Value::from(status))]),
        );
        return;
    };
    controller.set_local(
        io,
        node,
        "locate",
        object([
            ("status", Value::from("located")),
            ("latitude", number(latitude, 6)),
            ("longitude", number(longitude, 6)),
        ]),
    );
    let points = points_now(controller, node, &props);
    let chosen = selected(controller, &props).map(str::to_owned);
    if let Some(view) = view_of(controller, node, &points, chosen.as_deref(), env) {
        let centred = View {
            latitude,
            longitude,
            ..view
        };
        keep_view(controller, io, node, &centred, chosen.as_deref());
    }
}

#[cfg(test)]
mod tests;
