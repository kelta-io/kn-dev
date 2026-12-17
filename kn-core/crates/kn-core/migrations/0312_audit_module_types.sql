-- Kn-dev spec p10/19 R16: an audit type a module install defines through the port `kn-core.audit`
-- (`define`) is the module's: only it records rows of the type (`record`), and a tenant's own
-- `audit-records` route and `audit-custom-types` delete never touch it. A tenant type has no owner.
ALTER TABLE audit_custom_type
    ADD COLUMN owner_module text CHECK (owner_module ~ '^[a-z][a-z0-9-]{0,62}$');
