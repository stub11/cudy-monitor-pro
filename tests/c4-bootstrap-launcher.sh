#!/bin/sh
# Offline launcher exercise. Only synthetic platform/owner bridge; real RSA
# signature, key/launcher pins, no actual router or package manager.
set -eu
REPO=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
R=$WORK/root; D=$WORK/staged; MOCK=$WORK/mock
mkdir -p "$R/opt/share/cudy-monitor" "$D/bundle" "$MOCK"
chmod 700 "$R/opt/share/cudy-monitor" "$D" "$D/bundle"
cat > "$MOCK/id" <<'MOCK'
#!/bin/sh
echo 0
MOCK
cat > "$MOCK/stat" <<'MOCK'
#!/bin/sh
case "$2" in %u) echo 0;; *) exec /usr/bin/stat "$@";; esac
MOCK
chmod +x "$MOCK/"*
export PATH="$MOCK:$PATH" TRACE=$WORK/trace
cat > "$D/bridge.sh" <<'MOCK'
#!/bin/sh
case "$1" in
 --check) echo 'Entware owner: standalone';;
 --apply) printf '%s\n' apply >> "$TRACE";;
 *) exit 92;;
esac
MOCK
chmod 700 "$D/bridge.sh"
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$WORK/private-fixture" >/dev/null 2>&1
openssl pkey -in "$WORK/private-fixture" -pubout -out "$D/bridge-release.pem" >/dev/null 2>&1
printf 'fixture manifest\n' > "$D/bundle/manifest.txt"
openssl dgst -sha256 -sign "$WORK/private-fixture" -out "$D/bundle/manifest.sig" "$D/bundle/manifest.txt"
for n in cudy-monitor-pro-aarch64 S99cudy-monitor update.sh detect-lan.sh; do printf 'fixture never executed\n' > "$D/bundle/$n"; done
B=$(sha256sum "$D/bridge.sh" | awk '{print $1}')
P=$(sha256sum "$D/bridge-release.pem" | awk '{print $1}')
sed -e "s|^SYSTEM_ROOT=''$|SYSTEM_ROOT='$R'|" -e "s|^BRIDGE_SHA=unprovisioned$|BRIDGE_SHA=$B|" -e "s|^PUBLIC_KEY_SHA=unprovisioned$|PUBLIC_KEY_SHA=$P|" "$REPO/cudy-monitor/scripts/bootstrap-c4-standalone.sh" > "$D/bootstrap.sh"
KEY=$R/opt/share/cudy-monitor/trust/bridge-release.pem
sh "$D/bootstrap.sh" --check > "$WORK/out"
[ ! -e "$KEY" ] && [ ! -e "$TRACE" ]
sh "$D/bootstrap.sh" --apply > "$WORK/out"
cmp "$KEY" "$D/bridge-release.pem"
[ "$(stat -c %a "$KEY")" = 600 ] && grep -qx apply "$TRACE"
: > "$TRACE"
printf 'different key\n' > "$KEY"
if sh "$D/bootstrap.sh" --apply > "$WORK/out" 2>&1; then exit 1; fi
grep -q 'Different or unsafe trust anchor' "$WORK/out"
grep -qx 'different key' "$KEY" && [ ! -s "$TRACE" ]
rm "$KEY"
printf '# tampered bridge\n' >> "$D/bridge.sh"
if sh "$D/bootstrap.sh" --apply > "$WORK/out" 2>&1; then exit 1; fi
grep -q 'Bridge launcher digest mismatch' "$WORK/out"
[ ! -e "$KEY" ] && [ ! -s "$TRACE" ]
echo 'PASS one-time launcher check/apply pins, signature, root-owned staged key, no trust in check, reject changed existing anchor and tampered bridge; only mocked installer action'
