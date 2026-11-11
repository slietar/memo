-- SSH deploy key (OpenSSH private key, unencrypted) for ssh:// or
-- git@host:path URLs. Alternative to access_token, which is HTTPS-only.
ALTER TABLE repos ADD COLUMN ssh_private_key TEXT;
ALTER TABLE repos ADD COLUMN ssh_public_key TEXT;
