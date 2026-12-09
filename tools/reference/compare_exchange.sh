#!/bin/sh
# One-command RT-05 check; all Python dependencies live in a disposable venv.
set -eu
cd "$(dirname "$0")/../.."
rt05_venv=$(mktemp -d "${TMPDIR:-/tmp}/rustytak-rt05-venv.XXXXXX")
trap 'rm -rf "$rt05_venv"' EXIT HUP INT TERM
python3 -m venv "$rt05_venv"
"$rt05_venv/bin/python" -m pip install -r tools/reference/requirements.txt
"$rt05_venv/bin/python" -B tools/reference/compare_exchange.py "$@"
