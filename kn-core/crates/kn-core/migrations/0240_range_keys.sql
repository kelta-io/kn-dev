-- Range keys (kn-dev spec p2/48): a collection gains `rangeKeys`, the items whose records may not
-- cover overlapping dates, each an exclusion constraint on the tenant table. An exclusion
-- constraint on `(tenant_id, <key columns>, daterange(...))` needs the btree_gist operator classes
-- (R8). The database init script creates the extension too; `migrate` runs as kn_platform, the
-- database owner, and btree_gist is a trusted extension, so it needs no superuser. A server
-- without the contrib package fails here, and `migrate`'s extension check named it first.
CREATE EXTENSION IF NOT EXISTS btree_gist;

ALTER TABLE collection
    ADD COLUMN range_keys jsonb NOT NULL DEFAULT '[]'::jsonb;
