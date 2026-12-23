#!/bin/sh
# One-command RT-05 check using Node 24 TypeScript (no Python dependencies).
set -eu
cd "$(dirname "$0")/../.."
exec node tools/ts/reference/compare_exchange.ts "$@"
