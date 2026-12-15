-- Setup's view list hides the views the platform ships until "Show system views" is on. The
-- package loader sets `system_view` on the rows of the platform package; a view a tenant or
-- another package made stays false. Rows already loaded are marked from their provenance.
ALTER TABLE ui_view ADD COLUMN system_view boolean NOT NULL DEFAULT false;
UPDATE ui_view v SET system_view = true
  FROM package_resource r
 WHERE r.tenant_id = v.tenant_id AND r.package_key = 'core'
   AND r.resource_type = 'ui-views' AND r.natural_key = v.name;
