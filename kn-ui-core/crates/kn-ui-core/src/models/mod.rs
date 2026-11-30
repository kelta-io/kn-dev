//! The pure control models (kn-dev spec p2/46 R25, R48): what a key's widget derives from its
//! props and data, each checked on its shared vectors in kn-protocol `ui/conformance/<control>/`.

pub(crate) mod blocks;
pub(crate) mod chart;
pub(crate) mod chart_axes;
pub(crate) mod dashboard;
pub(crate) mod data_table;
pub(crate) mod date_range;
pub(crate) mod favorites;
pub(crate) mod html_document;
pub(crate) mod image;
pub(crate) mod interval_tree;
pub(crate) mod layout;
pub(crate) mod map;
pub(crate) mod menu_tree;
pub(crate) mod module_call;
pub(crate) mod module_route_button;
pub(crate) mod own_setting;
pub(crate) mod property_list;
pub(crate) mod record_detail;
pub(crate) mod record_form;
pub(crate) mod record_input;
pub(crate) mod record_list;
pub(crate) mod record_list_views;
pub(crate) mod record_page;
pub(crate) mod record_write;
pub(crate) mod row_actions;
pub(crate) mod signature;
pub(crate) mod slider;
pub(crate) mod split_view;
pub(crate) mod stage_path;
pub(crate) mod stat;
pub(crate) mod tag_input;
pub(crate) mod timeline;
pub(crate) mod tree;
pub(crate) mod tree_block;
pub(crate) mod upload_button;
pub(crate) mod value_input;
pub(crate) mod wizard;

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::Value;

    /// The `cases` of a kn-protocol `ui/conformance/` vector file.
    pub(crate) fn vectors(name: &str) -> Vec<Value> {
        let path = format!(
            "{}/../../../kn-protocol/ui/conformance/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
        let file: Value =
            serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}"));
        file["cases"].as_array().cloned().unwrap_or_default()
    }
}
