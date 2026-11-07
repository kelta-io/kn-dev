-- Spec p2/41 R6, C7: a permission opens setup only when the catalog marks it setup-grade.
ALTER TABLE permission ADD COLUMN setup_grade boolean NOT NULL DEFAULT false;
-- Spec p2/41 R16, C7: the permission an author must hold to place a component or record action.
ALTER TABLE component ADD COLUMN author_permission text;
