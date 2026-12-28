#!/bin/sh
# Fetches everything the agents need, because they work without a network.
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)
base=${VERIFY_BENCH_HOME:-$HOME/.cache/verify-bench}
version=0.0.25
mkdir -p "$base/toolchain"

if [ ! -x "$base/toolchain/blood-$version/blood" ]; then
    curl -fL "https://github.com/anomalyco/blood/releases/download/v$version/blood-$version-linux-x86_64.tar.gz" | tar -xz -C "$base/toolchain"
fi
if [ ! -d "$base/blood-src" ]; then
    git -c advice.detachedHead=false clone -q --depth 1 --filter=blob:none --sparse --branch "v$version" https://github.com/anomalyco/blood.git "$base/blood-src"
    git -C "$base/blood-src" sparse-checkout set skills/blood pkg/verify
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp -r "$repo/arms/blood/template" "$work/blood"
(cd "$work/blood" && PATH="$base/toolchain/blood-$version:$PATH" BLOOD_PKG_CACHE="$base/blood-pkgs" XDG_CACHE_HOME="$work/xdg" blood pkg lock)

for arm in rust rust-model; do
    cp -r "$repo/arms/$arm/template" "$work/$arm"
    (cd "$work/$arm" && cargo vendor -q --locked "$base/vendor-$arm" > /dev/null)
done
echo "ready: $base"
