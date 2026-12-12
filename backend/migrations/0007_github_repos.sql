-- The content repo is picked from the user's GitHub account and fetched with
-- the GitHub token from sign-in, instead of a URL plus a deploy key or a
-- pasted access token.

-- Token from the last GitHub sign-in. A GitHub App's tokens expire after
-- 8 hours and come with a refresh token; an OAuth app's don't expire.
ALTER TABLE users ADD COLUMN github_token            TEXT;
ALTER TABLE users ADD COLUMN github_refresh_token    TEXT;
ALTER TABLE users ADD COLUMN github_token_expires_at TEXT;

-- `owner/name` on github.com, derived from the URL where it can be.
ALTER TABLE repos ADD COLUMN full_name TEXT;
UPDATE repos SET full_name = CASE
    WHEN url LIKE 'git@github.com:%'       THEN substr(url, 16)
    WHEN url LIKE 'ssh://git@github.com/%' THEN substr(url, 22)
    WHEN url LIKE 'https://github.com/%'   THEN substr(url, 20)
END;
UPDATE repos SET full_name = rtrim(full_name, '/');
UPDATE repos SET full_name = substr(full_name, 1, length(full_name) - 4)
WHERE full_name LIKE '%.git';
-- Anything else (another host) has to be picked again. Entries and review
-- state are kept: they are keyed by user and entry id, not by repo.
-- Exactly `owner/name`: not `owner`, and not `owner/name/tree/main`.
DELETE FROM repos
WHERE full_name IS NULL
   OR full_name NOT LIKE '%_/_%'
   OR instr(substr(full_name, instr(full_name, '/') + 1), '/') > 0;

ALTER TABLE repos DROP COLUMN url;
ALTER TABLE repos DROP COLUMN access_token;
ALTER TABLE repos DROP COLUMN ssh_private_key;
ALTER TABLE repos DROP COLUMN ssh_public_key;
