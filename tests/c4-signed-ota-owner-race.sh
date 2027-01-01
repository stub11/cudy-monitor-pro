#!/bin/sh
# Use exact shared temp fixture, then simulate external package ownership
# change between initial preflight and locked activation. No real router/opkg.
set -eu
MONITOR_FIXTURE_SETUP_ONLY=1
. "$(dirname "$0")/signed-standalone-repeatable-ota.sh"
make_inbox 1.2.31 1.2.32
: > "$TRACE"; : > "$HTTP_TRACE"
TEST_FAILURE=claim_after_health
invoke 1 'Recovery required: retained journal and lock' --apply 1.2.32
[ -f "$R/claim-owner" ] && [ ! -s "$TRACE" ] && version_is 1.2.31
[ -e "$STATE/pending" ] && [ -e "$M/.update-lock" ]
[ -f "$R/opt/var/run/cudy-monitor-pro.pid" ]
echo 'PASS signed update refuses late external IPK ownership after initial health; no stop, no installed binary/support replacement, retains journal'
