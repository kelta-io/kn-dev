-- Kelta Next core schema 0084 (kn-dev spec p4/12 C32): a collection only its module writes.
--
-- `collection.writable_by` is the `collections` attribute `writableBy`. `module`: only the install
-- principals of the module whose package created the collection (its `package_resource` row,
-- `module:<id>`) may create, edit or delete its records; every other caller's object grant is
-- clamped to read when the tenant's bundle compiles. Null: the grants decide, as before. Only a
-- module's package apply sets or clears it.

ALTER TABLE collection ADD COLUMN writable_by text CHECK (writable_by IN ('module'));

-- Kn-dev spec p4/12 C19: a module route's declared answer (`{"kind": "redirect", "hosts": […]}`),
-- beside its derived route. The edge's route carries none: core alone reads the module's answer.
ALTER TABLE tenant_module_route ADD COLUMN answer jsonb CHECK (answer IS NULL OR jsonb_typeof(answer) = 'object');
