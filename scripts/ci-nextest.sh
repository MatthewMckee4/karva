#!/usr/bin/env bash
# Keep the full test log and report retries even when another test failed.
set -euo pipefail

log="$RUNNER_TEMP/nextest.log"
status=0
cargo nextest run --profile ci --color never "$@" 2>&1 | tee "$log" || status=$?

awk '
    /^[[:space:]]*FLAKY [0-9]+\/[0-9]+ +\[/ {
        if (!count++) print "### Tests that passed on retry\n"
        print "    " $0
    }
' "$log" >> "$GITHUB_STEP_SUMMARY"
exit "$status"
