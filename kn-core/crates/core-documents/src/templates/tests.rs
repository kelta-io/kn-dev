#![allow(clippy::unwrap_used)]

use core_model::SystemCollectionRegistry;
use proptest::prelude::*;
use serde_json::json;

use super::*;

pub(crate) fn registry() -> SystemCollectionRegistry {
    use core_model::package::{CORE_FILES, CORE_VERSION};
    let files: Vec<_> = CORE_FILES
        .iter()
        .filter(|(path, _)| !path.starts_with("platform/"))
        .copied()
        .collect();
    let package = core_model::Package::parse(&files, &core_model::kernel::collections(), CORE_VERSION).unwrap();
    SystemCollectionRegistry::build(
        package,
        Vec::new(),
        &[],
        core_model::registry::DEFAULT_REGEX_BACKTRACK_LIMIT,
    )
    .unwrap()
}

pub(crate) fn user(registry: &SystemCollectionRegistry, spec: Value) -> Collection {
    let spec: core_model::CollectionSpec = serde_json::from_value(spec).unwrap();
    registry.resolve_user(&spec).unwrap()
}

/// Invoices, their lines (a `MASTER_DETAIL` with the inverse name `lines`) and customers.
pub(crate) fn model() -> Model {
    let registry = registry();
    let invoices = user(
        &registry,
        json!({
            "name": "invoices", "displayName": "Invoices", "table": "invoices", "kind": "data",
            "fields": [
                {"name": "number", "type": "STRING"},
                {"name": "issuedOn", "type": "DATE"},
                {"name": "dueAt", "type": "DATETIME"},
                {"name": "total", "type": "MONEY"},
                {"name": "count", "type": "INTEGER"},
                {"name": "paid", "type": "BOOLEAN"},
                {"name": "notes", "type": "RICH_TEXT"},
                {"name": "data", "type": "JSON"},
                {"name": "taxId", "type": "STRING", "encrypted": true},
                {"name": "taxLabel", "type": "FORMULA", "formula": {"expression": "UPPER(taxId)", "returnType": "TEXT"}},
                {"name": "label", "type": "FORMULA", "formula": {"expression": "UPPER(number)", "returnType": "TEXT"}},
                {"name": "customer", "type": "LOOKUP", "reference": {"collection": "customers"}}
            ]
        }),
    );
    let lines = user(
        &registry,
        json!({
            "name": "invoice-lines", "displayName": "Lines", "table": "invoice_lines", "kind": "data",
            "fields": [
                {"name": "invoice", "type": "MASTER_DETAIL", "reference": {"collection": "invoices", "inverseName": "lines"}},
                {"name": "product", "type": "STRING"},
                {"name": "qty", "type": "INTEGER"},
                {"name": "customer", "type": "LOOKUP", "reference": {"collection": "customers"}}
            ]
        }),
    );
    let customers = user(
        &registry,
        json!({
            "name": "customers", "displayName": "Customers", "table": "customers", "kind": "data",
            "fields": [
                {"name": "name", "type": "STRING"},
                {"name": "parent", "type": "LOOKUP", "reference": {"collection": "customers"}}
            ]
        }),
    );
    Model::new(&registry, vec![invoices, lines, customers])
}

pub(crate) fn template(body: Value) -> Map<String, Value> {
    json!({"key": "invoice", "label": "Invoice", "collection": "invoices", "body": body})
        .as_object()
        .unwrap()
        .clone()
}

pub(crate) fn paragraph(inline: Value) -> Value {
    json!({"type": "paragraph", "content": [inline]})
}

pub(crate) fn field(path: &str) -> Value {
    json!({"type": "field", "path": path})
}

fn run(item: &Map<String, Value>) -> Vec<FieldError> {
    check(&model(), item, &Limits::default(), &BTreeMap::new())
}

fn codes(errors: &[FieldError]) -> Vec<(String, String)> {
    errors.iter().map(|e| (e.pointer(), e.code().to_owned())).collect()
}

fn one(errors: &[FieldError]) -> (String, String) {
    assert_eq!(errors.len(), 1, "{:?}", codes(errors));
    codes(errors).remove(0)
}

/// The kn-protocol example invoice saves against a model that has its fields.
#[test]
fn a_valid_template_has_no_problems() {
    let item = template(json!([
        {"type": "heading", "level": 1, "content": [{"type": "text", "text": "Invoice "}, field("number")]},
        paragraph(json!({"type": "field", "path": "issuedOn", "format": {"kind": "date", "dateForm": "long"}})),
        paragraph(field("customer.name")),
        paragraph(field("customer.parent.name")),
        paragraph(field("label")),
        {"type": "table", "source": "lines", "columns": [
            {"header": [{"type": "text", "text": "Product"}], "cell": [field("product")]},
            {"header": [{"type": "text", "text": "Customer"}], "cell": [field("customer.name")]}
        ], "sort": [{"path": "qty", "direction": "desc"}], "where": {"path": "qty", "op": "gt", "value": 0},
           "footer": [{"cells": [{"content": [field("total")]}]}]},
        {"type": "if", "when": {"all": [{"path": "paid", "op": "eq", "value": true}, {"path": "customer", "op": "isNotNull"}]},
         "then": [paragraph(json!({"type": "field", "path": "paid", "labels": {"true": "Paid", "false": "Open"}}))]},
        {"type": "richText", "path": "notes"}
    ]));
    assert_eq!(codes(&run(&item)), Vec::<(String, String)>::new());
}

/// C5, C6: an unknown field, a hop through a plain field, at the path's pointer.
#[test]
fn an_unknown_path_is_refused_at_its_pointer() {
    let item = template(json!([paragraph(field("nope"))]));
    assert_eq!(
        one(&run(&item)),
        ("/data/attributes/body/0/content/0/path".into(), PATH_UNKNOWN.into())
    );
    let item = template(json!([paragraph(field("number.length"))]));
    assert_eq!(one(&run(&item)).1, PATH_UNKNOWN);
}

/// C5: a to-many hop outside a table, a source that ends in a field, a cell path that hops
/// to-many again.
#[test]
fn to_many_hops_are_a_table_source_only() {
    let item = template(json!([paragraph(field("lines"))]));
    assert_eq!(one(&run(&item)).1, PATH_NOT_ALLOWED);
    let item = template(json!([paragraph(field("lines.product"))]));
    assert_eq!(one(&run(&item)).1, PATH_NOT_ALLOWED);
    let item = template(json!([{"type": "table", "source": "customer", "columns": [
        {"header": [], "cell": [field("name")]}
    ]}]));
    assert_eq!(
        one(&run(&item)),
        ("/data/attributes/body/0/source".into(), PATH_NOT_ALLOWED.into())
    );
    let item = template(json!([{"type": "table", "source": "lines", "columns": [
        {"header": [], "cell": [field("invoice.lines")]}
    ]}]));
    assert_eq!(
        one(&run(&item)),
        (
            "/data/attributes/body/0/columns/0/cell/0/path".into(),
            PATH_NOT_ALLOWED.into()
        )
    );
}

/// C5: a cell path starts at the row, not the root.
#[test]
fn a_cell_path_starts_at_the_row() {
    let item = template(json!([{"type": "table", "source": "lines", "columns": [
        {"header": [], "cell": [field("number")]}
    ]}]));
    assert_eq!(one(&run(&item)).1, PATH_UNKNOWN);
}

/// C5: at most `query.include.max-depth` hops and `query.include.max-paths` include paths.
#[test]
fn paths_stay_within_the_include_limits() {
    let item = template(json!([paragraph(field("customer.parent.parent.parent.name"))]));
    assert_eq!(one(&run(&item)).1, PATH_NOT_ALLOWED);
    let limits = Limits {
        include_paths: 1,
        ..Limits::default()
    };
    let item = template(json!([paragraph(field("customer.parent.name"))]));
    let errors = check(&model(), &item, &limits, &BTreeMap::new());
    assert_eq!(one(&errors), ("/data/attributes/body".into(), PATH_NOT_ALLOWED.into()));
}

/// C6: an encrypted field, and a formula whose dependencies reach one, are not mergeable,
/// anywhere a template reads them, with `meta.reason` `protected`.
#[test]
fn encrypted_fields_and_their_formulas_are_not_mergeable() {
    for item in [
        template(json!([paragraph(field("taxId"))])),
        template(json!([paragraph(field("taxLabel"))])),
        template(json!([{"type": "if", "when": {"path": "taxId", "op": "isNull"}, "then": []}])),
    ] {
        let errors = run(&item);
        assert_eq!(one(&errors).1, FIELD_NOT_MERGEABLE);
        assert_eq!(errors[0].meta["reason"], json!("protected"));
    }
    let mut item = template(json!([paragraph(field("number"))]));
    item.insert("fileName".into(), json!([field("taxId")]));
    assert_eq!(
        one(&run(&item)),
        ("/data/attributes/fileName/0/path".into(), FIELD_NOT_MERGEABLE.into())
    );
}

/// C6: `JSON`, `ARRAY`, `GEOLOCATION` and `ENTITLEMENTS` fields are not shown.
#[test]
fn structured_fields_are_not_mergeable() {
    let errors = run(&template(json!([paragraph(field("data"))])));
    assert_eq!(one(&errors).1, FIELD_NOT_MERGEABLE);
    assert!(errors[0].meta.get("reason").is_none());
}

/// C6, C12, spec p8/45 R16–R18: a format fits its field's type, each of its members fits its kind, and a
/// `BOOLEAN` needs its two words, which nothing else takes.
#[test]
fn formats_fit_their_field_types() {
    let labels = || json!({"true": "Paid", "false": "Open"});
    for (path, shown, wrong) in [
        (
            "count",
            json!({"format": {"kind": "number", "minDigits": 2, "digits": 10}}),
            None,
        ),
        ("count", json!({"format": {"kind": "percent", "scale": "points"}}), None),
        ("count", json!({"format": {"kind": "unit", "unit": "kilogram"}}), None),
        ("count", json!({"format": {"kind": "duration", "unit": "s"}}), None),
        (
            "total",
            json!({"format": {"kind": "currency", "currencyDisplay": "code"}}),
            None,
        ),
        ("total", json!({"format": {"kind": "bytes"}}), Some("format")),
        (
            "count",
            json!({"format": {"kind": "currency"}}),
            Some("format/currency"),
        ),
        (
            "count",
            json!({"format": {"kind": "currency", "currency": "EUR"}}),
            None,
        ),
        (
            "count",
            json!({"format": {"kind": "number", "dateForm": "long"}}),
            Some("format/dateForm"),
        ),
        (
            "count",
            json!({"format": {"kind": "number", "minDigits": 3, "digits": 2}}),
            Some("format/minDigits"),
        ),
        (
            "issuedOn",
            json!({"format": {"kind": "date", "dateForm": "short"}}),
            None,
        ),
        ("issuedOn", json!({"format": {"kind": "datetime"}}), Some("format")),
        (
            "issuedOn",
            json!({"format": {"kind": "date", "time": true}}),
            Some("format/time"),
        ),
        (
            "issuedOn",
            json!({"format": {"kind": "date", "age": true}}),
            Some("format/age"),
        ),
        (
            "dueAt",
            json!({"format": {"kind": "datetime", "dateForm": "time"}}),
            None,
        ),
        (
            "dueAt",
            json!({"format": {"kind": "datetime", "dateForm": "full", "time": true}}),
            None,
        ),
        (
            "dueAt",
            json!({"format": {"kind": "datetime", "dateForm": "time", "time": true}}),
            Some("format/time"),
        ),
        ("number", json!({"format": {"kind": "number"}}), Some("format")),
        ("number", json!({"labels": labels()}), Some("labels")),
        ("paid", json!({"labels": labels()}), None),
        ("paid", json!({"format": {"kind": "date"}}), Some("format")),
        (
            "paid",
            json!({"format": {"kind": "date"}, "labels": labels()}),
            Some("format"),
        ),
        ("paid", json!({}), Some("path")),
    ] {
        let mut inline = json!({"type": "field", "path": path});
        inline
            .as_object_mut()
            .expect("an inline")
            .extend(shown.as_object().expect("members").clone());
        let errors = run(&template(json!([paragraph(inline)])));
        match wrong {
            None => assert!(errors.is_empty(), "{path} {shown}: {:?}", codes(&errors)),
            Some(member) => assert_eq!(
                one(&errors),
                (
                    format!("/data/attributes/body/0/content/0/{member}"),
                    FORMAT_INVALID.into()
                ),
                "{path} {shown}"
            ),
        }
    }
    for (format, member) in [
        (json!({"kind": "number"}), "format"),
        (json!({"kind": "datetime", "age": true}), "format/age"),
    ] {
        let generated = template(json!([paragraph(json!({"type": "generatedAt", "format": format}))]));
        assert_eq!(
            one(&run(&generated)),
            (
                format!("/data/attributes/body/0/content/0/{member}"),
                FORMAT_INVALID.into()
            )
        );
    }
}

/// C6: a condition's operator applies to its field's type, with the operand it takes.
#[test]
fn conditions_fit_their_field_types() {
    for (condition, ok) in [
        (json!({"path": "count", "op": "gt", "value": 1}), true),
        (json!({"path": "paid", "op": "gt", "value": true}), false),
        (json!({"path": "number", "op": "contains", "value": "x"}), true),
        (json!({"path": "count", "op": "contains", "value": "x"}), false),
        (json!({"path": "count", "op": "in", "value": [1, 2]}), true),
        (json!({"path": "count", "op": "in", "value": 1}), false),
        (json!({"path": "count", "op": "eq"}), false),
        (json!({"path": "count", "op": "isNull", "value": true}), false),
    ] {
        let item = template(json!([{"type": "if", "when": {"not": condition}, "then": []}]));
        let errors = run(&item);
        if ok {
            assert!(errors.is_empty(), "{condition}: {:?}", codes(&errors));
        } else {
            assert_eq!(
                one(&errors),
                ("/data/attributes/body/0/when/not/path".into(), CONDITION_INVALID.into()),
                "{condition}"
            );
        }
    }
}

/// A `richText` block shows a `RICH_TEXT` field; a path that ends at a relationship names no value.
#[test]
fn rich_text_and_relationship_ends() {
    let item = template(json!([{"type": "richText", "path": "number"}]));
    assert_eq!(one(&run(&item)).1, FIELD_NOT_MERGEABLE);
    let item = template(json!([paragraph(field("customer"))]));
    assert_eq!(one(&run(&item)).1, PATH_NOT_ALLOWED);
}

/// The root collection is one of the tenant's own (kind `data`); an unknown one is the
/// reference guard's.
#[test]
fn the_root_is_a_data_collection() {
    let mut item = template(json!([paragraph(field("name"))]));
    item.insert("collection".into(), json!("users"));
    assert_eq!(
        one(&run(&item)),
        ("/data/attributes/collection".into(), COLLECTION_NOT_ALLOWED.into())
    );
    item.insert("collection".into(), json!("nothing-here"));
    assert!(run(&item).is_empty());
}

/// C6: the node count and the depth.
#[test]
fn size_limits_are_too_complex() {
    let limits = Limits {
        max_blocks: 10,
        ..Limits::default()
    };
    let body: Vec<Value> = (0..11).map(|_| json!({"type": "divider"})).collect();
    let errors = check(&model(), &template(json!(body)), &limits, &BTreeMap::new());
    assert_eq!(one(&errors).1, TOO_COMPLEX);
    assert_eq!(errors[0].meta["reason"], json!("blocks"));
    let mut deep = json!({"type": "divider"});
    for _ in 0..MAX_DEPTH {
        deep = json!({"type": "if", "when": {"path": "paid", "op": "isNull"}, "then": [deep]});
    }
    let errors = run(&template(json!([deep])));
    assert!(
        errors.iter().any(|e| e.meta.get("reason") == Some(&json!("depth"))),
        "{:?}",
        codes(&errors)
    );
}

/// C9: an asset that does not exist is `reference`; the distinct count and their bytes.
#[test]
fn assets_exist_and_stay_within_their_limits() {
    let item = template(json!([
        {"type": "image", "asset": "logo"},
        {"type": "image", "asset": "logo"},
        {"type": "image", "asset": "seal"}
    ]));
    let errors = check(
        &model(),
        &item,
        &Limits::default(),
        &BTreeMap::from([("logo".into(), Some(10))]),
    );
    assert_eq!(one(&errors), ("/data/attributes/body/2/asset".into(), REFERENCE.into()));
    let sizes = BTreeMap::from([("logo".into(), Some(600)), ("seal".into(), Some(600))]);
    let limits = Limits {
        max_assets: 1,
        max_asset_bytes: 1000,
        ..Limits::default()
    };
    let errors = check(&model(), &item, &limits, &sizes);
    let reasons: Vec<&Value> = errors.iter().map(|e| &e.meta["reason"]).collect();
    assert_eq!(reasons, [&json!("assets"), &json!("assetBytes")]);
    assert_eq!(
        asset_keys(&item),
        BTreeSet::from(["logo".to_owned(), "seal".to_owned()])
    );
}

/// C6 `inputBytes`: the template's own JSON, its assets, its fonts and the data limit together
/// past `wasm.render.max-input-bytes`.
#[test]
fn input_bytes_over_the_render_input_are_too_complex() {
    let item = template(json!([paragraph(field("number"))]));
    let fonts: u64 = crate::fonts::family("noto-sans").map(|f| f.data.len() as u64).sum();
    let own = serde_json::to_vec(&item).unwrap().len() as u64;
    let fits = Limits {
        max_data_bytes: 65_536,
        max_input_bytes: own + fonts + 65_536 + REQUEST_OVERHEAD_BYTES,
        ..Limits::default()
    };
    assert!(check(&model(), &item, &fits, &BTreeMap::new()).is_empty());
    let over = Limits {
        max_input_bytes: fits.max_input_bytes - 1,
        ..fits
    };
    let errors = check(&model(), &item, &over, &BTreeMap::new());
    assert_eq!(one(&errors).1, TOO_COMPLEX);
    assert_eq!(errors[0].meta["reason"], json!("inputBytes"));
}

/// C4: a shape error stops the check at its member, before any path is read.
#[test]
fn the_shape_is_checked_first() {
    let item = template(json!([{"type": "paragraph", "content": [], "colour": "red"}]));
    let errors = run(&item);
    assert!(!errors.is_empty());
    assert!(
        errors.iter().all(|e| e.pointer().starts_with("/data/attributes/body")),
        "{:?}",
        codes(&errors)
    );
}

/// C6, C15: the fields a template reads, by every path: each hop's reference field, a table's
/// child reference field, and each end, so a field delete can be refused.
#[test]
fn fields_used_names_every_hop() {
    let item = template(json!([
        paragraph(field("customer.parent.name")),
        {"type": "table", "source": "lines", "columns": [{"header": [], "cell": [field("customer.name")]}],
         "sort": [{"path": "qty", "direction": "asc"}]},
        {"type": "if", "when": {"path": "paid", "op": "eq", "value": true}, "then": []}
    ]));
    let used: Vec<(String, String)> = fields_used(&model(), &item).into_iter().collect();
    let pairs: Vec<(&str, &str)> = used.iter().map(|(c, f)| (c.as_str(), f.as_str())).collect();
    assert_eq!(
        pairs,
        [
            ("customers", "name"),
            ("customers", "parent"),
            ("invoice-lines", "customer"),
            ("invoice-lines", "invoice"),
            ("invoice-lines", "qty"),
            ("invoices", "customer"),
            ("invoices", "paid"),
        ]
    );
}

fn grid(columns: usize, rows: Value) -> Value {
    json!({"type": "grid", "columns": vec![json!({"fr": 1}); columns], "rows": rows})
}

fn row_of(cells: &[(u64, u64)]) -> Value {
    let cells: Vec<Value> = cells
        .iter()
        .map(|(across, down)| json!({"blocks": [], "colSpan": across, "rowSpan": down}))
        .collect();
    json!({"cells": cells})
}

/// Spec p6/18 R2: where a grid's cells do not fit, and the reason.
#[test]
fn a_grid_that_does_not_fit_is_refused_at_its_cell() {
    for (rows, at, reason) in [
        (json!([row_of(&[(1, 1)])]), "rows/0/cells", "gap"),
        (json!([row_of(&[])]), "rows/0/cells", "gap"),
        (json!([row_of(&[(3, 1)])]), "rows/0/cells/0", "span"),
        (json!([row_of(&[(1, 2), (1, 1)])]), "rows/0/cells/0", "span"),
        (json!([row_of(&[(1, 1), (1, 1), (1, 1)])]), "rows/0/cells/2", "span"),
        (json!([row_of(&[(2, 2)]), row_of(&[(1, 1)])]), "rows/1/cells/0", "span"),
    ] {
        let errors = run(&template(json!([grid(2, rows)])));
        assert_eq!(
            one(&errors),
            (format!("/data/attributes/body/0/{at}"), GRID_INVALID.into())
        );
        assert_eq!(errors[0].meta["reason"], json!(reason), "{at}");
    }
    // The first column is free, the second is taken from above.
    let rows = json!([row_of(&[(1, 1), (1, 2), (1, 1)]), row_of(&[(2, 1), (1, 1)])]);
    let errors = run(&template(json!([grid(3, rows)])));
    assert_eq!(
        one(&errors),
        ("/data/attributes/body/0/rows/1/cells/0".into(), GRID_INVALID.into())
    );
    assert_eq!(errors[0].meta["reason"], json!("overlap"));
}

/// Cells that cover `columns` by `rows` exactly: each free place takes the next span that fits.
fn tiled(columns: usize, rows: usize, spans: &[(usize, usize)]) -> Vec<Vec<(u64, u64)>> {
    let mut taken = vec![vec![false; columns]; rows];
    let mut spans = spans.iter().cycle();
    let mut out = vec![Vec::new(); rows];
    for y in 0..rows {
        for x in 0..columns {
            if taken[y][x] {
                continue;
            }
            let (across, down) = spans.next().copied().unwrap();
            let free = taken[y][x..].iter().take_while(|t| !**t).count();
            let (across, down) = (across.min(free), down.min(rows - y));
            for row in &mut taken[y..y + down] {
                row[x..x + across].fill(true);
            }
            out[y].push((across as u64, down as u64));
        }
    }
    out
}

proptest! {
    /// Spec p6/18 R2: cells that cover the columns exactly pass; with one cell less, more or wider
    /// they never do.
    #[test]
    fn grid_cover(
        columns in 1_usize..=24,
        rows in 1_usize..=12,
        spans in prop::collection::vec((1_usize..=6, 1_usize..=4), 1..40),
        at in any::<prop::sample::Index>(),
    ) {
        let cells = tiled(columns, rows, &spans);
        let of = |cells: &[Vec<(u64, u64)>]| grid(columns, cells.iter().map(|r| row_of(r)).collect());
        prop_assert_eq!(uncovered(&of(&cells)), None);
        let places: Vec<(usize, usize)> =
            cells.iter().enumerate().flat_map(|(y, r)| (0..r.len()).map(move |i| (y, i))).collect();
        let (y, i) = places[at.index(places.len())];
        let (mut less, mut more, mut wider, mut taller) = (cells.clone(), cells.clone(), cells.clone(), cells);
        less[y].remove(i);
        more[y].insert(i, (1, 1));
        wider[y][i].0 += 1;
        taller[y][i].1 += 1;
        for wrong in [less, more, wider, taller] {
            prop_assert!(uncovered(&of(&wrong)).is_some(), "{:?}", wrong);
        }
    }
}

/// Spec p6/18 R10: a grid's rows and cells are nodes, and count toward the depth.
#[test]
fn grid_nodes_count() {
    let cell = json!({"blocks": [paragraph(field("number"))]});
    // The grid, two rows, four cells, and a paragraph and an inline in each.
    let item = template(json!([grid(
        2,
        json!([{"cells": [cell, cell]}, {"cells": [cell, cell]}])
    )]));
    let walked = Walked::of(&item);
    assert_eq!((walked.nodes, walked.depth), (15, 5));
    let limits = |max_blocks| Limits {
        max_blocks,
        ..Limits::default()
    };
    assert!(check(&model(), &item, &limits(15), &BTreeMap::new()).is_empty());
    let errors = check(&model(), &item, &limits(14), &BTreeMap::new());
    assert_eq!(one(&errors).1, TOO_COMPLEX);
    let mut deep = json!({"type": "divider"});
    for _ in 0..6 {
        deep = grid(1, json!([{"cells": [{"blocks": [deep]}]}]));
    }
    let errors = run(&template(json!([deep])));
    assert_eq!(errors[0].meta["reason"], json!("depth"), "{:?}", codes(&errors));
}

/// Spec p6/18 R7, R10, R11: what is in a cell is checked at its own pointer, and a checkbox's
/// condition reads the row inside a table, the root record outside one.
#[test]
fn cells_and_checkboxes_are_checked_in_place() {
    let of = |blocks: Value| template(json!([grid(1, json!([{"cells": [{"blocks": blocks}]}]))]));
    let at = "/data/attributes/body/0/rows/0/cells/0/blocks/0";
    let tick = |path: &str, op: &str| json!({"type": "checkbox", "when": {"path": path, "op": op, "value": 1}});
    let table =
        |inline: Value| json!([{"type": "table", "source": "lines", "columns": [{"header": [], "cell": [inline]}]}]);
    for (blocks, pointer, code) in [
        (json!([paragraph(field("nope"))]), "content/0/path", PATH_UNKNOWN),
        (
            json!([paragraph(field("taxId"))]),
            "content/0/path",
            FIELD_NOT_MERGEABLE,
        ),
        (
            json!([paragraph(tick("taxId", "eq"))]),
            "content/0/when/path",
            FIELD_NOT_MERGEABLE,
        ),
        (
            json!([paragraph(tick("nope", "eq"))]),
            "content/0/when/path",
            PATH_UNKNOWN,
        ),
        (
            json!([paragraph(tick("paid", "gt"))]),
            "content/0/when/path",
            CONDITION_INVALID,
        ),
        (table(tick("count", "gt")), "columns/0/cell/0/when/path", PATH_UNKNOWN),
    ] {
        assert_eq!(one(&run(&of(blocks))), (format!("{at}/{pointer}"), code.into()));
    }
    assert!(run(&of(json!([paragraph(tick("count", "gt"))]))).is_empty());
    assert!(run(&of(table(tick("qty", "gt")))).is_empty());
}
