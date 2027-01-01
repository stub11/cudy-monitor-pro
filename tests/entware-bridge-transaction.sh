#!/bin/sh
# Offline full entrypoint exercise. Only mocks for process/health/opkg;
# real OpenSSL signature, disk file copies, hashes, journal and rollback.
set -eu
FIXTURE_HOME_IP=$(printf '%s.%s.%s.%s' 10 99 1 1)
export FIXTURE_HOME_IP
REPO=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
SCRIPT=$REPO/cudy-monitor/scripts/legacy-entware-bridge.sh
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
for arg in "$@"; do
  [ "$arg" != --config ] || configured=yes
  url=$arg
done
case "$url" in
 http://127.0.0.1:9123/health|"http://$FIXTURE_HOME_IP:9123/health")
   [ -f "$TEST_ROOT/opt/var/run/cudy-monitor-pro.pid" ] || exit 1
   current=$("$TEST_ROOT/opt/bin/cudy-monitor-pro" --version)
   [ "$TEST_FAILURE" != health ] || [ "$current" != 'cudy-monitor-pro 1.2.31' ] || exit 1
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
     if [ "$current" = 'cudy-monitor-pro 1.2.31' ] && [ "$url" = "http://$FIXTURE_HOME_IP:9123/api/service/action-status" ] && [ "$TEST_FAILURE" != unsafe_c4 ]; then echo 403; else echo 200; fi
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
export TEST_ROOT=$R TRACE=$WORK/trace TEST_FAILURE=none TEST_SPACE=90000 TEST_OWNER=standalone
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
   if [ "$TEST_FAILURE" = start ] && [ "$current" = 'cudy-monitor-pro 1.2.31' ]; then exit 1; fi
   if [ "$current" = 'cudy-monitor-pro 1.2.31' ] && [ -f "$TEST_ROOT/opt/etc/cudy-monitor/access-token" ] && [ ! -e "$TEST_ROOT/opt/etc/cudy-monitor/access-token.enabled" ]; then
     printf '1\n' > "$TEST_ROOT/opt/etc/cudy-monitor/access-token.enabled"
     chmod 600 "$TEST_ROOT/opt/etc/cudy-monitor/access-token.enabled"
     if [ "$TEST_FAILURE" = invalid_marker ]; then chmod 644 "$TEST_ROOT/opt/etc/cudy-monitor/access-token.enabled"; fi
   fi
   if [ "$TEST_FAILURE" = config ] && [ "$current" = 'cudy-monitor-pro 1.2.31' ]; then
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
   if [ "$TEST_OWNER" = ipk ] || [ "$TEST_OWNER" = conflict ]; then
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
  printf '#!/bin/sh\n# candidate updater\n[ "$1" = --protocol ] && echo monitor-signed-inbox-v1\n' > "$B/update.sh"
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
  [ ! -e "$R/opt/share/cudy-monitor/update.protocol" ]
  preserved
}
reset
run 0 'Entware owner: standalone' --check
[ ! -s "$TRACE" ]
run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
[ "$(cat "$TX/phase")" = committed ]
[ "$("$R/opt/bin/cudy-monitor-pro" --version)" = 'cudy-monitor-pro 1.2.31' ]
grep -q 'candidate updater' "$R/opt/share/cudy-monitor/update.sh"
grep -qx monitor-signed-inbox-v1 "$R/opt/share/cudy-monitor/update.protocol"
[ "$(stat -c %a "$R/opt/share/cudy-monitor/update.protocol")" = 600 ]
preserved
run 0 'Previous standalone version restored and verified' --rollback
[ "$(cat "$TX/phase")" = rolled-back ]
old
reset; TEST_FAILURE=health
run 1 'previous version restored and verified' --apply "$B"
[ "$(cat "$TX/phase")" = rolled-back ]
old
reset; TEST_FAILURE=start
run 1 'previous version restored and verified' --apply "$B"
old
reset; TEST_FAILURE=config
run 1 'previous version restored and verified' --apply "$B"
old
[ -f "$TX/config.failed/custom-option" ]
reset
printf '\n' >> "$B/manifest.txt"
run 1 'Manifest signature invalid' --apply "$B"
[ ! -s "$TRACE" ]; old
reset
cp -p "$R/opt/bin/cudy-monitor-pro" "$WORK/original-binary"
printf '#!/bin/sh\necho UNEXPECTED_EXEC >> "$TRACE"\necho "cudy-monitor-pro 1.2.30"\n' > "$R/opt/bin/cudy-monitor-pro"
chmod 755 "$R/opt/bin/cudy-monitor-pro"
run 1 'Legacy 1.2.30 binary or support identity differs from signed source' --apply "$B"
[ ! -s "$TRACE" ]
cp -p "$WORK/original-binary" "$R/opt/bin/cudy-monitor-pro"
old
reset
chmod 777 "$R/opt/share"
run 1 'Untrusted Monitor or tool ancestor layout' --apply "$B"
[ ! -s "$TRACE" ]; chmod 755 "$R/opt/share"; old
reset
printf 'changed' >> "$B/update.sh"
run 1 'Signed asset digest mismatch' --apply "$B"
[ ! -s "$TRACE" ]; old
reset; make_binary "$B/cudy-monitor-pro-aarch64" 1.2.32; sign_bundle 1.2.31
run 1 'Candidate binary version mismatch' --apply "$B"
[ ! -s "$TRACE" ]; old
reset; sign_bundle 1.2.30
run 1 'Release not newer' --apply "$B"
[ ! -s "$TRACE" ]; old
reset
printf '# drift\n' >> "$R/opt/share/cudy-monitor/update.sh"
run 1 'Legacy 1.2.30 binary or support identity differs from signed source' --apply "$B"
[ ! -s "$TRACE" ]; [ "$(cat "$R/opt/share/cudy-monitor/VERSION")" = 1.2.30 ]
reset; TEST_SPACE=1
run 1 'Insufficient staging/rollback space' --apply "$B"
[ ! -s "$TRACE" ]; old
reset; TEST_OWNER=conflict
run 1 'Conflicting package ownership evidence' --apply "$B"
[ ! -s "$TRACE" ]; old
reset; TEST_OWNER=ipk
printf '\nPackage: cudy-monitor-pro\nVersion: 1.2.30-1\nArchitecture: aarch64-3.10\nStatus: install ok installed\n' >> "$R/opt/lib/opkg/status"
printf '/opt/bin/cudy-monitor-pro\n' > "$R/opt/lib/opkg/info/cudy-monitor-pro.list"
run 0 'Entware owner: ipk 1.2.30-1 aarch64-3.10' --check
run 1 'IPK is package-managed; manual replacement forbidden' --apply "$B"
[ ! -s "$TRACE" ]; old
reset
printf '/opt/bin/cudy-monitor-pro\n' > "$R/opt/lib/opkg/info/unrelated.list"
run 1 'Package-owned monitor file conflict' --apply "$B"
[ ! -s "$TRACE" ]; old
reset
run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
# Simulate a process killed after journaling activation, with old backup intact.
printf 'activating\n' > "$TX/phase"
printf 'monitor-bridge 999999\n' > "$TX/lock-id"
cp "$TX/lock-id" "$R/opt/share/cudy-monitor/.update-lock"
run 0 'Previous standalone version restored and verified' --recover
old
reset
run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
printf 'activating\n' > "$TX/phase"
printf 'monitor-bridge 999999\n' > "$TX/lock-id"
cp "$TX/lock-id" "$R/opt/share/cudy-monitor/.update-lock"
printf '#!/bin/sh\necho UNEXPECTED_INIT >> "$TRACE"\nexit 1\n' > "$R/opt/etc/init.d/S99cudy-monitor"
: > "$TRACE"
run 1 'ROLLBACK FAILED' --recover
[ ! -s "$TRACE" ]; [ -e "$R/opt/share/cudy-monitor/.update-lock" ]
reset
run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
printf 'bad backup' >> "$TX/backup/cudy-monitor-pro-aarch64"
: > "$TRACE"
run 1 'Recovery source identity mismatch' --rollback
[ ! -s "$TRACE" ]
[ "$("$R/opt/bin/cudy-monitor-pro" --version)" = 'cudy-monitor-pro 1.2.31' ]
reset
run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
printf 'changed by owner\n' > "$R/opt/etc/cudy-monitor/custom-option"
: > "$TRACE"
run 1 'Configuration changed since update' --rollback
[ ! -s "$TRACE" ]
reset; rm "$R/opt/etc/cudy-monitor/access-token"
run 1 'Enabled auth marker without valid key' --apply "$B"
[ ! -s "$TRACE" ]
reset; printf 'foreign\n' > "$R/opt/share/cudy-monitor/.update-lock"
run 1 'Another update is running' --apply "$B"
[ ! -s "$TRACE" ]; old
# No key on legacy loopback remains local-maintenance C4; no key on a
# private LAN listener must deny self authorization rather than roll back.
for bind in 127.0.0.1:9123 "$FIXTURE_HOME_IP:9123"; do
 reset
 rm "$R/opt/etc/cudy-monitor/access-token" "$R/opt/etc/cudy-monitor/access-token.enabled"
 printf '%s\n' "$bind" > "$R/opt/etc/cudy-monitor/bind"
 rm -rf "$WORK/config.expected"; cp -pR "$R/opt/etc/cudy-monitor" "$WORK/config.expected"
 run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
 preserved
 run 0 'Previous standalone version restored and verified' --rollback
 old
done
reset
rm "$R/opt/etc/cudy-monitor/access-token" "$R/opt/etc/cudy-monitor/access-token.enabled"
printf '%s:9123\n' "$FIXTURE_HOME_IP" > "$R/opt/etc/cudy-monitor/bind"
rm -rf "$WORK/config.expected"; cp -pR "$R/opt/etc/cudy-monitor" "$WORK/config.expected"
TEST_FAILURE=unsafe_c4
run 1 'previous version restored and verified' --apply "$B"
old
# Exact C4 token-marker migration is allowed without accepting other drift.
reset; rm "$R/opt/etc/cudy-monitor/access-token.enabled"
rm -rf "$WORK/config.expected"; cp -pR "$R/opt/etc/cudy-monitor" "$WORK/config.expected"
run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
[ "$(cat "$R/opt/etc/cudy-monitor/access-token.enabled")" = 1 ]
[ "$(stat -c %a "$R/opt/etc/cudy-monitor/access-token.enabled")" = 600 ]
cp -p "$R/opt/etc/cudy-monitor/access-token.enabled" "$WORK/config.expected/access-token.enabled"
run 0 'Previous standalone version restored and verified' --rollback
old
reset; rm "$R/opt/etc/cudy-monitor/access-token.enabled"
rm -rf "$WORK/config.expected"; cp -pR "$R/opt/etc/cudy-monitor" "$WORK/config.expected"
TEST_FAILURE=invalid_marker
run 1 'previous version restored and verified' --apply "$B"
old
# Retained committed/rolled-back stale lock recovery verifies file digests,
# signed transaction and health without re-running service operations.
reset
run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
printf 'monitor-bridge 999999\n' > "$TX/lock-id"
cp "$TX/lock-id" "$R/opt/share/cudy-monitor/.update-lock"
: > "$TRACE"
run 0 'Verified final standalone state; stale transaction lock cleared.' --recover
[ ! -s "$TRACE" ]; [ ! -e "$R/opt/share/cudy-monitor/.update-lock" ]
run 0 'Previous standalone version restored and verified' --rollback
printf 'monitor-bridge 999999\n' > "$TX/lock-id"
cp "$TX/lock-id" "$R/opt/share/cudy-monitor/.update-lock"
: > "$TRACE"
run 0 'Verified final standalone state; stale transaction lock cleared.' --recover
[ ! -s "$TRACE" ]; old
reset
run 0 'Updated standalone monitor to 1.2.31' --apply "$B"
printf 'activating\n' > "$TX/phase"
printf 'monitor-bridge 999999\n' > "$TX/lock-id"
cp "$TX/lock-id" "$R/opt/share/cudy-monitor/.update-lock"
printf 'tampered\n' >> "$TX/next/manifest.txt"
: > "$TRACE"
run 1 'Recovery signature verification failed' --recover
[ ! -s "$TRACE" ]; [ -e "$R/opt/share/cudy-monitor/.update-lock" ]
reset
# Use unprovisioned production trust anchor in another private copy.
sed "s|^SYSTEM_ROOT=''$|SYSTEM_ROOT='$R'|" "$SCRIPT" |
sed '/^elf_arm64(){/,/^}/c\
elf_arm64(){ return 0; }
' > "$WORK/unprovisioned.sh"
if sh "$WORK/unprovisioned.sh" --apply "$B" >"$WORK/out" 2>"$WORK/err"; then exit 1; fi
grep -q 'trust anchor not provisioned' "$WORK/err"
[ ! -s "$TRACE" ]; old
echo "PASS: $COUNT bridge entrypoint cases plus unprovisioned trust anchor and ARM64 ELF header cases"
