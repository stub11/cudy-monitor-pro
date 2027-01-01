#!/bin/sh
# Offline full entrypoint exercise. Only mocks for process/health/opkg;
# real OpenSSL signature, disk file copies, hashes, journal and rollback.
set -eu
FIXTURE_HOME_IP=$(printf '%s.%s.%s.%s' 10 99 1 1)
export FIXTURE_HOME_IP
REPO=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
SCRIPT=$REPO/cudy-monitor/scripts/legacy-entware-bridge.sh
REPEAT=$REPO/cudy-monitor/scripts/signed-standalone-ota.sh
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT HUP INT TERM
R=$WORK/root
B=$WORK/bundle
mkdir -p "$WORK/mock" "$B"
# A disposable fixture key is NOT a production trust anchor.
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$WORK/private.pem" >/dev/null 2>&1
openssl pkey -in "$WORK/private.pem" -pubout -out "$WORK/public.pem" >/dev/null 2>&1
KEY_SHA=$(sha256sum "$WORK/public.pem" | awk '{print $1}')
# Production path constants fixed; modify only private fixture copy.
sed -e "s|^SYSTEM_ROOT=''$|SYSTEM_ROOT='$R'|" \
    -e "s|^TRUST_KEY_SHA=unprovisioned$|TRUST_KEY_SHA=$KEY_SHA|" \
    -e '/^elf_arm64(){/,/^}/c\
elf_arm64(){ return 0; }
' "$SCRIPT" > "$WORK/bridge.sh"
grep -qx "SYSTEM_ROOT='$R'" "$WORK/bridge.sh"
grep -qx "TRUST_KEY_SHA=$KEY_SHA" "$WORK/bridge.sh"
# Separate actual ELF header unit test (fixture binaries below are shell
# scripts to emulate ARM64 on x86_64; no fake ELF is ever executed).
sed -n '/^elf_arm64(){/,/^}/p' "$SCRIPT" > "$WORK/elf.sh"
. "$WORK/elf.sh"
printf '\177ELF\002\001\001\000\000\000\000\000\000\000\000\000\002\000\267\000' > "$WORK/good.elf"
printf '\177ELF\002\001\001\000\000\000\000\000\000\000\000\000\002\000\076\000' > "$WORK/wrong.elf"
elf_arm64 "$WORK/good.elf"
! elf_arm64 "$WORK/wrong.elf"
cat > "$WORK/mock/uname" <<'MOCK'
#!/bin/sh
echo aarch64
MOCK
cat > "$WORK/mock/id" <<'MOCK'
#!/bin/sh
echo 0
MOCK
cat > "$WORK/mock/stat" <<'MOCK'
#!/bin/sh
case "$2" in
 %u) echo 0;;
 %u:%a) printf '0:%s\n' "$(/usr/bin/stat -c %a "$3")";;
 %a:%u:%g) printf '%s:0:0\n' "$(/usr/bin/stat -c %a "$3")";;
 *) exec /usr/bin/stat "$@";;
esac
MOCK
cat > "$WORK/mock/pidof" <<'MOCK'
#!/bin/sh
[ -f "$TEST_ROOT/opt/var/run/cudy-monitor-pro.pid" ] || exit 1
cat "$TEST_ROOT/opt/var/run/cudy-monitor-pro.pid"
MOCK
cat > "$WORK/mock/curl" <<'MOCK'
#!/bin/sh
# Never use network. Assert expected read-only local endpoints.
configured=no
header=; output=; next=
for arg in "$@"; do
  if [ "$next" = header ]; then header=$arg; next=; fi
  if [ "$next" = output ]; then output=$arg; next=; fi
  [ "$arg" != --config ] || configured=yes
  [ "$arg" != -D ] || next=header
  [ "$arg" != -o ] || next=output
  url=$arg
done
case "$url" in http://*) printf '%s\n' "$url" >> "$HTTP_TRACE";; esac
case "$url" in
 https://raw.githubusercontent.com/stub11/cudy-monitor-pro/refs/heads/monitor-signed-ota-v1/standalone/*/manifest.txt|https://raw.githubusercontent.com/stub11/cudy-monitor-pro/refs/heads/monitor-signed-ota-v1/standalone/*/manifest.sig)
   [ -n "${REMOTE_FIXTURE:-}" ] && [ -n "$header" ] && [ -n "$output" ] || exit 91
   printf '%s\n' "$url" >> "$REMOTE_TRACE"
   printf 'HTTP/2 200\r\n\r\n' > "$header"
   name=${url##*/}
   if [ "$name" = manifest.sig ] && [ "$REMOTE_MODE" = badsig ]; then echo invalid > "$output"; else cp "$REMOTE_FIXTURE/$name" "$output"; fi
   echo 200;;
 https://github.com/stub11/cudy-monitor-pro/releases/download/monitor-pro-signed-v*/*)
   [ -n "${REMOTE_FIXTURE:-}" ] && [ -n "$header" ] && [ -n "$output" ] || exit 91
   printf '%s\n' "$url" >> "$REMOTE_TRACE"
   name=${url##*/}
   if [ "$REMOTE_MODE" = badredirect ]; then
     printf 'HTTP/2 302\r\nLocation: https://evil.invalid/fake\r\n\r\n' > "$header"
   else
     printf 'HTTP/2 302\r\nLocation: https://release-assets.githubusercontent.com/fixture/%s?sig=fixture\r\n\r\n' "$name" > "$header"
   fi
   echo discard > "$output"; echo 302;;
 https://release-assets.githubusercontent.com/fixture/*)
   [ -n "${REMOTE_FIXTURE:-}" ] && [ -n "$header" ] && [ -n "$output" ] || exit 91
   printf '%s\n' "$url" >> "$REMOTE_TRACE"
   name=${url##*/}; name=${name%%\?*}
   cp "$REMOTE_FIXTURE/$name" "$output"
   printf 'HTTP/2 200\r\n\r\n' > "$header"; echo 200;;
 http://127.0.0.1:9123/health|"http://$FIXTURE_HOME_IP:9123/health")
   [ -f "$TEST_ROOT/opt/var/run/cudy-monitor-pro.pid" ] || exit 1
   current=$("$TEST_ROOT/opt/bin/cudy-monitor-pro" --version)
   if [ "$TEST_FAILURE" = claim_after_health ] && [ ! -e "$TEST_ROOT/claim-owner" ]; then
     # Simulate another package manager claiming files after this action's
     # initial read-only ownership check. No real opkg command is executed.
     v=$(cat "$TEST_ROOT/opt/share/cudy-monitor/VERSION")
     printf '\nPackage: cudy-monitor-pro\nVersion: %s-1\nArchitecture: aarch64-3.10\nStatus: install ok installed\n' "$v" >> "$TEST_ROOT/opt/lib/opkg/status"
     printf '/opt/bin/cudy-monitor-pro\n' > "$TEST_ROOT/opt/lib/opkg/info/cudy-monitor-pro.list"
     : > "$TEST_ROOT/claim-owner"
   fi
   [ "$TEST_FAILURE" != health ] || [ "$current" != "cudy-monitor-pro ${TEST_FAIL_VERSION:-1.2.33}" ] || exit 1
   echo ok;;
 http://127.0.0.1:9123/api/service/action-status|"http://$FIXTURE_HOME_IP:9123/api/service/action-status")
   if [ -f "$TEST_ROOT/opt/etc/cudy-monitor/access-token" ]; then
     if [ "$configured" = yes ]; then
       input=$(cat)
       [ "$input" = "header = \"X-Monitor-Token: $(cat "$TEST_ROOT/opt/etc/cudy-monitor/access-token")\"" ] || exit 1
       echo 200
     else echo 401
     fi
   else
     current=$( "$TEST_ROOT/opt/bin/cudy-monitor-pro" --version )
     if [ "$current" != 'cudy-monitor-pro 1.2.30' ] && [ "$url" = "http://$FIXTURE_HOME_IP:9123/api/service/action-status" ] && [ "$TEST_FAILURE" != unsafe_c4 ]; then echo 403; else echo 200; fi
   fi;;
 http://127.0.0.1:9123/api/auth/status|"http://$FIXTURE_HOME_IP:9123/api/auth/status")
   current=$("$TEST_ROOT/opt/bin/cudy-monitor-pro" --version)
   if [ -f "$TEST_ROOT/opt/etc/cudy-monitor/access-token" ]; then
     if [ "$current" = 'cudy-monitor-pro 1.2.30' ]; then echo '{"enabled":true}'; else echo '{"enabled":true,"state":"enabled"}'; fi
   else
     if [ "$current" = 'cudy-monitor-pro 1.2.30' ]; then echo '{"enabled":false}'; else echo '{"enabled":false,"state":"disabled","bootstrap":"local_admin"}'; fi
   fi;;
 *) echo UNEXPECTED_NETWORK >> "$TRACE"; exit 91;;
esac
MOCK
cat > "$WORK/mock/df" <<'MOCK'
#!/bin/sh
printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\nfixture 100000 0 %s 0%% /\n' "$TEST_SPACE"
MOCK
for cmd in sync sleep; do
  printf '#!/bin/sh\nexit 0\n' > "$WORK/mock/$cmd"
done
chmod +x "$WORK/mock/"*
export PATH="$WORK/mock:$PATH"
export TEST_ROOT=$R TRACE=$WORK/trace HTTP_TRACE=$WORK/http-trace TEST_FAILURE=none TEST_SPACE=90000 TEST_OWNER=standalone
# Service fixture; no real process started/stopped. Trace exact calls and
# synthesize live image pointer/PID. Auth values never enter trace.
cat > "$WORK/init" <<'MOCK'
#!/bin/sh
case "$1" in
 stop)
   echo stop >> "$TRACE"
   rm -f "$TEST_ROOT/opt/var/run/cudy-monitor-pro.pid" "$TEST_ROOT/proc/222/exe";;
 start)
   echo start >> "$TRACE"
   current=$("$TEST_ROOT/opt/bin/cudy-monitor-pro" --version)
   if [ "$TEST_FAILURE" = start ] && [ "$current" = "cudy-monitor-pro ${TEST_FAIL_VERSION:-1.2.33}" ]; then exit 1; fi
   if [ "$current" != 'cudy-monitor-pro 1.2.30' ] && [ -f "$TEST_ROOT/opt/etc/cudy-monitor/access-token" ] && [ ! -e "$TEST_ROOT/opt/etc/cudy-monitor/access-token.enabled" ]; then
     printf '1\n' > "$TEST_ROOT/opt/etc/cudy-monitor/access-token.enabled"
     chmod 600 "$TEST_ROOT/opt/etc/cudy-monitor/access-token.enabled"
     if [ "$TEST_FAILURE" = invalid_marker ]; then chmod 644 "$TEST_ROOT/opt/etc/cudy-monitor/access-token.enabled"; fi
   fi
   if [ "$TEST_FAILURE" = config ] && [ "$current" != 'cudy-monitor-pro 1.2.30' ]; then
     printf 'corrupted\n' > "$TEST_ROOT/opt/etc/cudy-monitor/custom-option"
   fi
   ln -sf "$TEST_ROOT/opt/bin/cudy-monitor-pro" "$TEST_ROOT/proc/222/exe"
   echo 222 > "$TEST_ROOT/opt/var/run/cudy-monitor-pro.pid";;
 *) exit 99;;
esac
MOCK
make_binary(){
  printf '#!/bin/sh\n[ "$1" = --version ] && echo "cudy-monitor-pro %s"\n' "$2" > "$1"
  chmod +x "$1"
}
sign_bundle(){
  {
    printf 'monitor-pro-bridge-c4-v2\nversion=%s\narch=aarch64-3.10\nchannel=stable\nlayout=standalone\n' "$1"
    for pair in "bin/cudy-monitor-pro:cudy-monitor-pro-aarch64" "etc/init.d/S99cudy-monitor:S99cudy-monitor" "share/cudy-monitor/update.sh:update.sh"; do
      file=${pair%:*}; name=${pair##*:}
      printf '%s  previous:%s\n' "$(sha256sum "$R/opt/$file" | awk '{print $1}')" "$name"
    done
    printf '%s  previous:detect-lan.sh\n' "$(printf '#!/bin/sh\n# old detect helper\n' | sha256sum | awk '{print $1}')"
    (cd "$B" && sha256sum cudy-monitor-pro-aarch64 S99cudy-monitor update.sh detect-lan.sh)
  } > "$B/manifest.txt"
  openssl dgst -sha256 -sign "$WORK/private.pem" -out "$B/manifest.sig" "$B/manifest.txt"
}
reset(){
  rm -rf "$R"
  mkdir -p "$R/etc" "$R/bin" "$R/proc/222" "$R/opt/bin" "$R/opt/etc/init.d" "$R/opt/etc/cudy-monitor" "$R/opt/lib/opkg/info" "$R/opt/share/cudy-monitor/trust" "$R/opt/var/run"
  printf 'ID=keenetic\n' > "$R/etc/os-release"
  printf '/dev/fixture %s ext4 rw 0 0\n' "$R/opt" > "$R/proc/mounts"
  cp "$WORK/public.pem" "$R/opt/share/cudy-monitor/trust/bridge-release.pem"
  C=$R/opt/etc/cudy-monitor
  chmod 700 "$C"
  printf '127.0.0.1:9123\n' > "$C/bind"
  printf '%064d\n' 0 > "$C/access-token"
  printf '1\n' > "$C/access-token.enabled"
  chmod 600 "$C/access-token" "$C/access-token.enabled" "$C/bind"
  printf 'preserve this\n' > "$C/custom-option"
  rm -rf "$WORK/config.expected"
  cp -pR "$C" "$WORK/config.expected"
  make_binary "$R/opt/bin/cudy-monitor-pro" 1.2.30
  cp "$WORK/init" "$R/opt/etc/init.d/S99cudy-monitor"
  chmod +x "$R/opt/etc/init.d/S99cudy-monitor"
  printf '#!/bin/sh\n# old updater\n' > "$R/opt/share/cudy-monitor/update.sh"
  chmod 755 "$R/opt/share/cudy-monitor/update.sh"
  printf '1.2.30\n' > "$R/opt/share/cudy-monitor/VERSION"
  printf 'Package: unrelated\nVersion: 1.0-1\nArchitecture: aarch64-3.10\nStatus: install ok installed\n' > "$R/opt/lib/opkg/status"
  cat > "$R/opt/bin/opkg" <<'MOCK'
#!/bin/sh
case "$*" in
 print-architecture) echo 'arch aarch64-3.10 10';;
 'status cudy-monitor-pro')
   if [ -e "$TEST_ROOT/claim-owner" ]; then
     v=$(cat "$TEST_ROOT/opt/share/cudy-monitor/VERSION")
     printf 'Package: cudy-monitor-pro\nVersion: %s-1\nArchitecture: aarch64-3.10\nStatus: install ok installed\n' "$v"
   elif [ "$TEST_OWNER" = ipk ] || [ "$TEST_OWNER" = conflict ]; then
     printf 'Package: cudy-monitor-pro\nVersion: 1.2.30-1\nArchitecture: aarch64-3.10\nStatus: install ok installed\n'
   fi;;
 *) echo UNEXPECTED_OPKG >> "$TRACE"; exit 92;;
esac
MOCK
  chmod +x "$R/opt/bin/opkg"
  ln -s "$R/opt/bin/cudy-monitor-pro" "$R/proc/222/exe"
  echo 222 > "$R/opt/var/run/cudy-monitor-pro.pid"
  make_binary "$B/cudy-monitor-pro-aarch64" 1.2.31
  cp "$WORK/init" "$B/S99cudy-monitor"
  sed -e "s|^SYSTEM_ROOT=''$|SYSTEM_ROOT='$R'|" \
      -e "s|^TRUST_KEY_SHA=unprovisioned$|TRUST_KEY_SHA=$KEY_SHA|" \
      -e '/^elf_arm64(){/,/^}/c\
elf_arm64(){ return 0; }
' "$REPEAT" > "$B/update.sh"
  chmod 755 "$B/update.sh"
  printf '#!/bin/sh\n# candidate lan helper\n' > "$B/detect-lan.sh"
  sign_bundle 1.2.31
  TEST_FAILURE=none; TEST_SPACE=90000; TEST_OWNER=standalone
  : > "$TRACE"
}
TX=$R/opt/share/cudy-monitor/bridge-transaction
COUNT=0
run(){
  rc_expected=$1; pattern=$2; shift 2
  rc=0; sh "$WORK/bridge.sh" "$@" > "$WORK/out" 2> "$WORK/err" || rc=$?
  [ "$rc" = "$rc_expected" ] || { cat "$WORK/out" "$WORK/err"; exit 1; }
  grep -Fq "$pattern" "$WORK/out" "$WORK/err" || { cat "$WORK/out" "$WORK/err"; exit 1; }
  ! grep -q UNEXPECTED "$TRACE"
  ! grep -q "$(printf '%064d' 0)" "$WORK/out" "$WORK/err"
  COUNT=$((COUNT+1))
}
preserved(){
  diff -r "$WORK/config.expected" "$R/opt/etc/cudy-monitor"
  if [ -f "$R/opt/etc/cudy-monitor/access-token" ]; then [ "$(stat -c %a "$R/opt/etc/cudy-monitor/access-token")" = 600 ]; fi
  if [ -f "$R/opt/etc/cudy-monitor/access-token.enabled" ]; then [ "$(stat -c %a "$R/opt/etc/cudy-monitor/access-token.enabled")" = 600 ]; fi
}
old(){
  [ "$("$R/opt/bin/cudy-monitor-pro" --version)" = 'cudy-monitor-pro 1.2.30' ]
  [ "$(cat "$R/opt/share/cudy-monitor/VERSION")" = 1.2.30 ]
  grep -q 'old updater' "$R/opt/share/cudy-monitor/update.sh"
  [ ! -e "$R/opt/share/cudy-monitor/detect-lan.sh" ]
  preserved
}
reset
run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
M=$R/opt/share/cudy-monitor
STATE=$M/signed-ota
I=$STATE/inbox
mkdir -p "$I"
chmod 700 "$STATE" "$I"
grep -qx monitor-signed-inbox-v1 "$M/update.protocol"
[ "$(stat -c %a "$M/update.protocol")" = 600 ]
UPDATE=$M/update.sh
[ "$(sh "$UPDATE" --protocol)" = monitor-signed-inbox-v1 ]
make_inbox(){
  oldv=$1 newv=$2
  make_binary "$I/cudy-monitor-pro-aarch64" "$newv"
  cp "$M/update.sh" "$I/update.sh"
  cp "$R/opt/etc/init.d/S99cudy-monitor" "$I/S99cudy-monitor"
  printf '#!/bin/sh\n# fixture detect %s\n' "$newv" > "$I/detect-lan.sh"
  {
    printf 'monitor-pro-standalone-ota-v3\ncurrent=%s\nversion=%s\narch=aarch64-3.10\nchannel=stable\nlayout=standalone\n' "$oldv" "$newv"
    for pair in "bin/cudy-monitor-pro:cudy-monitor-pro-aarch64" "etc/init.d/S99cudy-monitor:S99cudy-monitor" "share/cudy-monitor/update.sh:update.sh" "share/cudy-monitor/detect-lan.sh:detect-lan.sh"; do
      file=${pair%:*}; name=${pair##*:}
      printf '%s  previous:%s\n' "$(sha256sum "$R/opt/$file" | awk '{print $1}')" "$name"
    done
    (cd "$I" && sha256sum cudy-monitor-pro-aarch64 S99cudy-monitor update.sh detect-lan.sh)
  } > "$I/manifest.txt"
  openssl dgst -sha256 -sign "$WORK/private.pem" -out "$I/manifest.sig" "$I/manifest.txt"
}
invoke(){
  expected_rc=$1 expected_text=$2; shift 2
  rc=0; sh -s -- "$@" < "$UPDATE" > "$WORK/out" 2> "$WORK/err" || rc=$?
  [ "$rc" = "$expected_rc" ] || { cat "$WORK/out" "$WORK/err"; exit 1; }
  grep -Fq "$expected_text" "$WORK/out" "$WORK/err" || { cat "$WORK/out" "$WORK/err"; exit 1; }
  ! grep -q UNEXPECTED "$TRACE"
  ! grep -q "$(printf '%064d' 0)" "$WORK/out" "$WORK/err"
  COUNT=$((COUNT+1))
}
version_is(){ [ "$(cat "$M/VERSION")" = "$1" ] && [ "$("$R/opt/bin/cudy-monitor-pro" --version)" = "cudy-monitor-pro $1" ]; }
pointer_is(){ [ "$(cat "$STATE/$(cat "$STATE/current")/phase")" = committed ]; }
# Explicit test-only reusable setup for focused owner-race regression.
if [ "${MONITOR_FIXTURE_SETUP_ONLY:-0}" = 1 ]; then return 0; fi

make_inbox 1.2.31 1.2.32
: > "$TRACE"; : > "$HTTP_TRACE"
invoke 1 'Initial migration rollback uses trusted local bootstrap recovery' --rollback-check
[ ! -s "$TRACE" ] && [ ! -s "$HTTP_TRACE" ]
invoke 0 '1.2.32 1.2.31' --check
[ ! -s "$TRACE" ] && [ ! -s "$HTTP_TRACE" ] && [ ! -e "$STATE/current" ]
# Reject altered installed executable before running even --version.
cp -p "$R/opt/bin/cudy-monitor-pro" "$WORK/original-binary"
printf '#!/bin/sh\necho UNEXPECTED_EXEC >> "$TRACE"\necho "cudy-monitor-pro 1.2.31"\n' > "$R/opt/bin/cudy-monitor-pro"
chmod 755 "$R/opt/bin/cudy-monitor-pro"
invoke 1 'Current installed assets or signed lineage mismatch' --check
[ ! -s "$TRACE" ] && [ ! -s "$HTTP_TRACE" ]
cp -p "$WORK/original-binary" "$R/opt/bin/cudy-monitor-pro"
chmod 777 "$R/opt/share"
invoke 1 'Untrusted Monitor or tool ancestor layout' --check
[ ! -s "$TRACE" ]; chmod 755 "$R/opt/share"
invoke 1 'Signed target differs' --apply 1.2.33
[ ! -s "$TRACE" ] && [ ! -e "$STATE/current" ]
invoke 0 'Updated signed standalone monitor to 1.2.32' --apply 1.2.32
version_is 1.2.32; pointer_is
A=$(cat "$STATE/current")
[ "$(cat "$STATE/$A/prior")" = bootstrap ]
make_inbox 1.2.32 1.2.33
invoke 0 '1.2.33 1.2.32' --check
invoke 0 'Updated signed standalone monitor to 1.2.33' --apply 1.2.33
version_is 1.2.33; pointer_is
BGEN=$(cat "$STATE/current")
[ "$A" != "$BGEN" ] && [ "$(cat "$STATE/$BGEN/prior")" = "$A" ]
# Web rollback eligibility is read-only and binds exact previous/current.
state_digest(){
  find "$STATE" "$R/opt/etc/cudy-monitor" -type f -print | LC_ALL=C sort |
    while IFS= read -r statefile; do sha256sum "$statefile"; done | sha256sum | awk '{print $1}'
}
before=$(state_digest)
: > "$TRACE"; : > "$HTTP_TRACE"
invoke 0 '1.2.32 1.2.33' --rollback-check
[ "$(cat "$WORK/out")" = '1.2.32 1.2.33' ]
[ ! -s "$TRACE" ] && [ ! -s "$HTTP_TRACE" ] && [ "$before" = "$(state_digest)" ]
invoke 1 'Signed rollback versions differ' --rollback 1.2.32 1.2.31
invoke 1 'Signed rollback versions differ' --rollback 1.2.33 1.2.31
[ ! -s "$TRACE" ] && [ ! -e "$STATE/pending" ] && [ ! -e "$M/.update-lock" ]
# Tampered retained source must not become eligible, even if current is valid.
: > "$HTTP_TRACE"
cp -p "$STATE/$BGEN/backup/VERSION" "$WORK/backup-version"
printf '9.9.9\n' > "$STATE/$BGEN/backup/VERSION"
invoke 1 'Rollback source, signature, backup or config changed' --rollback-check
[ ! -s "$TRACE" ] && [ ! -s "$HTTP_TRACE" ] && [ ! -e "$STATE/pending" ]
cp -p "$WORK/backup-version" "$STATE/$BGEN/backup/VERSION"
invoke 0 'Previous signed standalone version restored' --rollback 1.2.33 1.2.32
version_is 1.2.32
[ "$(cat "$STATE/current")" = "$A" ] && [ "$(cat "$STATE/$BGEN/phase")" = rolled-back ]
preserved
# Failed second activation rolls back to A, retaining A's signed lineage.
make_inbox 1.2.32 1.2.33
TEST_FAILURE=health
invoke 1 'previous version restored and verified' --apply 1.2.33
version_is 1.2.32
[ "$(cat "$STATE/current")" = "$A" ] && [ ! -e "$STATE/pending" ] && [ ! -e "$M/.update-lock" ]
TEST_FAILURE=none
# Same target can be applied again after explicit rollback.
make_inbox 1.2.32 1.2.33
invoke 0 'Updated signed standalone monitor to 1.2.33' --apply 1.2.33
version_is 1.2.33
CGEN=$(cat "$STATE/current")
# Simulate interruption after activation but before final phase/pointer cleanup.
printf 'activating\n' > "$STATE/$CGEN/phase"
printf 'monitor-signed-ota 999999 %s\n' "$CGEN" > "$STATE/$CGEN/lock-id"
cp "$STATE/$CGEN/lock-id" "$M/.update-lock"
printf '%s\n' "$CGEN" > "$STATE/pending"
cp -p "$R/opt/etc/init.d/S99cudy-monitor" "$WORK/original-init"
printf '#!/bin/sh\necho UNEXPECTED_INIT >> "$TRACE"\nexit 1\n' > "$R/opt/etc/init.d/S99cudy-monitor"
: > "$TRACE"
invoke 1 'Recovery required; retained journal' --recover
[ ! -s "$TRACE" ]; [ -e "$STATE/pending" ] && [ -e "$M/.update-lock" ]
# Only fixture repair; a real owner must explicitly reconcile partial state.
cp -p "$WORK/original-init" "$R/opt/etc/init.d/S99cudy-monitor"
rmdir "$STATE/$CGEN/recovery-lock"
invoke 0 'Signed transaction recovery verified' --recover
version_is 1.2.32
[ "$(cat "$STATE/current")" = "$A" ]
# Replay/tampered signature refused without touching current live process.
make_inbox 1.2.32 1.2.33
printf 'tamper' >> "$I/manifest.txt"
: > "$TRACE"
invoke 1 'No newer valid signed inbox' --check
invoke 1 'No newer valid signed inbox' --apply 1.2.33
[ ! -s "$TRACE" ] && [ ! -e "$STATE/pending" ]
make_inbox 1.2.32 1.2.33
TEST_SPACE=1
invoke 1 'Insufficient staging/rollback space' --apply 1.2.33
[ ! -s "$TRACE" ] && version_is 1.2.32
TEST_SPACE=90000
invoke 0 'Updated signed standalone monitor to 1.2.33' --apply 1.2.33
DGEN=$(cat "$STATE/current")
# Stale final lock after pending removed: only exact committed state cleanup.
printf 'monitor-signed-ota 999999 %s\n' "$DGEN" > "$STATE/$DGEN/lock-id"
cp "$STATE/$DGEN/lock-id" "$M/.update-lock"
: > "$TRACE"
invoke 0 'Signed transaction recovery verified' --recover
[ ! -s "$TRACE" ] && [ ! -e "$M/.update-lock" ] && version_is 1.2.33
# Gated remote feed: fixed GitHub metadata fetch is signed and bound to
# current version; no target assets before exact confirmed version.
make_inbox 1.2.33 1.2.34
export REMOTE_FIXTURE=$WORK/remote-fixture REMOTE_TRACE=$WORK/remote-trace REMOTE_MODE=ok
mv "$I" "$REMOTE_FIXTURE"
: > "$REMOTE_TRACE"; : > "$TRACE"
invoke 1 'No newer valid signed inbox' --check
[ ! -s "$REMOTE_TRACE" ]
printf '1\n' > "$STATE/remote.enabled"; chmod 600 "$STATE/remote.enabled"
: > "$HTTP_TRACE"
invoke 0 '1.2.34 1.2.33' --check
[ ! -s "$HTTP_TRACE" ] && [ "$(wc -l < "$REMOTE_TRACE" | tr -d ' ')" = 2 ]
! grep -q 'releases/download' "$REMOTE_TRACE"
: > "$REMOTE_TRACE"
invoke 1 'No newer valid signed inbox' --apply 1.2.35
[ "$(wc -l < "$REMOTE_TRACE" | tr -d ' ')" = 2 ] && [ ! -s "$TRACE" ]
REMOTE_MODE=badsig; : > "$REMOTE_TRACE"
invoke 1 'No newer valid signed inbox' --check
[ "$(wc -l < "$REMOTE_TRACE" | tr -d ' ')" = 2 ] && [ ! -s "$TRACE" ]
REMOTE_MODE=badredirect; : > "$REMOTE_TRACE"
invoke 1 'No newer valid signed inbox' --apply 1.2.34
[ "$(wc -l < "$REMOTE_TRACE" | tr -d ' ')" = 3 ]
! grep -q 'evil.invalid' "$REMOTE_TRACE"
[ ! -s "$TRACE" ] && version_is 1.2.33
REMOTE_MODE=ok; : > "$REMOTE_TRACE"
invoke 0 'Updated signed standalone monitor to 1.2.34' --apply 1.2.34
version_is 1.2.34
[ "$(wc -l < "$REMOTE_TRACE" | tr -d ' ')" = 10 ]
[ "$(find "$STATE" -maxdepth 1 -type d -name 'fetch.*' | wc -l | tr -d ' ')" = 0 ]
: > "$REMOTE_TRACE"; : > "$TRACE"; : > "$HTTP_TRACE"
before=$(state_digest)
invoke 0 '1.2.33 1.2.34' --rollback-check
[ "$(cat "$WORK/out")" = '1.2.33 1.2.34' ]
[ ! -s "$TRACE" ] && [ ! -s "$HTTP_TRACE" ] && [ ! -s "$REMOTE_TRACE" ] && [ "$before" = "$(state_digest)" ]
# Trusted local manual no-arg route retained (web uses explicit versions).
invoke 0 'Previous signed standalone version restored' --rollback
version_is 1.2.33
[ ! -s "$REMOTE_TRACE" ]
# Explicit but invalid local inbox must never be replaced by remote fallback.
mkdir "$I"; chmod 700 "$I"
printf 'untrusted local data\n' > "$I/manifest.txt"
: > "$REMOTE_TRACE"
invoke 1 'No newer valid signed inbox' --check
[ ! -s "$REMOTE_TRACE" ]
rm "$I/manifest.txt"
# Clear observed legitimate update+rollback operations before negative checks.
: > "$TRACE"
# A changed marker denies all signed operations even though current binary
# and signature match. Restore fixture marker for subsequent negative tests.
printf 'wrong marker\n' > "$M/update.protocol"
invoke 1 'Signed updater protocol marker missing or invalid' --check
printf 'monitor-signed-inbox-v1\n' > "$M/update.protocol"
chmod 644 "$M/update.protocol"
invoke 1 'Signed updater protocol marker missing or invalid' --check
chmod 600 "$M/update.protocol"
[ ! -s "$TRACE" ]
# Intentional user config changes prevent automatic rollback overwrite.
printf 'owner changed config\n' > "$R/opt/etc/cudy-monitor/custom-option"
: > "$HTTP_TRACE"
invoke 1 'Rollback source, signature, backup or config changed' --rollback-check
[ ! -s "$HTTP_TRACE" ] && [ ! -s "$TRACE" ]
invoke 1 'Rollback source, signature, backup or config changed' --rollback
[ ! -s "$TRACE" ] && version_is 1.2.33
# Candidate corrupts config after starting; do not overwrite potentially
# changed user auth/config blindly. Retain recovery state and stop only the
# verified monitor candidate. Explicit owner-assisted repair remains required.
printf 'preserve this\n' > "$R/opt/etc/cudy-monitor/custom-option"
make_inbox 1.2.33 1.2.34
TEST_FAILURE=config
invoke 1 'Recovery required: retained journal and lock' --apply 1.2.34
[ -e "$STATE/pending" ] && [ -e "$M/.update-lock" ]
[ ! -e "$R/opt/var/run/cudy-monitor-pro.pid" ]
grep -qx corrupted "$R/opt/etc/cudy-monitor/custom-option"
echo "PASS $COUNT repeatable standalone entrypoint assertions: bootstrap, two signed upgrades, explicit rollback, failed target recovery, replay/tamper/space/config refusals, final stale-lock recovery"
