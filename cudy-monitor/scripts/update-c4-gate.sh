#!/bin/sh
# CUDY_MONITOR_SIGNED_UPDATE_GATE_V1
# Initial trusted migration candidate only: the old binary-only updater must
# never be retained after C4 activation. An integrated signed channel must
# replace this gate before providing repeatable browser OTA.
set -eu
case "${1:---check}" in
  --check|--apply|--rollback)
    echo "Signed Monitor Pro OTA is not provisioned. Use the independently verified local migration/recovery instructions; no update was started." >&2
    exit 78 ;;
  *) echo "Unsupported update request" >&2; exit 2 ;;
esac
