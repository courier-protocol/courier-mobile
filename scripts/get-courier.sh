#!/bin/sh
# Puts the protocol core of courier.ref beside this repository, where Cargo.toml expects it. An
# existing directory stays as it is. The script says if its commit is a different one.
set -eu
cd "$(dirname "$0")/.."
# shellcheck disable=SC2046
set -- $(sed '/^#/d' courier.ref)
if [ -d ../courier ]; then
    head=$(git -C ../courier rev-parse HEAD)
    [ "$head" = "$2" ] || echo "../courier has the commit $head. courier.ref has $2 ($4)." >&2
    exit 0
fi
git init -q ../courier
git -C ../courier fetch -q --depth 1 "$1" "$2"
git -C ../courier checkout -q FETCH_HEAD
echo "../courier: $2 ($4)"
