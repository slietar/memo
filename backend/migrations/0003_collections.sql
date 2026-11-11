-- A collection is a top-level directory of the content repo. Entries at the
-- repo root have no collection and are always included.
ALTER TABLE entries ADD COLUMN collection TEXT;
UPDATE entries
SET collection = CASE WHEN instr(path, '/') > 0 THEN substr(path, 1, instr(path, '/') - 1) END;
CREATE INDEX entries_collection ON entries(user_id, collection);

-- Collections are enabled unless listed here, so new folders show up in
-- reviews without any action.
CREATE TABLE disabled_collections (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name    TEXT    NOT NULL,
    PRIMARY KEY (user_id, name)
);
