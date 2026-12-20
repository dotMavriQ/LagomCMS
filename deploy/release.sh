#!/usr/bin/env bash
# Tag a release and build its image. The version comes from Cargo.toml, so the git tag,
# the image tag and what the site reports (<meta name="generator">) always agree.
# Bump `version` in Cargo.toml and commit before running this.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
tag="v$version"
engine="${ENGINE:-podman}"

[ -z "$(git status --porcelain)" ] || { echo "The working tree has uncommitted changes." >&2; exit 1; }
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    echo "$tag is already tagged: bump version in Cargo.toml first." >&2
    exit 1
fi

cargo test --release --locked
git tag -a "$tag" -m "LagomCMS $version"
image="${IMAGE:-lagomcms}"
"$engine" build -f deploy/Dockerfile -t "$image:$tag" .
echo "Tagged $tag and built $image:$tag."
