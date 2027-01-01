//! A chart in pixels, and which chart fits (kn-dev spec p11/04 R23, R31, R32).
//!
//! [`geometry`] turns the model of a `kn.chart` node (`render-models/kn.chart.v1`) and a size into
//! the plot, the ticks that fit, the marks and the paths, for every kind. [`suggest`] ranks the
//! kinds for the shape of a data set. Both are pure and know nothing of the UI core, so the web
//! (through the WASM), paper and the report engine share them. Text is never measured: the margins
//! are fixed. Numbers are rounded as JavaScript's `Math.round(v * 100) / 100` does, since the web
//! drew these first (`ui/conformance/chart/geometry.json`).

mod geometry;
mod json;
mod suggest;

pub use geometry::{
    Bar, Geometry, HorizontalBar, Part, Plot, Point, Reference, Ring, Series, Target, XTick, YTick,
    geometry,
};
pub use suggest::{Kind, Offer, Reason, Shape, Why, suggest, suggest_json};
