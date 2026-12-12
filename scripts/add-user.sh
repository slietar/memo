#!/bin/sh
# Allow a GitHub account to sign in to Memo, as a new user named after it.
# Runs on the server, over SSH. Run this from your own machine.
#
#   scripts/add-user.sh <ssh-host> <github-login>
#   MEMO_HOST=root@memo.example.com scripts/add-user.sh <github-login>
#
# MEMO_REMOTE_DIR is the checkout on the server (default: memo, i.e. ~/memo).
# To move an existing user to GitHub sign-in instead, run on the server:
#   docker compose exec memo memo-server user github <username> <github-login>
set -eu

usage() {
  echo "usage: $0 <ssh-host> <github-login>   (or set MEMO_HOST and pass only <github-login>)" >&2
  exit 1
}

case $# in
  1) host="${MEMO_HOST:-}"; user="$1" ;;
  2) host="$1"; user="$2" ;;
  *) usage ;;
esac
[ -n "$host" ] || usage

case "$user" in
  ''|-*|*[!A-Za-z0-9-]*)
    echo "a GitHub login may only contain letters, digits and '-'" >&2
    exit 1 ;;
esac

dir="${MEMO_REMOTE_DIR:-memo}"
ssh "$host" "cd '$dir' && docker compose exec -T memo memo-server user add $user"
