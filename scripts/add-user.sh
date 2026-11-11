#!/bin/sh
# Create a Memo user in the running Docker Compose deployment.
#
#   scripts/add-user.sh <username>
#
# Prompts for the password, or reads it from MEMO_PASSWORD if set.
set -eu

if [ $# -ne 1 ]; then
  echo "usage: $0 <username>" >&2
  exit 1
fi

cd "$(dirname "$0")/.."

if [ -n "${MEMO_PASSWORD:-}" ]; then
  docker compose exec -T -e MEMO_PASSWORD memo memo-server user add "$1"
else
  docker compose exec memo memo-server user add "$1"
fi
