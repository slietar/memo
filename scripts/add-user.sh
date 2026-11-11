#!/bin/sh
# Create a Memo user on the server, over SSH. Run this from your own machine.
#
#   scripts/add-user.sh <ssh-host> <username>
#   MEMO_HOST=root@memo.example.com scripts/add-user.sh <username>
#
# Prompts for the password, or reads it from MEMO_PASSWORD if set (sent over
# stdin, so it never appears in a command line). MEMO_REMOTE_DIR is the
# checkout on the server (default: memo, i.e. ~/memo).
set -eu

usage() {
  echo "usage: $0 <ssh-host> <username>   (or set MEMO_HOST and pass only <username>)" >&2
  exit 1
}

case $# in
  1) host="${MEMO_HOST:-}"; user="$1" ;;
  2) host="$1"; user="$2" ;;
  *) usage ;;
esac
[ -n "$host" ] || usage

case "$user" in
  ''|*[!A-Za-z0-9._-]*)
    echo "username may only contain letters, digits, '.', '_' and '-'" >&2
    exit 1 ;;
esac

dir="${MEMO_REMOTE_DIR:-memo}"
remote="cd '$dir' && docker compose exec"

if [ -n "${MEMO_PASSWORD:-}" ]; then
  printf '%s\n' "$MEMO_PASSWORD" | ssh "$host" "$remote -T memo memo-server user add $user"
else
  ssh -t "$host" "$remote memo memo-server user add $user"
fi
