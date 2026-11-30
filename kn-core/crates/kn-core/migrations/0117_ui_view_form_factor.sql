-- Kn-dev spec p8/02 W3: a view of area app may be a watch view, drawn only by the Apple Watch
-- companion. R8 checks a watch view's nodes against `watch` instead of the required renderers.
ALTER TABLE ui_view ADD COLUMN form_factor text NOT NULL DEFAULT 'standard'
    CHECK (form_factor IN ('standard', 'watch'));
