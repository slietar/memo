# Memo

Spaced repetition for "information entries" kept as Markdown in Git, reviewed
on your phone through an offline-first PWA.

```
backend/    Rust: Axum + SQLx (SQLite) + gix + fsrs
frontend/   TypeScript + React + Vite, installable PWA
examples/   A sample content repo
```

## How it works

- **Content lives in Git.** Each user points Memo at their own repository.
  Every `*.md` file with YAML front matter and an `id` becomes an entry.
- **Review state lives in the backend DB, never in Git.** It is keyed by the
  entry's `id`, so files can be renamed or moved without losing history.
- **Scheduling is FSRS** (the `fsrs` crate, default parameters for now). Every
  review is kept in `review_log`, which is the input needed to fit per-user
  parameters later.
- **The PWA works offline.** It caches cards due within the next 24 hours in
  IndexedDB, records reviews locally with a client-generated UUID, and uploads
  them when a connection comes back. Replays are idempotent, and the server
  recomputes the schedule.

### Notifications

Memo can send Web Push notifications once enough cards are due. Turn them on
per device in **Settings → Notifications**, and set the threshold there.

- **Backlog threshold.** One ping when the number of due cards reaches N,
  then nothing until it drops below N again (you reviewed), with one more
  nudge a day if the backlog is left alone. Cards rated *Again* count as soon
  as they're back, 10 minutes later.
- **New cards** never count. There is no daily quota: you learn new cards
  when you choose to, on the *New* tab of Review, as many as you like.
- **No ping** during quiet hours (default 22:00 to 08:00 in the device's time
  zone; a crossing at night is delivered when they end) or within 15 minutes
  of a review, so it never interrupts a session.
- The server keeps the schedule, so it decides on its own: a background task
  checks every minute. Its VAPID key is generated on first start and stored in
  the DB; replacing the DB means devices must turn notifications on again.
- iPhone and iPad need Memo added to the Home Screen (iOS 16.4 or later);
  Safari tabs can't receive push.

### Entry format

```markdown
---
id: 7d0c5e2a-canberra        # required, never change it
tags: [geography, oceania]   # optional, list or "a, b"
type: card                   # optional: card | note
---
What is the capital of **Australia**?

???

Canberra.
```

- A **card** has a prompt and a response: either split by a line containing
  only `???`, or given as `prompt:` / `response:` in the front matter.
- Anything else is a **note**: review shows its title, then reveals the full
  rendered Markdown (GFM: tables, code, task lists).
- `suspended: true` keeps an entry out of reviews.
- Every folder of the repo, at any depth, is a **collection**: an entry is
  in the folder it sits in and in every folder above it. Folders can be
  switched off in Library to keep their entries out of reviews (they're on
  by default, including new ones). Switching a folder switches everything
  inside it, and a subfolder can then be switched back on its own: the
  nearest folder with a setting decides. So `geography` off and
  `geography/capitals` on reviews only the capitals. Files at the repo root
  are always included.
- Files without front matter or without an `id` are skipped and listed as
  warnings in Settings (a plain `README.md` is ignored silently).

See [`examples`](examples) for a working sample.

## Defaults chosen for the open questions

- **Read-only.** Memo fetches; it never commits or pushes. Each user's repo is
  mirrored as a bare repo under `data/repos/<user>.git` and files are read
  straight from the object database (no working tree).
- **The repo is on GitHub**, picked in Settings from the repos your GitHub
  account can read, and fetched over HTTPS with the token from your GitHub
  sign-in (see [Sign-in](#sign-in)). The token is stored unencrypted in
  SQLite, so protect the data directory.

## Development

Requirements: Rust (stable), Node 22+.

The sample entries in `examples/` are a Git submodule ([slietar/memo-data](https://github.com/slietar/memo-data)): clone with `git clone --recurse-submodules`, or run `git submodule update --init` in an existing checkout.

```sh
# Backend (http://127.0.0.1:3000)
cd backend
cargo run -- user add <your-github-login>
MEMO_GITHUB_CLIENT_ID=... MEMO_GITHUB_CLIENT_SECRET=... cargo run -- serve

# Frontend (http://localhost:5173, proxies /api to the backend)
cd frontend
npm install
npm run dev
```

The dev server doesn't register the service worker, so notifications can't
be turned on there. Use `MEMO_DEV_SW=1 npm run dev` to try them; `localhost`
counts as a secure origin, so push works on it.

Sign in with GitHub (see [Sign-in](#sign-in) for the OAuth app; for
development, register a second one whose callback URL is
`http://localhost:5173/api/auth/github/callback`), open **Settings**, pick
your repo and press **Save and fetch**.

Tests: `cargo test` in `backend/`. Frontend formatting is Prettier (semicolons on): `npm run format`, or `npm run format:check` in CI.

## Running it for real

```sh
cd frontend && npm ci && npm run build
cd ../backend && cargo build --release
MEMO_DATA_DIR=/var/lib/memo \
  ./target/release/memo-server serve --listen 0.0.0.0:3000 --static-dir ../frontend/dist
```

The one binary serves both the API and the PWA. Put it behind HTTPS (Caddy,
nginx, Tailscale Serve...): service workers and "Add to Home Screen" need a
secure origin.

Configuration (flags or env vars):

| Env var | Default | |
|---|---|---|
| `MEMO_DATA_DIR` | `./data` | SQLite DB and repo mirrors |
| `MEMO_LISTEN` | `127.0.0.1:3000` | |
| `MEMO_STATIC_DIR` | none | Built frontend to serve at `/` |
| `MEMO_SYNC_INTERVAL_MINUTES` | `30` | Background re-sync of every repo, `0` to disable |
| `MEMO_GITHUB_CLIENT_ID` | none | GitHub OAuth app used to sign in (see [Sign-in](#sign-in)) |
| `MEMO_GITHUB_CLIENT_SECRET` | none | Its client secret |
| `MEMO_GITHUB_APP_SLUG` | none | GitHub App only: its URL name, for the "choose repos" link |
| `MEMO_VAPID_SUBJECT` | `https://github.com/slietar/memo` | Contact URL (`mailto:` or `https:`) sent to push services; Apple rejects `localhost` |

User management is from the CLI: `memo-server user add <github-login>`,
`memo-server user github <username> <github-login>`, `memo-server user list`,
and `memo-server sync <user>` to sync one repo by hand.

### Sign-in

Memo has no passwords: you sign in with GitHub. Only GitHub accounts added
with `memo-server user add <github-login>` get in; anyone else is turned
away after GitHub's page. The same sign-in gives Memo the token it uses to
list and fetch your repos.

Use a **GitHub App** (recommended) or an **OAuth app**. GitHub doesn't
review either; it's private to your account.

| | GitHub App | OAuth app |
|---|---|---|
| Repo access | Read-only, only the repos you pick when installing it | Read and write on every repo you can reach (the `repo` scope; GitHub has nothing narrower) |
| Token | Expires after 8 hours, refreshed by Memo | Never expires |

**GitHub App:** **GitHub → Settings → Developer settings → GitHub Apps → New
GitHub App**:

1. *Homepage URL* `https://memo.example.com`, *Callback URL*
   `https://memo.example.com/api/auth/github/callback`. Leave *Expire user
   authorization tokens* on, and *Webhook → Active* off.
2. *Repository permissions → Contents: Read-only* (Metadata: Read-only comes
   with it). No other permissions.
3. *Where can this GitHub App be installed?* **Only on this account.**
4. Create it, generate a client secret, then **Install App** on your
   account and choose the repos Memo may read (you can change them later;
   Settings links there).
5. Set `MEMO_GITHUB_CLIENT_ID` (the *Client ID*, `Iv…`),
   `MEMO_GITHUB_CLIENT_SECRET`, and `MEMO_GITHUB_APP_SLUG` (the app's URL
   name, from `github.com/apps/<slug>`).

**OAuth app:** **GitHub → Settings → Developer settings → OAuth Apps → New
OAuth App**, with the same homepage and callback URLs. Generate a client
secret and set `MEMO_GITHUB_CLIENT_ID` and `MEMO_GITHUB_CLIENT_SECRET`.

The first sign-in records the account's numeric id, so renaming the GitHub
account later doesn't lock you out.

Users created when Memo had passwords keep their data: link each to a
GitHub account with `memo-server user github <username> <github-login>`.
Everyone signs in again once after this version (to give Memo a token that
can read repos). Repos set up with a github.com URL carry over; others have
to be picked again in Settings.

## Docker

The `Dockerfile` builds one image with the server and the built PWA, for `linux/amd64` and `linux/arm64` (Rust is cross-compiled,
so building the arm64 image on an x86 machine doesn't need emulation):

```sh
docker buildx build --platform linux/amd64,linux/arm64 -t ghcr.io/you/memo:latest --push .
# or just for the machine you're on:
docker build -t memo .
```

To deploy on a server with HTTPS, use `compose.yaml`, which runs Memo behind
Caddy. Caddy gets and renews a Let's Encrypt certificate on its own:

```sh
cat > .env <<EOF
MEMO_DOMAIN=memo.example.com
MEMO_GITHUB_CLIENT_ID=...
MEMO_GITHUB_CLIENT_SECRET=...
EOF
docker compose up -d --build
scripts/add-user.sh root@SERVER your-github-login   # from your machine, over SSH
```

The domain's DNS must point at the server, with ports 80 and 443 open. If
the domain is on Cloudflare, either leave the record unproxied (grey cloud) or
set SSL/TLS to *Full (strict)*. The Caddyfile also marks `sw.js` and
`index.html` as `no-cache`, so a CDN never serves a stale app version.

Memo runs as an unprivileged user. Everything that needs to persist (SQLite
DB, repo mirrors) is in the `memo-data` volume.
To update, pull or copy the new code and run `docker compose up -d --build`.

Compiling needs well over 1 GB of RAM. On a small server, build the image on
your own machine and copy it over instead (`--platform` must match the
server; most VPSs are `linux/amd64`):

```sh
docker buildx build --platform linux/amd64 -t memo:latest --load .
docker save memo:latest | gzip | ssh you@server 'gunzip | docker load'
ssh you@server 'cd memo && docker compose up -d'
```

### Deploy scripts

`scripts/` automates the above from your own machine, over SSH. All three read
the same environment variables (handy in a `.envrc`):

| Variable | |
|---|---|
| `MEMO_HOST` | SSH host of the server, e.g. `root@memo.example.com` |
| `MEMO_REMOTE_DIR` | checkout on the server (default `memo`, i.e. `~/memo`) |
| `MEMO_DOMAIN` | public domain, for `setup.sh` |
| `MEMO_GITHUB_CLIENT_ID`, `MEMO_GITHUB_CLIENT_SECRET` | GitHub OAuth app, for `setup.sh` (sent over stdin) |
| `MEMO_PLATFORM` | image platform for `update.sh` (default `linux/amd64`) |

- `scripts/setup.sh`: first-time setup. Installs Docker, clones this repo
  (if the server can't read it, it prints a deploy key to add and exits),
  writes `.env` (domain and GitHub OAuth app), then runs `update.sh`.
- `scripts/update.sh`: builds the image locally, copies it over, `git pull`s
  and restarts. The server never compiles anything.
- `scripts/add-user.sh <github-login>`: lets a GitHub account sign in.

## API

All routes are under `/api` and, except sign-in, need `Authorization: Bearer <token>`.

| Method | Path | |
|---|---|---|
| GET | `/auth/github` | starts GitHub sign-in (browser navigation) |
| GET | `/auth/github/callback` | GitHub's redirect; ends at `/#token=...`, or `/#auth_error=...` |
| POST | `/auth/logout` | |
| GET / PATCH | `/me` | profile, `desired_retention`, notification settings (`notify_enabled`, `notify_threshold`, `quiet_start`, `quiet_end` in minutes, `timezone`) |
| GET / PUT | `/repo` | `{full_name, branch?}`: the GitHub repo (`owner/name`) to read |
| GET | `/github/repos` | `{repos, install_url}`: repos the user's GitHub token can read |
| POST | `/repo/sync` | fetch and re-import now |
| GET | `/collections` | every folder (and the folders above it) with counts, subfolders included, and `enabled` |
| PUT | `/collections/{name}` | `{enabled}`; `name` is the folder path with `/` encoded as `%2F`; clears the settings of folders inside it |
| GET | `/entries?q=&tag=&collection=` | list; `collection` includes its subfolders |
| GET | `/entries/{id}` | one entry and its review state |
| GET | `/review/queue?horizon_hours=24` | due items and every unseen item, each with interval previews |
| POST | `/review/sync` | `{reviews: [{id, entry_id, rating 1-4, reviewed_at}]}` |
| GET | `/stats` | counts |
| GET | `/push/key` | VAPID public key for `pushManager.subscribe` |
| POST | `/push/subscribe` | `PushSubscription.toJSON()` of this device |
| POST | `/push/unsubscribe` | `{endpoint}` |
| POST | `/push/status` | `{endpoint}` → `{this_device, devices}`: is this device registered |
| POST | `/push/test` | notify every device now → `{sent, removed, failed}` |

## Next steps

- Images and other assets referenced from entries (serve blobs from the mirror).
- Webhook endpoint so a push triggers a sync immediately.
- Fit per-user FSRS parameters from `review_log`.
- Encrypting GitHub tokens at rest.
