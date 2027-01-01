#!/bin/sh
# Offline one-time trusted standalone bootstrap. NOT an ordinary web updater.
# Verify this launcher SHA256 out-of-band on PC BEFORE running it.
set -eu
umask 077
SYSTEM_ROOT=''
BRIDGE_SHA=unprovisioned
PUBLIC_KEY_SHA=unprovisioned
die(){ echo "ERROR: $*" >&2; exit 1; }
MODE=${1:---check}
case "$MODE:$#" in --check:0|--check:1|--apply:1) ;; *) die "Usage: bootstrap-c4-standalone.sh --check | --apply";; esac
for cmd in sha256sum stat readlink openssl awk grep mktemp mv sync; do command -v "$cmd" >/dev/null 2>&1 || die "Required tool missing: $cmd"; done
[ "$(id -u)" = 0 ] || die "Root required"
printf '%s\n' "$BRIDGE_SHA" "$PUBLIC_KEY_SHA" | awk 'length($0)!=64||$0~/[^a-f0-9]/{bad=1} END{exit !(NR==2&&!bad)}' || die "Bootstrap pins unprovisioned"
DIR=$(CDPATH= cd -- "$(dirname "$0")" && pwd -P) || die "Bundle directory unavailable"
owned(){ [ ! -L "$1" ] && [ "$(stat -c '%u' "$1")" = 0 ] && case "$(stat -c '%a' "$1")" in [0-7][0145][0145]) true;; *) false;; esac; }
owned "$DIR" && [ -d "$DIR" ] || die "Bundle directory must be root-owned and not group/world writable"
for f in bridge.sh bridge-release.pem; do [ -f "$DIR/$f" ] && owned "$DIR/$f" || die "Untrusted bootstrap file"; done
sha(){ sha256sum "$1" | awk '{print $1}'; }
[ "$(sha "$DIR/bridge.sh")" = "$BRIDGE_SHA" ] || die "Bridge launcher digest mismatch"
[ "$(sha "$DIR/bridge-release.pem")" = "$PUBLIC_KEY_SHA" ] || die "Public key fingerprint mismatch"
BUNDLE=$DIR/bundle
[ -d "$BUNDLE" ] && owned "$BUNDLE" || die "Untrusted signed bundle directory"
for f in manifest.txt manifest.sig cudy-monitor-pro-aarch64 S99cudy-monitor update.sh detect-lan.sh; do
  [ -f "$BUNDLE/$f" ] && owned "$BUNDLE/$f" || die "Unsafe signed bundle member"
done
openssl dgst -sha256 -verify "$DIR/bridge-release.pem" -signature "$BUNDLE/manifest.sig" "$BUNDLE/manifest.txt" >/dev/null 2>&1 || die "Bundle signature invalid"
# Actual bridge performs platform/mount/owner read-only proof; no opkg mutation.
check=$(/bin/sh "$DIR/bridge.sh" --check) || die "Read-only platform/owner check failed"
printf '%s\n' "$check" | grep -qx 'Entware owner: standalone' || die "Only legacy standalone route allowed"
if [ "$MODE" = --check ]; then printf '%s\n' "$check"; echo "Bootstrap artifact signature and independent pins verified; no trust/config/service change."; exit 0; fi
# Public key is independently pinned; never overwrite a different existing
# trust anchor. Persist it for recovery even if later activation fails.
META=$SYSTEM_ROOT/opt/share/cudy-monitor
[ -d "$META" ] && owned "$META" || die "Monitor metadata directory unsafe"
TRUST=$META/trust
if [ ! -e "$TRUST" ] && [ ! -L "$TRUST" ]; then mkdir "$TRUST" || die "Cannot make private trust directory"; fi
[ -d "$TRUST" ] && owned "$TRUST" || die "Trust directory unsafe"
KEY=$TRUST/bridge-release.pem
if [ -e "$KEY" ] || [ -L "$KEY" ]; then
  [ -f "$KEY" ] && owned "$KEY" && [ "$(sha "$KEY")" = "$PUBLIC_KEY_SHA" ] || die "Different or unsafe trust anchor; no overwrite"
else
  TEMP=$(mktemp "$TRUST/.bridge-release.XXXXXX") || die "Cannot stage public trust key"
  trap 'rm -f "$TEMP"' EXIT HUP INT TERM
  cp "$DIR/bridge-release.pem" "$TEMP" && chmod 600 "$TEMP" && [ "$(sha "$TEMP")" = "$PUBLIC_KEY_SHA" ] || die "Cannot stage verified trust key"
  # Atomic no-overwrite publication; hardlink is same filesystem, fails if key appeared.
  ln "$TEMP" "$KEY" || die "Trust anchor changed concurrently"
  rm -f "$TEMP"; trap - EXIT HUP INT TERM
  sync
fi
echo "Verified public trust anchor retained locally. Begin reviewed signed standalone transaction."
exec /bin/sh "$DIR/bridge.sh" --apply "$BUNDLE"
