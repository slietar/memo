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
- Files without front matter or without an `id` are skipped and listed as
  warnings in Settings (a plain `README.md` is ignored silently).

See [`examples/content`](examples/content) for a working sample.

## Defaults chosen for the open questions

- **Read-only.** Memo fetches; it never commits or pushes. Each user's repo is
  mirrored as a bare repo under `data/repos/<user>.git` and files are read
  straight from the object database (no working tree).
- **Private repos use an HTTPS access token**, entered in Settings and sent as
  the password for user `x-access-token`. On GitHub, use a fine-grained token
  with *Contents: read-only* on that one repo. Tokens are stored in plaintext
  in SQLite, so protect the data directory. SSH deploy keys are not supported
  yet.

## Development

Requirements: Rust (stable), Node 22+.

```sh
# Backend (http://127.0.0.1:3000)
cd backend
MEMO_PASSWORD=change-me cargo run -- user add simon
cargo run -- serve

# Frontend (http://localhost:5173, proxies /api to the backend)
cd frontend
npm install
npm run dev
```

Sign in, open **Settings**, enter your repo URL (and a token if it's private),
and press **Save and sync**.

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

User management is from the CLI: `memo-server user add|passwd|list`, and
`memo-server sync <user>` to sync one repo by hand.

## API

All routes are under `/api` and, except login, need `Authorization: Bearer <token>`.

| Method | Path | |
|---|---|---|
| POST | `/auth/login` | `{username, password}` → `{token}` |
| POST | `/auth/logout` | |
| GET / PATCH | `/me` | profile, `desired_retention`, `new_per_day` |
| GET / PUT | `/repo` | `{url, branch?, access_token?}`; omit the token to keep it, `null` removes it |
| POST | `/repo/sync` | fetch and re-import now |
| GET | `/entries?q=&tag=` | list |
| GET | `/entries/{id}` | one entry and its review state |
| GET | `/review/queue?horizon_hours=24&day_start=` | due and new items, each with interval previews |
| POST | `/review/sync` | `{reviews: [{id, entry_id, rating 1-4, reviewed_at}]}` |
| GET | `/stats` | counts |

## Next steps

- Images and other assets referenced from entries (serve blobs from the mirror).
- Webhook endpoint so a push triggers a sync immediately.
- Fit per-user FSRS parameters from `review_log`.
- SSH deploy keys, and encrypting tokens at rest.
