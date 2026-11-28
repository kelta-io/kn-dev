-- Kelta Next core schema 0112 (kn-dev spec p2/42 C4): `hierarchical` on a self lookup turns on
-- the tree operators (`ancestorsOf`, `descendantOf`), the cycle check on its writes and the
-- `tree` renderer.
ALTER TABLE field
    ADD COLUMN hierarchical boolean NOT NULL DEFAULT false;
