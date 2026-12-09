#!/bin/sh
# Fail unless TAG may be released from the checked-out commit: TAG must be "v"
# followed by the version in Cargo.toml, and main must contain the commit.
# release.yml runs it before building, publish.yml before publishing.
# Usage: scripts/check-release.sh v0.1.8   (main must be fetched: fetch-depth 0)
set -eu

tag=${1:?usage: $0 TAG}
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["package"]["version"])')

if [ "$tag" != "v$version" ]; then
	echo "check-release.sh: tag $tag does not match version $version in Cargo.toml" >&2
	exit 1
fi
if ! git rev-parse --verify --quiet origin/main >/dev/null; then
	echo "check-release.sh: origin/main is missing; check out with fetch-depth: 0" >&2
	exit 1
fi
if ! git merge-base --is-ancestor HEAD origin/main; then
	echo "check-release.sh: $tag is not on main; merge it before releasing" >&2
	exit 1
fi
echo "$tag: matches Cargo.toml and is on main"
