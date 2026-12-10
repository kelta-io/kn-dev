-- Kn-dev spec ops/db-query-load A1: search coverage's `OTHER_CONFIG` seeks to a field's rows of
-- one collection and reads `config` from the index (A2's two ranges), instead of walking every row
-- of the collection through the unique key. `ix_search_document_field` stays: the search query
-- walks it across collections (spec p2/32 §9.6).
CREATE INDEX ix_search_document_config ON kn_data.search_document (tenant_id, collection_id, field_id, config);
