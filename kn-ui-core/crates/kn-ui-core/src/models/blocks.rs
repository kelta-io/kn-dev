//! Blocks with their own reads (kn-dev spec p2/46 R25): the keys whose model the core keeps from
//! requests of their own, not from a view source. Each mounted node starts its reads once
//! (`Controller::mount_blocks`), its answers come back by node and step, and its events are the
//! core's. A block's requests go through egress (R44), so a refused path emits nothing.

use serde_json::{Map, Value};

use crate::controller::{Controller, Env};
use crate::io::{Io, Reply};
use crate::models::{
    activity, defined_values, draft_grid, favorites, home_reports, image, inbox, interval_tree,
    layout, map, menu_tree, module_route_button, org_node_usage, pivot, record_composer,
    record_detail, record_form, record_input, record_links, record_list, record_page, record_pager,
    record_reports, related_record, report_ask, report_block, report_page, row_actions, signature,
    split_view, stage_path, timeline, tree_block, upload_button, value_input, wizard,
};

/// Whether `key` keeps a model from requests of its own (reads, or a flow such as an upload).
pub(crate) fn has_reads(key: &str) -> bool {
    matches!(
        key,
        "kn.favorite-toggle"
            | "kn.menu-tree"
            | "kn.record-list"
            | "kn.tree"
            | "kn.upload-button"
            | "kn.record-detail"
            | "kn.record-field"
            | "kn.record-header"
            | "kn.record-section"
            | "kn.related-list"
            | "kn.record-form"
            | "kn.record-control"
            | record_form::FILE_INPUT_KEY
            | "kn.record-input"
            | "kn.data-table"
            | "kn.module-route-button"
            | "kn.chart"
            | signature::KEY
            // kn-dev spec p2/45: an attachment's links, the map's view and its location.
            | image::KEY
            | defined_values::KEY
            | map::KEY
            // Spec p2/45: the wizard's submit run, the split view's `ui.layout.split` write.
            | "kn.wizard"
            | "kn.split-view"
            | "kn.tabs"
            | "kn.tab"
            | "kn.accordion"
            | "kn.accordion-item"
            | "kn.alert"
            | "kn.card"
            // Kn-dev spec p8/36 R36: a stat's label may be a link.
            | "kn.stat"
            | "kn.stage-path"
            | "kn.timeline"
            // Kn-dev spec p8/25: the record page's composer.
            | record_composer::KEY
            // Kn-dev spec p8/31: a timeline with `move` reads definitions and writes.
            | interval_tree::KEY
            // Kn-dev spec p8/30: Previous and Next over a list.
            | record_pager::KEY
            // Kn-dev spec p8/29: the referenced record's card or chip.
            | related_record::KEY
            // Kn-dev spec p9/13 R10: a node's usage and health.
            | org_node_usage::KEY
            // Kn-dev spec p11/02: a saved report's page, and its pivots.
            | report_page::KEY
            | pivot::KEY
            // Kn-dev spec p11/07: a report on another page.
            | report_block::KEY
            | record_reports::KEY
            | home_reports::KEY
            // Kn-dev spec p11/03 R40: the library's question.
            | report_ask::KEY
            // Kn-dev spec p8/27: the home page's recents, favorites and inbox.
            | record_links::RECENT
            | record_links::FAVORITES
            | inbox::KEY
    ) || value_input::KEYS.contains(&key)
}

/// The block's model members.
pub(crate) fn block_model(
    controller: &Controller,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    env: &Env<'_>,
) -> Value {
    match key {
        "kn.favorite-toggle" => favorites::model(controller, node, props, env),
        "kn.menu-tree" => menu_tree::model(controller, node),
        "kn.record-list" => record_list::model(controller, node, props, env),
        "kn.tree" => tree_block::model(controller, node, props),
        "kn.upload-button" => upload_button::model(controller, node, props, env),
        "kn.record-detail" => record_detail::model(controller, node, props, env),
        "kn.record-field" => record_page::field_model(controller, node, props, env),
        "kn.record-header" => record_page::header_model(controller, node, props, env),
        "kn.record-section" => record_page::section_model(controller, node, props, env),
        "kn.related-list" => match draft_grid::form_of(controller, node) {
            Some(form) => draft_grid::model(controller, env, node, props, &form),
            None => record_page::related_list_model(controller, node, props, env),
        },
        "kn.record-form" => record_form::model(controller, node, props, env),
        "kn.record-control" | record_form::FILE_INPUT_KEY => {
            record_form::control(controller, node, props, env)
        }
        "kn.record-input" => record_input::model(controller, node, props, env),
        "kn.module-route-button" => module_route_button::model(controller, node, props, env),
        key if value_input::KEYS.contains(&key) => {
            value_input::model(controller, node, key, props, env)
        }
        signature::KEY => signature::model(controller, node, props, env),
        image::KEY => image::model(controller, node, props, env),
        defined_values::KEY => defined_values::model(controller, node, props, env),
        map::KEY => map::model(controller, node, props, env),
        "kn.wizard" => wizard::model(controller, node, env),
        "kn.split-view" => split_view::model(controller, node, props, env),
        "kn.stage-path" => stage_path::model(controller, node, props, env),
        "kn.timeline" => timeline::model(controller, node, props, env),
        record_composer::KEY => record_composer::model(controller, node, props, env),
        related_record::KEY => related_record::model(controller, node, props, env),
        record_pager::KEY => record_pager::model(controller, node, props, env),
        org_node_usage::KEY => org_node_usage::model(controller, node, props, env),
        report_page::KEY => report_page::model(controller, node, env),
        report_ask::KEY => report_ask::model(controller, node, env),
        report_block::KEY => report_block::model(controller, node, props, env),
        record_reports::KEY => record_reports::model(controller, node, env),
        home_reports::KEY => home_reports::model(controller, node, env),
        pivot::KEY => pivot::model(controller, node, props, env),
        key if record_links::is_key(key) => record_links::model(controller, node, key, env),
        inbox::KEY => inbox::model(controller, node, props, env),
        // Its model is drawn from its source (`project::draw_model`).
        interval_tree::KEY => Value::Null,
        // Its row actions join the source's model (`row_actions::with_row_actions`).
        _ => layout::model(controller, node, key, props, env).unwrap_or(Value::Null),
    }
}

/// Whether a block reads again from the start when its props change, or on `$retry` after its
/// read failed: the blocks whose reads its props name.
pub(crate) fn restarts(key: &str) -> bool {
    matches!(
        key,
        "kn.favorite-toggle"
            | "kn.menu-tree"
            | "kn.record-list"
            | "kn.tree"
            | "kn.record-detail"
            | "kn.related-list"
            | "kn.record-form"
            | "kn.record-input"
            | record_composer::KEY
            | related_record::KEY
            | image::KEY
            | "kn.stage-path"
            | org_node_usage::KEY
            | record_links::RECENT
            | record_links::FAVORITES
            | inbox::KEY
            | report_block::KEY
            | home_reports::KEY
    )
}

/// Whether `event` of a `key` block is one the core raises itself, so never a renderer's input
/// (kn-dev spec p8/16 R21: `kn.record-form`'s `saved`).
pub(crate) fn core_raised(key: &str, event: &str) -> bool {
    key == record_form::KEY && event == record_form::SAVED
}

/// Whether a change of a block's props from `before` to `after` starts it again: a record form's
/// bound starting values are read when a create starts, so their change alone does not (kn-dev
/// spec p8/16 R26).
pub(crate) fn restarts_on(
    key: &str,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> bool {
    // Kn-dev spec p8/36 R22: joining or leaving the split changes only the list's `selectState`.
    let split = |props: &Map<String, Value>| {
        props.get("selectState").and_then(Value::as_str) == Some(crate::controller::split::SPLIT)
    };
    if key == "kn.record-list" && split(before) != split(after) {
        let plain = |props: &Map<String, Value>| {
            let mut props = props.clone();
            props.remove("selectState");
            props
        };
        return plain(before) != plain(after);
    }
    restarts(key)
        && before != after
        && (key != record_form::KEY
            || record_form::without_values(before) != record_form::without_values(after))
}

/// A newly shown block's first reads.
pub(crate) fn start(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
) {
    match key {
        "kn.favorite-toggle" => favorites::start(controller, io, env, node, props),
        "kn.menu-tree" => menu_tree::start(controller, io, node, props),
        "kn.record-list" => record_list::start(controller, io, env, node, props),
        "kn.tree" => tree_block::start(controller, io, env, node, props),
        "kn.record-detail" => record_detail::start(controller, io, env, node, props),
        "kn.related-list" if draft_grid::form_of(controller, node).is_some() => {
            draft_grid::start(controller, io, env, node, props);
        }
        "kn.related-list" => record_page::related_start(controller, io, env, node, props),
        "kn.record-form" => record_form::start(controller, io, env, node, props),
        "kn.record-input" => record_input::start(controller, io, node, props),
        key if value_input::KEYS.contains(&key) => {
            value_input::start(controller, io, env, node, key, props);
        }
        signature::KEY => signature::start(controller, io, env, node, props),
        "kn.stage-path" => stage_path::start(controller, io, env, node, props),
        org_node_usage::KEY => org_node_usage::start(controller, io, env, node, props),
        report_page::KEY => report_page::start(controller, io, env, node),
        report_ask::KEY => report_ask::start(controller, io, node),
        report_block::KEY => report_block::start(controller, io, node),
        home_reports::KEY => home_reports::start(controller, io, node),
        "kn.timeline" => activity::start(controller, io, env, node),
        record_composer::KEY => record_composer::start(controller, io, env, node, props),
        related_record::KEY => related_record::start(controller, io, env, node, props),
        key if record_links::is_key(key) => record_links::start(controller, io, env, node, key),
        inbox::KEY => inbox::start(controller, io, env, node, props),
        interval_tree::KEY => interval_tree::start(controller, io, node, props),
        _ => {}
    }
}

/// A block's answer.
pub(crate) fn answered(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    step: &str,
    reply: &Reply,
) {
    match key {
        "kn.favorite-toggle" => favorites::answered(controller, io, env, node, step, reply),
        "kn.menu-tree" => menu_tree::answered(controller, io, env, node, step, reply),
        "kn.record-list" => record_list::answered(controller, io, env, node, step, reply),
        "kn.tree" => tree_block::answered(controller, io, env, node, step, reply),
        "kn.upload-button" => upload_button::answered(controller, io, env, node, step, reply),
        "kn.record-detail" => record_detail::answered(controller, io, env, node, step, reply),
        "kn.record-section" => record_page::section_answered(controller, io, node, step, reply),
        "kn.related-list" if draft_grid::form_of(controller, node).is_some() => {
            draft_grid::answered(controller, io, node, step, reply);
        }
        "kn.related-list" => {
            record_page::related_list_answered(controller, io, env, node, step, reply);
        }
        "kn.record-form" => record_form::answered(controller, io, env, node, step, reply),
        "kn.record-input" => record_input::answered(controller, io, node, step, reply),
        "kn.data-table" => row_actions::answered(controller, io, env, node, step, reply),
        "kn.module-route-button" => {
            module_route_button::answered(controller, io, env, node, step, reply);
        }
        key if value_input::KEYS.contains(&key) => {
            value_input::answered(controller, io, node, key, step, reply);
        }
        signature::KEY => signature::answered(controller, io, env, node, step, reply),
        image::KEY => image::answered(controller, io, env, node, step, reply),
        "kn.split-view" => split_view::answered(controller, io, node, step, reply),
        "kn.stage-path" => stage_path::answered(controller, io, env, node, step, reply),
        org_node_usage::KEY => org_node_usage::answered(controller, io, node, step, reply),
        report_page::KEY => report_page::answered(controller, io, env, node, step, reply),
        report_ask::KEY => report_ask::block_answered(controller, io, env, node, step, reply),
        record_reports::KEY => record_reports::answered(controller, io, env, node, step, reply),
        home_reports::KEY => home_reports::answered(controller, io, env, node, step, reply),
        "kn.timeline" => activity::answered(controller, io, env, node, step, reply),
        record_composer::KEY => {
            record_composer::answered(controller, io, env, node, step, reply);
        }
        key if record_links::is_key(key) => {
            record_links::answered(controller, io, env, node, key, step, reply);
        }
        inbox::KEY => inbox::answered(controller, io, env, node, step, reply),
        interval_tree::KEY => interval_tree::answered(controller, io, env, node, step, reply),
        _ => layout::answered(controller, io, env, node, key, step, reply),
    }
}

/// A shared catalog the block waited on answered.
pub(crate) fn resume(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
) {
    let props = controller.block_props(node).cloned().unwrap_or_default();
    match key {
        "kn.record-list" => record_list::resume(controller, io, env, node, &props),
        "kn.record-detail" => {
            record_detail::resume(controller, io, env, node, &props);
            record_page::related_resume(controller, io, env, node);
        }
        "kn.related-list" if draft_grid::form_of(controller, node).is_some() => {
            draft_grid::resume(controller, io, env, node);
        }
        "kn.related-list" => record_page::related_schema_resume(controller, io, env, node),
        "kn.record-form" => record_form::resume(controller, io, env, node, &props),
        "kn.stage-path" => stage_path::resume(controller, io, env, node, &props),
        "kn.tree" => tree_block::resume(controller, io, env, node),
        "kn.timeline" => activity::advance(controller, io, env, node),
        record_composer::KEY => record_composer::resume(controller, io, env, node, &props),
        related_record::KEY => related_record::resume(controller, io, env, node),
        key if record_links::is_key(key) => record_links::resume(controller, io, env, node),
        interval_tree::KEY => interval_tree::resume(controller, io, env, node, &props),
        _ => {}
    }
}

/// A collection the block holds changed (R40).
pub(crate) fn changed(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    collection: &str,
    record: Option<&str>,
) {
    match key {
        "kn.tree" => tree_block::changed(controller, io, env, node, collection, record),
        "kn.record-list" => record_list::changed(controller, io, env, node, collection),
        "kn.record-detail" => record_detail::changed(controller, io, env, node, record),
        "kn.related-list" => record_page::related_resume(controller, io, env, node),
        "kn.timeline" => activity::changed(controller, io, node, record),
        key if record_links::is_key(key) => record_links::changed(controller, io, node, collection),
        inbox::KEY => inbox::changed(controller, io, env, node, collection),
        _ => {}
    }
}

/// A block's own timer fired.
pub(crate) fn fired(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    step: &str,
) {
    match key {
        "kn.tree" => tree_block::fired(controller, io, env, node, step),
        "kn.record-list" => record_list::fired(controller, io, env, node, step),
        key if value_input::KEYS.contains(&key) => {
            value_input::fired(controller, io, env, node, key, step)
        }
        image::KEY => image::fired(controller, io, node, step),
        report_page::KEY => report_page::fired(controller, io, env, node, step),
        home_reports::KEY => home_reports::fired(controller, io, node),
        _ => {}
    }
}

/// A block's `files.pick` answer.
pub(crate) fn picked(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    step: &str,
    files: &[Value],
) {
    if key == "kn.upload-button" && step == "pick" {
        upload_button::picked(controller, io, env, node, files);
    }
    if key == record_composer::KEY {
        record_composer::picked(controller, io, env, node, files);
    }
    if key == signature::KEY && step == "ink" {
        signature::rendered(controller, io, env, node, files);
    }
}

/// A block's device port answer (`scanner.scan`, kn-dev spec p2/45 R1).
pub(crate) fn device(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    step: &str,
    value: &Value,
) {
    if key == map::KEY {
        map::device_answered(controller, io, env, node, step, value);
    } else {
        value_input::device(controller, io, env, node, key, step, value);
    }
}

/// A block's event; `true` when the block took it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn event(
    controller: &mut Controller,
    io: &mut Io,
    env: &Env<'_>,
    node: &str,
    key: &str,
    props: &Map<String, Value>,
    name: &str,
    payload: &Value,
) -> bool {
    match key {
        "kn.favorite-toggle" => favorites::event(controller, io, env, node, props, name),
        interval_tree::KEY => interval_tree::event(controller, io, env, node, props, name, payload),
        "kn.menu-tree" => menu_tree::event(controller, io, node, props, name, payload),
        "kn.record-list" => record_list::event(controller, io, env, node, props, name, payload),
        "kn.tree" => tree_block::event(controller, io, env, node, props, name, payload),
        "kn.upload-button" => upload_button::event(controller, io, env, node, props, name),
        "kn.record-detail" => record_detail::event(controller, io, env, node, props, name, payload),
        "kn.record-field" => {
            record_page::field_event(controller, io, env, node, props, name, payload)
        }
        "kn.record-header" => {
            record_page::header_event(controller, io, env, node, props, name, payload)
        }
        "kn.record-section" => {
            record_page::section_event(controller, io, env, node, props, name, payload)
        }
        "kn.related-list" if draft_grid::form_of(controller, node).is_some() => {
            draft_grid::event(controller, io, env, node, props, name, payload)
        }
        "kn.related-list" => {
            record_page::related_list_event(controller, io, env, node, props, name, payload)
        }
        "kn.record-form" => record_form::event(controller, io, env, node, props, name, payload),
        "kn.record-control" | record_form::FILE_INPUT_KEY => {
            record_form::control_event(controller, io, env, node, props, name, payload)
        }
        "kn.record-input" => record_input::event(controller, io, node, props, name, payload),
        "kn.module-route-button" => {
            module_route_button::event(controller, io, env, node, props, name)
        }
        key if value_input::KEYS.contains(&key) => {
            value_input::event(controller, io, env, node, key, props, name, payload)
        }
        signature::KEY => signature::event(controller, io, env, node, props, name, payload),
        image::KEY => image::event(controller, io, env, node, props, name),
        defined_values::KEY => defined_values::event(controller, io, node, props, name, payload),
        map::KEY => map::event(controller, io, env, node, props, name, payload),
        "kn.wizard" => wizard::event(controller, io, env, node, name),
        "kn.split-view" => split_view::event(controller, io, env, node, props, name, payload),
        "kn.chart" if name == "toggleSeries" => {
            let ids: Vec<String> = match crate::project::source_data(
                controller,
                props.get("source"),
            ) {
                crate::models::chart::SourceData::Ready(result) => {
                    crate::models::chart::series_of(result, props, env.time_zone, None)["series"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|one| one["id"].as_str().map(str::to_owned))
                        .collect()
                }
                _ => return true,
            };
            let hidden = crate::models::chart_axes::hidden_of(controller.local(node, "hidden"));
            let id = payload
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(next) = crate::models::chart_axes::toggled(&hidden, &ids, id) {
                let next = Value::Array(next.into_iter().map(Value::from).collect());
                controller.set_local(io, node, "hidden", next);
            }
            true
        }
        "kn.chart" if name == "drill" => {
            crate::models::report_drill::open_point(controller, io, env, props, payload);
            true
        }
        "kn.data-table" => {
            let data = crate::project::source_data(controller, props.get("source"));
            let crate::models::chart::SourceData::Ready(result) = data else {
                return false;
            };
            let rows = crate::models::data_table::rows_of(result).to_vec();
            row_actions::event(controller, io, env, node, props, &rows, name, payload)
        }
        "kn.stage-path" => stage_path::event(controller, io, env, node, props, name, payload),
        "kn.timeline" if props.get("activity") == Some(&Value::Bool(true)) => {
            activity::event(controller, io, env, node, name, payload)
        }
        "kn.timeline" => timeline::event(controller, io, node, props, name, payload),
        record_composer::KEY => {
            record_composer::event(controller, io, env, node, props, name, payload)
        }
        related_record::KEY => related_record::event(controller, io, env, node, props, name),
        record_pager::KEY => record_pager::event(controller, io, env, node, props, name),
        report_page::KEY => report_page::event(controller, io, env, node, name, payload),
        report_ask::KEY => report_ask::event(controller, io, env, node, name, payload),
        record_reports::KEY => record_reports::event(controller, io, env, node, name, payload),
        home_reports::KEY => home_reports::event(controller, io, env, node, name, payload),
        pivot::KEY => pivot::event(controller, io, env, node, props, name, payload),
        org_node_usage::KEY => {
            org_node_usage::event(controller, io, env, node, props, name, payload)
        }
        key if record_links::is_key(key) => {
            record_links::event(controller, io, env, node, key, name, payload)
        }
        inbox::KEY => inbox::event(controller, io, env, node, props, name, payload),
        _ => layout::event(controller, io, env, node, key, props, name, payload),
    }
}
