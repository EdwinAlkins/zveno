-- T03 · Les segments antérieurs n'ont pas de fin mesurée.
ALTER TABLE segments ADD COLUMN end_ms INTEGER CHECK (end_ms IS NULL OR end_ms > start_ms);
