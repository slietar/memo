#!/bin/sh
# First-time setup of a fresh Ubuntu/Debian server, over SSH. Run from your
# own machine:
#
#   MEMO_DOMAIN=memo.example.com scripts/setup.sh [ssh-host]
#
# It installs Docker, clones this repo on the server, writes .env, then runs
# update.sh to build the image here, copy it over and start everything.
# Safe to run again.
#
# Environment (same as the other scripts):
#   MEMO_HOST        SSH host, if not given as an argument
#   MEMO_REMOTE_DIR  checkout on the server (default: memo, i.e. ~/memo)
#   MEMO_DOMAIN      public domain for Caddy (required the first time)
#   MEMO_GITHUB_CLIENT_ID, MEMO_GITHUB_CLIENT_SECRET
#                    GitHub OAuth app used to sign in (required the first
#                    time; sent over stdin, never on a command line)
#   MEMO_GITHUB_APP_SLUG  GitHub App only: its URL name (github.com/apps/<slug>)
#   MEMO_USERS       who can sign in: comma-separated `username=github-login`,
#                    or `github-login` (required the first time)
#   MEMO_REPO        git URL to clone (default: this checkout's origin)
set -eu

host="${1:-${MEMO_HOST:-}}"
if [ -z "$host" ]; then
  echo "usage: MEMO_DOMAIN=memo.example.com $0 <ssh-host>   (or set MEMO_HOST)" >&2
  exit 1
fi
dir="${MEMO_REMOTE_DIR:-memo}"
domain="${MEMO_DOMAIN:-}"

# Quote an argument for the remote shell (ssh joins arguments with spaces).
q() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }

cd "$(dirname "$0")/.."
repo="${MEMO_REPO:-$(git remote get-url origin)}"

echo "==> Preparing $host"
# -A forwards your SSH agent, so the clone uses your GitHub key. Exit code 3
# means the server still can't clone (deploy key needed).
set +e
ssh -A "$host" "sh -s -- $(q "$dir") $(q "$repo") $(q "$domain")" <<'REMOTE'
set -eu
dir="$1"; repo="$2"; domain="$3"

if ! command -v docker >/dev/null 2>&1; then
  echo "--> Installing Docker"
  curl -fsSL https://get.docker.com | sh
fi

if [ ! -d "$dir/.git" ]; then
  echo "--> Cloning $repo"
  if ! GIT_SSH_COMMAND="ssh -o StrictHostKeyChecking=accept-new -o BatchMode=yes" \
      git clone "$repo" "$dir"; then
    mkdir -p ~/.ssh && chmod 700 ~/.ssh
    [ -f ~/.ssh/id_ed25519 ] || ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/id_ed25519 -C "memo-server"
    echo
    echo "This server can't read $repo yet. Add this public key to the repo"
    echo "on GitHub (Settings > Deploy keys, read-only), then run setup.sh again:"
    echo
    cat ~/.ssh/id_ed25519.pub
    exit 3
  fi
fi

cd "$dir"
umask 077
if [ -n "$domain" ]; then
  { grep -v '^MEMO_DOMAIN=' .env 2>/dev/null || true; echo "MEMO_DOMAIN=$domain"; } > .env.tmp
  chmod 600 .env.tmp && mv .env.tmp .env
elif [ ! -f .env ]; then
  echo "MEMO_DOMAIN is not set and $dir/.env doesn't exist yet." >&2
  exit 1
fi
REMOTE
status=$?
set -e
[ "$status" -eq 0 ] || exit "$status"

if [ -n "${MEMO_GITHUB_CLIENT_ID:-}" ] && [ -n "${MEMO_GITHUB_CLIENT_SECRET:-}" ]; then
  # An empty slug keeps the one already in .env (it isn't secret, and an
  # OAuth app has none).
  printf '%s\n%s\n%s\n' "$MEMO_GITHUB_CLIENT_ID" "$MEMO_GITHUB_CLIENT_SECRET" "${MEMO_GITHUB_APP_SLUG:-}" |
    ssh "$host" "cd $(q "$dir") && umask 077 && read -r id && read -r secret && { read -r slug || true; } &&
      if [ -z \"\$slug\" ]; then slug=\$(sed -n 's/^MEMO_GITHUB_APP_SLUG=//p' .env); fi &&
      { grep -v '^MEMO_GITHUB_' .env || true
        printf 'MEMO_GITHUB_CLIENT_ID=%s\nMEMO_GITHUB_CLIENT_SECRET=%s\nMEMO_GITHUB_APP_SLUG=%s\n' \"\$id\" \"\$secret\" \"\$slug\"; } > .env.tmp &&
      mv .env.tmp .env"
fi
ssh "$host" "cd $(q "$dir") && echo '--> Using:' && sed 's/^\(MEMO_GITHUB_CLIENT_SECRET=\).*/\1(hidden)/' .env"
ssh "$host" "grep -q '^MEMO_GITHUB_CLIENT_SECRET=.' $(q "$dir")/.env" || {
  echo "warning: no GitHub OAuth app in .env, so nobody can sign in. Set" >&2
  echo "MEMO_GITHUB_CLIENT_ID and MEMO_GITHUB_CLIENT_SECRET and run setup.sh again." >&2
}

if [ -n "${MEMO_USERS:-}" ]; then
  printf '%s\n' "$MEMO_USERS" |
    ssh "$host" "cd $(q "$dir") && umask 077 && read -r users &&
      { grep -v '^MEMO_USERS=' .env || true; printf 'MEMO_USERS=%s\n' \"\$users\"; } > .env.tmp &&
      mv .env.tmp .env"
fi
ssh "$host" "grep -q '^MEMO_USERS=.' $(q "$dir")/.env" || {
  echo "warning: no MEMO_USERS in .env, so nobody can sign in. Set it" >&2
  echo "(e.g. MEMO_USERS=your-github-login) and run setup.sh again." >&2
}

scripts/update.sh "$host"
