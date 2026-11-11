#!/bin/sh
# Build the image on this machine, copy it to the server over SSH, and
# restart there. Run from your own machine; the server never compiles.
#
#   scripts/update.sh [ssh-host]
#
# Environment (same as add-user.sh):
#   MEMO_HOST        SSH host, if not given as an argument
#   MEMO_REMOTE_DIR  checkout on the server (default: memo, i.e. ~/memo)
#   MEMO_PLATFORM    image platform (default: linux/amd64)
set -eu

host="${1:-${MEMO_HOST:-}}"
if [ -z "$host" ]; then
  echo "usage: $0 <ssh-host>   (or set MEMO_HOST)" >&2
  exit 1
fi
dir="${MEMO_REMOTE_DIR:-memo}"
platform="${MEMO_PLATFORM:-linux/amd64}"

# Quote an argument for the remote shell (ssh joins arguments with spaces).
q() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }

cd "$(dirname "$0")/.."

echo "==> Building memo:latest for $platform"
docker buildx build --platform "$platform" -t memo:latest --load .

echo "==> Copying the image to $host"
docker save memo:latest | gzip | ssh "$host" 'gunzip | docker load'

echo "==> Restarting on $host"
# -A forwards your SSH agent, so git pull uses your GitHub key.
ssh -A "$host" "sh -s -- $(q "$dir")" <<'REMOTE'
set -eu
cd "$1"
git pull --ff-only
docker compose up -d
docker image prune -f >/dev/null
docker compose ps
REMOTE
