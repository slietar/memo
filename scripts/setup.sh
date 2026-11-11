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
if [ -n "$domain" ]; then
  echo "MEMO_DOMAIN=$domain" > .env
elif [ ! -f .env ]; then
  echo "MEMO_DOMAIN is not set and $dir/.env doesn't exist yet." >&2
  exit 1
fi
echo "--> Using $(cat .env)"
REMOTE
status=$?
set -e
[ "$status" -eq 0 ] || exit "$status"

scripts/update.sh "$host"

echo
echo "Done. Create your first user with:"
echo "  scripts/add-user.sh $host <username>"
