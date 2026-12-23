-- Kn-dev spec p8/35 R7: whether a component draws the page's own frame, so a view opened as a page
-- does not put it inside the implicit one.
ALTER TABLE component ADD COLUMN frames_page boolean;
