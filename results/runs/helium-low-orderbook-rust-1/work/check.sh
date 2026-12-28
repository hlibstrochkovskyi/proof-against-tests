#!/bin/sh
set -eu
cd "$(dirname "$0")"
if grep -rnE '^\s*(//|/\*)' src tests --include='*.rs' | grep -v 'https\?://'; then
    echo "check: a comment is only allowed when it carries an external URL" >&2
    exit 1
fi
cargo fmt --check
cargo clippy --quiet --all-targets -- -D warnings
cargo test --quiet
cargo build --quiet --release
cp target/release/solution ./solution.bin
python3 claim.py
echo "check: everything passed"
