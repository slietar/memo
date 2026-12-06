-- Every folder is a collection now, not only top-level ones: an entry's
-- collection is the full directory it is in (`geography/capitals`).
-- rtrim with every character of the path but '/' strips the file name.
UPDATE entries
SET collection = nullif(rtrim(rtrim(path, replace(path, '/', '')), '/'), '');

-- Any folder can be switched on or off. The nearest folder with a setting
-- (the entry's own, then its parent's, and so on) decides; with none, it's
-- on. Only settings that differ from what the folder would inherit are kept.
CREATE TABLE collection_settings (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name    TEXT    NOT NULL,
    enabled INTEGER NOT NULL,
    PRIMARY KEY (user_id, name)
);
INSERT INTO collection_settings (user_id, name, enabled)
SELECT user_id, name, 0 FROM disabled_collections;
DROP TABLE disabled_collections;
