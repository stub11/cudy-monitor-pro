#!/bin/sh
# Offline extraction of exact native first-install bind branch and Entware
# dispatch, plus preservation assertions on the transactional support helper.
set -eu
ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/etc" "$WORK/bin"
# Generated test-only octets.
export HOME_IP=$(printf '%s.%s.%s.%s' 10 77 1 1) GUEST_IP=$(printf '%s.%s.%s.%s' 10 77 2 1)
cat > "$WORK/bin/cudy-monitor-pro" <<'MOCK'
#!/bin/sh
[ "${DETECT_FAIL:-0}" = 0 ] || exit 1
[ "$*" = "--home-lan-detect native" ] || exit 1
echo "$HOME_IP"
MOCK
chmod +x "$WORK/bin/cudy-monitor-pro"
awk '/^define Package\/cudy-monitor-pro\/postinst/{inpost=1}inpost&&/^mkdir -p \/etc\/cudy-monitor-pro/{selected=1}selected&&/^if \[ -x \/opt\/bin\/cudy-monitor-pro/{exit}selected{print}' "$ROOT/packaging/openwrt/Makefile" |
 sed -e 's/\$\$/\$/g' -e "s|/etc/cudy-monitor-pro|$WORK/etc|g" -e "s|/usr/bin/cudy-monitor-pro|$WORK/bin/cudy-monitor-pro|g" > "$WORK/native.sh"
[ -s "$WORK/native.sh" ]
sh "$WORK/native.sh"
[ "$(cat "$WORK/etc/bind")" = "$HOME_IP:8237" ]
for bind in 127.0.0.1:8237 "$GUEST_IP:8237" 0.0.0.0:8237; do
 printf '%s\n' "$bind" > "$WORK/etc/bind"
 sh "$WORK/native.sh"
 [ "$(cat "$WORK/etc/bind")" = "$bind" ]
done
rm "$WORK/etc/bind"
DETECT_FAIL=1 sh "$WORK/native.sh"
[ "$(cat "$WORK/etc/bind")" = 127.0.0.1:8237 ]
# Execute the exact selected action branch with isolated fixture path.
awk '/^  if \[ "\$ACTION" = --update \]/ && /\/opt\/etc\/cudy-monitor\/bind/{active=1}active{print}active&&/^  fi$/{exit}' "$ROOT/scripts/easy-install.sh" |
  sed "s|/opt/etc/cudy-monitor/bind|$WORK/etc/bind|g" > "$WORK/dispatch.sh"
[ -s "$WORK/dispatch.sh" ]
cat > "$WORK/mock-install" <<'MOCK'
#!/bin/sh
printf '%s\n' "$*"
MOCK
export FILE="$WORK/mock-install"
[ "$(ACTION=--install sh "$WORK/dispatch.sh")" = --local ]
rm "$WORK/etc/bind"
[ "$(ACTION=--update sh "$WORK/dispatch.sh")" = --local ]
[ "$(ACTION=--install sh "$WORK/dispatch.sh")" = --lan ]
grep -Fq 'backup detect "$DETECT"' "$ROOT/cudy-monitor/scripts/install.sh"
grep -Fq 'restore detect "$DETECT"' "$ROOT/cudy-monitor/scripts/install.sh"
grep -Fq 'cp "$TMP/detect-lan.sh" "$DETECT"' "$ROOT/cudy-monitor/scripts/install.sh"
! grep -q '^if ! cudy-monitor-lan --lan' "$ROOT/packaging/openwrt/install-openwrt.sh"
echo "PASS native first-install, fallback, preserved loopback/guest/wildcard and standalone update mode; staged helper backup/rollback wiring (not a hardware OTA test)"
