#!/usr/bin/env bash
# Stops a release early that would fail or be wrong: check-version.sh v1.2.3
set -euo pipefail

fail() {
    echo "::error::$1"
    exit 1
}

version=$1
expected=v$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)

[ "${GITHUB_REF:-}" = refs/heads/main ] || fail "Releases are only made from main"
[ "$version" = "$expected" ] || fail "Cargo.toml says $expected, not $version"
tags=$(git ls-remote --tags origin "refs/tags/$version")
[ -z "$tags" ] || fail "$version exists already"
echo "$version can be published"
