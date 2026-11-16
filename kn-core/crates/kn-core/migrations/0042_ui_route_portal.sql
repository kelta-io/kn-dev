-- Spec p2/33 R19: the area `portal`.
ALTER TABLE ui_route DROP CONSTRAINT ui_route_area_check;
ALTER TABLE ui_route ADD CONSTRAINT ui_route_area_check CHECK (area IN ('setup', 'app', 'portal'));
