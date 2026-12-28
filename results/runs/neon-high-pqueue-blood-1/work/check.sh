#!/bin/sh
set -eu
cd "$(dirname "$0")"
if grep -rnE '^\s*//' --include='*.blood' --exclude-dir=docs --exclude-dir=.blood . | grep -v 'https\?://'; then
    echo "check: a comment is only allowed when it carries an external URL" >&2
    exit 1
fi
blood check
blood lint
blood test --release
blood build -o ./solution.bin
python3 claim.py
echo "check: everything passed"
