#!/bin/sh
# Isolated non-root-friendly --check smoke regression (no router mutation).
set -eu
ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
SCRIPT="$ROOT/scripts/easy-install.sh"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT HUP INT TERM
mkdir -p "$WORK/bin"
cat > "$WORK/bin/curl" <<'MOCK'
#!/bin/sh
echo 'Unexpected network call during platform --check' >&2
exit 71
MOCK
cat > "$WORK/bin/wget" <<'MOCK'
#!/bin/sh
echo 'Unexpected network call during platform --check' >&2
exit 71
MOCK
chmod +x "$WORK/bin/curl" "$WORK/bin/wget"
PATH="$WORK/bin:$PATH" sh "$SCRIPT" --check >"$WORK/out" 2>"$WORK/err"
grep -q 'platform diagnostics (read-only)' "$WORK/out"
grep -q 'CPU architecture:' "$WORK/out"
grep -q 'Detected system:' "$WORK/out"
grep -q 'Entware:' "$WORK/out"
grep -q 'Diagnosis:' "$WORK/out"
grep -q 'No network requests or router configuration changes' "$WORK/out"
[ ! -s "$WORK/err" ] || { cat "$WORK/err"; exit 1; }
# The read-only mode must refuse APK input and never create packages.
if sh "$SCRIPT" --check --file "$WORK/fixture.apk" >"$WORK/out2" 2>"$WORK/err2"; then
 echo 'Unexpected success for --check --file' >&2; exit 1
fi
grep -q '\-\-file is only valid' "$WORK/err2"
[ ! -e "$WORK/fixture.apk" ]
echo 'PASS: read-only platform diagnosis, no package fetch, invalid flags rejected'

# Deterministic platform fixtures. The production script has no environment
# override for system paths. Rewrite only a private copy's fixed probe root;
# exercise the real --check and fail-closed action dispatch in that copy.
FIXTURE=$WORK/root
COPY=$WORK/easy-fixture.sh
sed "s|^SYSTEM_ROOT=''$|SYSTEM_ROOT='$FIXTURE'|" "$SCRIPT" |
  sed '/^if \[ "$ROUTE" = native-apk \]; then$/i\
die "TEST: unexpected supported mutating dispatch"
' > "$COPY"
grep -qx "SYSTEM_ROOT='$FIXTURE'" "$COPY"
grep -qx 'die "TEST: unexpected supported mutating dispatch"' "$COPY"
export TEST_TRACE="$WORK/trace"
export TEST_MARKER="$WORK/untrusted-metadata-executed"
cat > "$WORK/bin/uname" <<'MOCK'
#!/bin/sh
printf '%s\n' "$TEST_ARCH"
MOCK
cat > "$WORK/bin/id" <<'MOCK'
#!/bin/sh
printf '%s\n' 0
MOCK
# A successful fetch would allow routing to a real installer. Fail and log
# every attempted network operation; unsupported action tests assert no trace.
for TOOL in curl wget; do
cat > "$WORK/bin/$TOOL" <<'MOCK'
#!/bin/sh
printf '%s\n' 'NETWORK' >> "$TEST_TRACE"
exit 71
MOCK
done
chmod +x "$WORK/bin/"*
export PATH="$WORK/bin:$PATH"
COUNT=0
reset_fixture() {
  # All removed paths are confined to the mktemp fixture root.
  rm -rf "$FIXTURE"
  mkdir -p "$FIXTURE/etc/init.d" "$FIXTURE/proc" "$FIXTURE/bin" "$FIXTURE/sbin" "$FIXTURE/usr/bin" "$FIXTURE/opt/bin" "$FIXTURE/opt/etc/init.d"
  # Remove these Entware directories by default; only the entware() fixture
  # creates them. This distinguishes no Entware from an incomplete mount.
  rmdir "$FIXTURE/opt/etc/init.d" "$FIXTURE/opt/etc" "$FIXTURE/opt/bin" "$FIXTURE/opt"
  : > "$FIXTURE/proc/mounts"
  : > "$TEST_TRACE"
  TEST_ARCH=aarch64; TEST_APK_ARCH=aarch64_cortex-a53; TEST_APK_STATUS=1
  TEST_OPKG_ARCH=aarch64-3.10; TEST_OPKG_STATUS=absent
  export TEST_ARCH TEST_APK_ARCH TEST_APK_STATUS TEST_OPKG_ARCH TEST_OPKG_STATUS
  elf64
}
elf64() {
  # ELF magic, class64 little-endian v1, padding, e_type + EM_AARCH64.
  printf '\177ELF\002\001\001\000\000\000\000\000\000\000\000\000\002\000\267\000' > "$FIXTURE/bin/busybox"
}
elfmipsel() {
  printf '\177ELF\001\001\001\000\000\000\000\000\000\000\000\000\002\000\010\000' > "$FIXTURE/bin/busybox"
}
elfmipsbe() {
  printf '\177ELF\001\002\001\000\000\000\000\000\000\000\000\000\000\002\000\010' > "$FIXTURE/bin/busybox"
}
openwrt() {
  cat > "$FIXTURE/etc/openwrt_release" <<EOF_RELEASE
DISTRIB_ID='OpenWrt'
DISTRIB_RELEASE='$1'
DISTRIB_TARGET='$2'
DISTRIB_ARCH='$3'
EOF_RELEASE
  printf 'ID=openwrt\nNAME=OpenWrt\n' > "$FIXTURE/etc/os-release"
}
apk() {
  cat > "$FIXTURE/sbin/apk" <<'MOCK'
#!/bin/sh
case "$*" in
  '--print-arch') printf '%s\n' "$TEST_APK_ARCH" ;;
  'info -e cudy-monitor-pro') exit "$TEST_APK_STATUS" ;;
  *) printf 'APK MUTATION %s\n' "$*" >> "$TEST_TRACE"; exit 72 ;;
esac
MOCK
  chmod +x "$FIXTURE/sbin/apk"
}
legacy_opkg() {
  cat > "$FIXTURE/bin/opkg" <<'MOCK'
#!/bin/sh
printf 'NATIVE OPKG %s\n' "$*" >> "$TEST_TRACE"
exit 72
MOCK
  chmod +x "$FIXTURE/bin/opkg"
}
entware() {
  mkdir -p "$FIXTURE/opt/bin" "$FIXTURE/opt/etc/init.d"
  printf '/dev/fixture %s ext4 rw,relatime 0 0\n' "$FIXTURE/opt" > "$FIXTURE/proc/mounts"
  cat > "$FIXTURE/opt/bin/opkg" <<'MOCK'
#!/bin/sh
case "$*" in
  'print-architecture') printf 'arch all 1\narch %s 10\n' "$TEST_OPKG_ARCH" ;;
  'status cudy-monitor-pro')
    case "$TEST_OPKG_STATUS" in
      absent) exit 0 ;;
      installed) printf 'Package: cudy-monitor-pro\nStatus: install ok installed\n' ;;
      *) exit 70 ;;
    esac ;;
  *) printf 'ENTWARE MUTATION %s\n' "$*" >> "$TEST_TRACE"; exit 72 ;;
esac
MOCK
  chmod +x "$FIXTURE/opt/bin/opkg"
}
keenetic() {
  printf 'ID=keeneticos\nNAME="KeeneticOS"\nVERSION_ID=5.1.8\n' > "$FIXTURE/etc/os-release"
}
check_case() {
  name=$1 route=$2 needle=$3
  sh "$COPY" --check >"$WORK/out" 2>"$WORK/err"
  grep -qx "Selected route: $route" "$WORK/out" || { echo "FAIL $name: wrong route"; cat "$WORK/out"; exit 1; }
  grep -Fq "$needle" "$WORK/out" || { echo "FAIL $name: missing $needle"; cat "$WORK/out"; exit 1; }
  [ ! -s "$WORK/err" ] && [ ! -s "$TEST_TRACE" ] || { echo "FAIL $name: unexpected side effect"; cat "$WORK/err" "$TEST_TRACE"; exit 1; }
  if [ "$route" = unsupported ]; then
    for action in --install --update --remove; do
      if sh "$COPY" "$action" >"$WORK/mut-out" 2>"$WORK/mut-err"; then
        echo "FAIL $name: $action unexpectedly succeeded"; exit 1
      fi
      grep -Fq 'Run --check for read-only diagnostics.' "$WORK/mut-err"
      [ ! -s "$TEST_TRACE" ] || { echo "FAIL $name: $action attempted network or package mutation"; cat "$TEST_TRACE"; exit 1; }
    done
  fi
  COUNT=$((COUNT+1))
  printf 'PASS fixture: %s\n' "$name"
}
reset_fixture; openwrt 25.12.6 mediatek/filogic aarch64_cortex-a53; apk
check_case 'ARM64 OpenWrt native APK' native-apk 'Userland ABI: arm64-le'
TEST_APK_ARCH=aarch64
check_case 'APK reports generic ARM64' native-apk 'Package architecture: aarch64_cortex-a53'
TEST_APK_ARCH=mipsel_24kc
check_case 'wrong native APK architecture' unsupported 'unknown or incompatible'
TEST_APK_ARCH=aarch64_cortex-a53; TEST_APK_STATUS=2
check_case 'native package database unavailable' unsupported 'ownership could not be verified'
TEST_APK_STATUS=1; touch "$FIXTURE/usr/bin/cudy-monitor-pro"
check_case 'unowned native monitor binary' unsupported 'without verified native APK ownership'
TEST_APK_STATUS=0
check_case 'native package already installed' native-apk 'Native monitor package: installed'
reset_fixture; openwrt 25.12.6 mediatek/filogic aarch64_cortex-a53; apk; legacy_opkg
check_case 'native package-manager ambiguity' unsupported 'both native package managers present'
reset_fixture; openwrt 24.10.5 mediatek/filogic aarch64_cortex-a53; legacy_opkg
check_case 'legacy native IPK' unsupported 'legacy OpenWrt native IPK'
entware
check_case 'legacy OpenWrt cannot fall back to Entware' unsupported 'legacy OpenWrt native IPK'
reset_fixture; openwrt 25.12.6 ramips/mt7621 mipsel_24kc; apk; TEST_ARCH=mips; TEST_APK_ARCH=mipsel; elfmipsel
check_case 'MIPSEL testing target, generic uname and APK arch' unsupported 'QA/testing target only'
TEST_APK_ARCH=mipsel_24kc
check_case 'MIPSEL testing target, exact APK arch' unsupported 'QA/testing target only'
elfmipsbe
check_case 'big-endian MIPS cannot match MIPSEL' unsupported 'unknown or incompatible'
reset_fixture; openwrt 25.12.6 mediatek/filogic aarch64_cortex-a53; apk; elfmipsel
check_case 'ARM64 kernel with mismatched userland' unsupported 'unknown or incompatible'
reset_fixture; openwrt 25.12.6 mediatek/filogic aarch64_cortex-a53; apk; rm "$FIXTURE/bin/busybox"
check_case 'missing ELF evidence' unsupported 'Userland ABI: unknown'
reset_fixture; openwrt 25.12.6 mediatek/filogic aarch64_cortex-a53; apk; entware; TEST_OPKG_STATUS=installed
check_case 'Entware package conflicts with native action' unsupported 'refusing conflicting native action'
TEST_OPKG_STATUS=absent; touch "$FIXTURE/opt/etc/init.d/S99cudy-monitor"
check_case 'Entware init file conflicts with native action' unsupported 'refusing conflicting native action'
rm "$FIXTURE/opt/etc/init.d/S99cudy-monitor"
check_case 'native APK allowed with unrelated Entware' native-apk 'Entware monitor package: absent'
reset_fixture; keenetic; entware
check_case 'Keenetic ARM64 persistent Entware' entware 'Package architecture: aarch64-3.10'
TEST_OPKG_STATUS=installed
check_case 'Entware IPK ownership visible' entware 'Entware monitor package: installed'
TEST_OPKG_STATUS=broken
check_case 'Entware package database unavailable' unsupported 'ownership could not be verified'
TEST_OPKG_STATUS=absent; TEST_OPKG_ARCH=mipsel-3.4
check_case 'Entware ABI mismatch' unsupported 'opkg architecture unsupported'
TEST_OPKG_ARCH=aarch64-3.10; : > "$FIXTURE/proc/mounts"
check_case 'stale Entware directory without mount' unsupported 'persistent writable Entware /opt mount not verified'
printf 'tmpfs %s tmpfs rw 0 0\n' "$FIXTURE/opt" > "$FIXTURE/proc/mounts"
check_case 'temporary Entware mount' unsupported 'persistent writable Entware /opt mount not verified'
printf '/dev/fixture %s ext4 ro 0 0\n' "$FIXTURE/opt" > "$FIXTURE/proc/mounts"
check_case 'read-only Entware mount' unsupported 'persistent writable Entware /opt mount not verified'
printf '/dev/fixture %s ext4 rw 0 0\n' "$FIXTURE/opt" > "$FIXTURE/proc/mounts"
touch "$FIXTURE/etc/init.d/cudy-monitor-pro"
check_case 'native init conflict with Entware' unsupported 'refusing conflicting Entware action'
reset_fixture; keenetic; entware; mv "$FIXTURE/opt" "$FIXTURE/usb"; ln -s "$FIXTURE/usb" "$FIXTURE/opt"
printf '/dev/fixture %s ext4 rw 0 0\n' "$FIXTURE/usb" > "$FIXTURE/proc/mounts"
check_case 'Keenetic /opt symlink to actual USB mount' entware 'Entware: mounted'
ln -s "$FIXTURE/usb/bin/opkg" "$FIXTURE/sbin/opkg"
check_case 'native alias to Entware opkg ignored' entware 'Package manager: Entware opkg'
reset_fixture; entware
check_case 'unknown Linux with Entware is not presumed Keenetic' unsupported 'unrecognized firmware'
touch "$FIXTURE/sbin/ndmc"; chmod +x "$FIXTURE/sbin/ndmc"
check_case 'native NDM marker with no os-release' entware 'native ndmc marker'
printf 'ID=debian\n' > "$FIXTURE/etc/os-release"
check_case 'known other firmware not overridden by ndmc' unsupported 'unrecognized firmware'
reset_fixture; openwrt 25.12.6 mediatek/filogic aarch64_cortex-a53; apk; keenetic
check_case 'conflicting firmware markers' unsupported 'conflicting firmware markers'
reset_fixture; openwrt 25.12.6 mediatek/filogic aarch64_cortex-a53; apk
printf "DISTRIB_ID='OpenWrt'\n" >> "$FIXTURE/etc/openwrt_release"
check_case 'duplicate OpenWrt metadata' unsupported 'lacks a valid DISTRIB_ID'
reset_fixture; openwrt 25.12.6 mediatek/filogic aarch64_cortex-a53; apk
# Shell syntax would execute if metadata were sourced, but must be rejected.
printf 'DISTRIB_ID=$(touch "$TEST_MARKER")\n' > "$FIXTURE/etc/openwrt_release"
check_case 'hostile metadata never evaluated' unsupported 'lacks a valid DISTRIB_ID'
[ ! -e "$TEST_MARKER" ]
reset_fixture; openwrt 25.12.SNAPSHOT mediatek/filogic aarch64_cortex-a53; apk
check_case 'unvalidated firmware version' unsupported 'only validated OpenWrt 25.12.x'
echo "PASS: $COUNT deterministic detection cases; all unsupported action variants refused without network or package mutation"
