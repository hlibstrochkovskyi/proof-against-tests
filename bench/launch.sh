#!/bin/sh
# Starts bench.run as a user service, so it survives the terminal: ./bench/launch.sh --jobs 2
set -eu
cd "$(dirname "$0")/.."
log="$HOME/.cache/verify-bench/limit.log"
systemctl --user is-active -q bench-limit || systemd-run --user --unit=bench-limit --collect --working-directory="$PWD" \
    -p StandardOutput=append:"$log" -p StandardError=append:"$log" python3 -u -m bench.limit
systemd-run --user --unit=verify-bench --collect --working-directory="$PWD" \
    --setenv=PATH="$PATH" --setenv=PYTHONUNBUFFERED=1 \
    -p StandardOutput=append:"$HOME/.cache/verify-bench/bench.log" -p StandardError=append:"$HOME/.cache/verify-bench/bench.log" \
    python3 -m bench.run "$@"
