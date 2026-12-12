-- Sign-in is with GitHub (OAuth) instead of passwords.
--
-- A user is allowed in by GitHub login (`memo-server user add <login>`, or
-- `user github <username> <login>` for an existing account). The first
-- sign-in records the account's numeric id, which then decides: logins can
-- be renamed on GitHub, ids can't.
ALTER TABLE users ADD COLUMN github_login TEXT;
ALTER TABLE users ADD COLUMN github_id    INTEGER;
CREATE UNIQUE INDEX users_github_login ON users(github_login COLLATE NOCASE);
CREATE UNIQUE INDEX users_github_id    ON users(github_id);

ALTER TABLE users DROP COLUMN password_hash;
