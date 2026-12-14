-- Kelta Next core schema 0170 (kn-dev spec p9/07 R28, R30): a setting definition says whether a
-- node admin writes its `org-node` values (`node_admin_editable`), and which list setting holds
-- the choices a node admin may pick for it at a node (`node_admin_choices`). The definition check
-- (`core_settings::definitions::node_admin_problems`) keeps both to org-node, non-protected,
-- non-quota definitions; the CHECK below keeps the second to a marked row.
ALTER TABLE setting_definition ADD COLUMN node_admin_editable boolean NOT NULL DEFAULT false;
ALTER TABLE setting_definition ADD COLUMN node_admin_choices text;
ALTER TABLE setting_definition ADD CONSTRAINT setting_definition_node_admin_choices_marked
    CHECK (node_admin_choices IS NULL OR node_admin_editable);
