//! Reading a model and writing the answer. The answer is written as text at once: a line chart of
//! 8 series and 500 points crosses into JavaScript on every resize.

use std::fmt::Write;

use serde_json::Value;

use crate::geometry::Geometry;

pub(crate) fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|v| v.is_finite())
}

pub(crate) fn list<'v>(value: &'v Value, name: &str) -> &'v [Value] {
    value
        .get(name)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn index(value: &Value) -> Option<usize> {
    value.as_u64().and_then(|v| usize::try_from(v).ok())
}

/// Writes `items` as a JSON array.
fn array<T>(out: &mut String, items: &[T], mut each: impl FnMut(&mut String, &T)) {
    out.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        each(out, item);
    }
    out.push(']');
}

fn text(out: &mut String, value: &str) {
    out.push_str(&Value::from(value).to_string());
}

/// Writing into a `String` never fails.
macro_rules! put {
    ($out:expr, $($arg:tt)*) => { let _ = write!($out, $($arg)*); };
}

impl Geometry {
    /// The answer as JSON text, as `chartGeometry` gives it.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(4096);
        let o = &mut out;
        let p = &self.plot;
        put!(
            o,
            r#"{{"plot":{{"left":{},"top":{},"width":{},"height":{}}},"xTicks":"#,
            p.left,
            p.top,
            p.width,
            p.height
        );
        array(o, &self.x_ticks, |o, tick| {
            put!(o, r#"{{"x":{},"xIndex":{},"label":"#, tick.x, tick.x_index);
            match &tick.label {
                Some(label) => text(o, label),
                None => o.push_str("null"),
            }
            o.push('}');
        });
        o.push_str(r#","yTicks":"#);
        array(o, &self.y_ticks, |o, tick| {
            put!(o, r#"{{"y":{},"value":{},"label":"#, tick.y, tick.value);
            text(o, &tick.label);
            o.push('}');
        });
        o.push_str(r#","series":"#);
        array(o, &self.series, |o, series| {
            put!(o, r#"{{"index":{},"id":"#, series.index);
            text(o, &series.id);
            if let Some(path) = &series.path {
                // Digits, letters of a path, commas: nothing to escape.
                put!(o, r#","path":"{path}""#);
            }
            if let Some(bars) = &series.bars {
                o.push_str(r#","bars":"#);
                array(o, bars, |o, bar| {
                    put!(
                        o,
                        r#"{{"x":{},"y":{},"width":{},"height":{},"xIndex":{},"value":{}}}"#,
                        bar.x,
                        bar.y,
                        bar.width,
                        bar.height,
                        bar.x_index,
                        bar.value
                    );
                });
            }
            if let Some(points) = &series.points {
                o.push_str(r#","points":"#);
                array(o, points, |o, at| {
                    put!(
                        o,
                        r#"{{"x":{},"y":{},"xIndex":{}}}"#,
                        at.x,
                        at.y,
                        at.x_index
                    );
                });
            }
            o.push('}');
        });
        o.push_str(r#","targets":"#);
        array(o, &self.targets, |o, target| {
            put!(o, r#"{{"xIndex":{},"x":{}}}"#, target.x_index, target.x);
        });
        put!(o, r#","baseline":{}"#, self.baseline);
        if let Some(rows) = &self.rows {
            o.push_str(r#","rows":"#);
            array(o, rows, |o, row| {
                array(o, row, |o, bar| {
                    put!(
                        o,
                        r#"{{"index":{},"xIndex":{},"start":{},"size":{}}}"#,
                        bar.index,
                        bar.x_index,
                        bar.start,
                        bar.size
                    );
                });
            });
        }
        if let Some(ring) = &self.ring {
            put!(
                o,
                r#","ring":{{"x":{},"y":{},"outer":{},"inner":{},"parts":"#,
                ring.x,
                ring.y,
                ring.outer,
                ring.inner
            );
            array(o, &ring.parts, |o, part| {
                put!(o, r#"{{"index":{},"path":"{}"}}"#, part.index, part.path);
            });
            o.push('}');
        }
        if let Some(reference) = &self.reference {
            put!(
                o,
                r#","reference":{{"y":{},"at":{}}}"#,
                reference.y,
                reference.at
            );
        }
        o.push('}');
        out
    }
}
