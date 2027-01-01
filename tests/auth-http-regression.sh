#!/bin/bash
# Isolated debug host regression; never execute against a router.
set -euo pipefail
BIN=$(realpath "${1:?debug monitor binary required}")
ROOT=$(mktemp -d "${TMPDIR:-/tmp}/cudy-auth-regression.XXXXXX")
export CUDY_MONITOR_AUTH_FILE="$ROOT/access-token"
export CUDY_MONITOR_BIND=127.0.0.1:18245
export CUDY_MONITOR_SERVICE_ACTIONS=0 CUDY_MONITOR_UPDATE_ACTIONS=0
URL=http://$CUDY_MONITOR_BIND
pid=''
cleanup(){
  if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  # Only the private mktemp workspace, and only named fixture files.
  rm -f "$CUDY_MONITOR_AUTH_FILE" "$CUDY_MONITOR_AUTH_FILE.enabled" "$ROOT/server.log"
  rmdir "$ROOT" 2>/dev/null || true
}
trap cleanup EXIT
start(){
  "$BIN" >"$ROOT/server.log" 2>&1 & pid=$!
  for _ in {1..40}; do curl -fsS "$URL/health" >/dev/null 2>&1 && return 0; sleep 0.1; done
  return 1
}
stop(){ kill "$pid"; wait "$pid" 2>/dev/null || true; pid=''; }
expect(){ local wanted="$1"; shift; local got; got=$(curl -sS -o /dev/null -w '%{http_code}' "$@"); [ "$got" = "$wanted" ] || { printf 'Expected HTTP %s, got %s\n' "$wanted" "$got" >&2; return 1; }; }
start
expect 200 "$URL/api/status"
for path in auth/enable auth/disable service/example/restart services/bulk/stop?confirm=1 update/apply update/rollback packages/remove; do
  expect 403 -X POST -H "Origin: $URL" -H 'X-Monitor-Action: apply' "$URL/api/$path"
done
[ ! -e "$CUDY_MONITOR_AUTH_FILE" ]
KEY=$("$BIN" --enable-auth)
[ "${#KEY}" = 64 ] && [ "$(stat -c '%a' "$CUDY_MONITOR_AUTH_FILE")" = 600 ]
[ -f "$CUDY_MONITOR_AUTH_FILE.enabled" ]
expect 401 "$URL/api/status"
expect 401 -H 'X-Monitor-Token: wrong' "$URL/api/status"
expect 200 -H "X-Monitor-Token: $KEY" "$URL/api/status"
expect 401 -H "X-Monitor-Token: $KEY" -H "X-Monitor-Token: $KEY" "$URL/api/status"
expect 401 -X POST -H "Origin: $URL" -H 'X-Monitor-Action: auth-disable' "$URL/api/auth/disable"
expect 403 -X POST -H 'Origin: http://evil.invalid' -H 'X-Monitor-Action: auth-disable' -H "X-Monitor-Token: $KEY" "$URL/api/auth/disable"
expect 403 -X POST -H "Origin: $URL" -H 'Sec-Fetch-Site: cross-site' -H 'X-Monitor-Action: auth-disable' -H "X-Monitor-Token: $KEY" "$URL/api/auth/disable"
expect 403 -X POST -H "Origin: $URL" -H 'X-Monitor-Action: apply' -H "X-Monitor-Token: $KEY" "$URL/api/update/apply"
expect 403 -X POST -H "Origin: $URL" -H 'X-Monitor-Action: rollback' -H "X-Monitor-Token: $KEY" "$URL/api/update/rollback?current=1.3.1&previous=1.3.0"
expect 403 -X POST -H "Origin: $URL" -H 'X-Monitor-Action: restart' -H "X-Monitor-Token: $KEY" "$URL/api/service/example/restart"
# Any malformed existing file or lost key must lock all protected API routes.
for broken in '' 'invalid'; do printf '%s' "$broken" >"$CUDY_MONITOR_AUTH_FILE"; expect 503 "$URL/api/status"; expect 503 -H "X-Monitor-Token: $KEY" "$URL/api/status"; done
rm -f "$CUDY_MONITOR_AUTH_FILE"
expect 503 "$URL/api/status"
expect 503 -X POST -H "Origin: $URL" -H 'X-Monitor-Action: auth-enable' "$URL/api/auth/enable"
stop; start
expect 503 "$URL/api/status"
curl -fsS "$URL/api/auth/status" | python3 -c 'import json,sys; x=json.load(sys.stdin); assert x["state"]=="invalid" and x["enabled"] is True'
# Local recovery generates a replacement without clearing the marker.
KEY=$("$BIN" --enable-auth)
expect 200 -H "X-Monitor-Token: $KEY" "$URL/api/status"
expect 200 -X POST -H "X-Monitor-Page-Origin: $URL" -H 'X-Monitor-Action: auth-disable' -H "X-Monitor-Token: $KEY" "$URL/api/auth/disable"
[ ! -e "$CUDY_MONITOR_AUTH_FILE" ] && [ ! -e "$CUDY_MONITOR_AUTH_FILE.enabled" ]
expect 200 "$URL/api/status"
expect 403 -X POST -H "Origin: $URL" -H 'X-Monitor-Action: auth-enable' "$URL/api/auth/enable"
stop
# Legacy valid key migrated on startup; subsequent deletion cannot reopen data.
umask 077; printf '%064d\n' 0 >"$CUDY_MONITOR_AUTH_FILE"
start
[ -f "$CUDY_MONITOR_AUTH_FILE.enabled" ]
expect 401 "$URL/api/status"
rm -f "$CUDY_MONITOR_AUTH_FILE"
expect 503 "$URL/api/status"
printf 'PASS: authentication lifecycle, missing/malformed credentials, anonymous mutations, origin and opt-in guards\n'
