#!/bin/sh
# One-command Cudy Monitor Pro install/update/remove for validated ARM64 environments.
# Other targets are diagnosed without enabling untested installation routes.
# No DNS, routing, Wi-Fi, firewall, or unrelated Entware changes.
set -eu

BASE=https://raw.githubusercontent.com/stub11/cudy-monitor-pro/main
ACTION=${1:---install}
die() { echo "ERROR: $*" >&2; exit 1; }
case "$ACTION" in --install|--update|--remove|--check) ;; *) echo "Usage: sh easy-install.sh [--install|--update|--remove|--check] [--file /tmp/package.apk]" >&2; exit 2;; esac
LOCAL_APK=
if [ "${2:-}" = --file ] && [ -n "${3:-}" ] && [ "$#" -eq 3 ]; then
  [ "$ACTION" = --install ] || [ "$ACTION" = --update ] || die "--file is only valid with --install or --update"
  LOCAL_APK=$3
elif [ "$#" -gt 1 ]; then
  die "Usage: sh easy-install.sh [--install|--update|--remove|--check] [--file /tmp/package.apk]"
fi
fetch() {
  url=$1
  dest=$2
  if command -v curl >/dev/null 2>&1; then
    curl -fL --connect-timeout 8 --max-time 45 -o "$dest" "$url"
  elif [ -x /opt/bin/curl ]; then
    /opt/bin/curl -fL --connect-timeout 8 --max-time 45 -o "$dest" "$url"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$dest" "$url"
  elif [ -x /opt/bin/wget ]; then
    /opt/bin/wget -q -O "$dest" "$url"
  else
    die "wget or curl is required to download the installer."
  fi
}
# One detector for --check and all mutating actions. Never source OS metadata,
# never infer an ABI merely from uname, and never search Entware's PATH for a
# native package manager. SYSTEM_ROOT is a fixed literal; tests only rewrite a
# private copy of this script to read synthetic fixture files.
SYSTEM_ROOT=''
ROOT_PATH=${SYSTEM_ROOT%/}
OPENWRT_RELEASE=$ROOT_PATH/etc/openwrt_release
OS_RELEASE=$ROOT_PATH/etc/os-release
OPT=$ROOT_PATH/opt

# Read a unique, simple assignment. Reject duplicates and anything containing
# shell syntax. Values are data, not commands; don't print untrusted raw lines.
release_field() {
  [ -r "$1" ] || return 1
  awk -v key="$2" '
    index($0,key "=")==1 {
      count++
      v=substr($0,length(key)+2)
      q=substr(v,1,1)
      if ((q=="\047" || q=="\042") && substr(v,length(v),1)==q) v=substr(v,2,length(v)-2)
      if (v ~ /^[A-Za-z0-9._+\/-]+([ ][A-Za-z0-9._+\/-]+)*$/) value=v
    }
    END { if (count==1 && value!="") print value; else exit 1 }
  ' "$1"
}
# Inspect ELF e_ident and e_machine only; never execute the binary. BusyBox
# od is sufficient, including on an ARM64 kernel with 32-bit userspace.
elf_abi() {
  [ -r "$1" ] || return 1
  bytes=$(LC_ALL=C od -An -t u1 -N 20 "$1" 2>/dev/null) || return 1
  # Word splitting is intentional for the whitespace-separated numeric bytes.
  set -- $bytes
  [ "$#" -eq 20 ] && [ "$1 $2 $3 $4" = '127 69 76 70' ] && [ "$7" = 1 ] || return 1
  case "$5 $6 ${19} ${20}" in
    '2 1 183 0') echo arm64-le ;;
    '1 1 8 0') echo mipsel-32 ;;
    '1 2 0 8') echo mips-32-be ;;
    '1 1 40 0') echo arm-32-le ;;
    *) return 1 ;;
  esac
}
find_native_tool() {
  canonical_opt=$(readlink -f "$OPT" 2>/dev/null || echo "$OPT")
  [ -n "$canonical_opt" ] || canonical_opt=$OPT
  for native_dir in /sbin /usr/sbin /bin /usr/bin; do
    native_candidate=$ROOT_PATH$native_dir/$1
    [ -x "$native_candidate" ] || continue
    real_candidate=$(readlink -f "$native_candidate" 2>/dev/null) || return 1
    # Reject native aliases of Entware tools rather than invoking them.
    case "$real_candidate" in "$OPT"|"$OPT"/*|"$canonical_opt"|"$canonical_opt"/*) continue ;; esac
    printf '%s\n' "$native_candidate"
    return 0
  done
  return 1
}
opt_is_mounted() {
  [ -d "$OPT/etc/init.d" ] && [ -x "$OPT/bin/opkg" ] || return 1
  real_opt=$(readlink -f "$OPT" 2>/dev/null) || return 1
  [ -n "$real_opt" ] && [ "$real_opt" != "$ROOT_PATH/" ] || return 1
  # The mount must be an actual persistent, writable filesystem at /opt or
  # the resolved mountpoint (Keenetic can symlink /opt to USB). An ordinary
  # rootfs directory or a temporary/stale mount is not enough.
  awk -v opt="$OPT" -v real="$real_opt" '
    ($2==opt || $2==real) {
      count++
      valid=($3 !~ /^(tmpfs|ramfs|devtmpfs|overlay|rootfs|squashfs)$/ && ("," $4 ",") ~ /,rw,/)
    }
    END { exit !(count==1 && valid) }
  ' "$ROOT_PATH/proc/mounts" 2>/dev/null
}
probe_platform() {
  ARCH=$(uname -m 2>/dev/null || echo unknown)
  case "$ARCH" in aarch64|arm64|mips|mipsel|armv7l|arm|x86_64|i686|riscv64) ;; *) ARCH=unknown ;; esac
  USER_ABI=$(elf_abi "$ROOT_PATH/bin/busybox" || elf_abi "$ROOT_PATH/bin/sh" || echo unknown)
  SYSTEM='unknown Linux'
  VERSION=unknown
  TARGET=unknown
  PACKAGE_ARCH=unknown
  PACKAGE_MANAGER=none
  NATIVE_APK_ARCH=unknown
  ROUTE=unsupported
  REASON='unrecognized firmware; no installation path selected'
  ENTWARE=absent
  ENT_ARCH=unknown
  ENT_PACKAGE=absent
  NATIVE_PACKAGE=absent
  ENT_FILES=no
  NATIVE_FILES=no
  NATIVE_APK=$(find_native_tool apk || true)
  NATIVE_OPKG=$(find_native_tool opkg || true)
  OS_ID=$(release_field "$OS_RELEASE" ID || true)
  OS_NAME=$(release_field "$OS_RELEASE" NAME || true)
  [ ! -e "$OPT/bin/cudy-monitor-pro" ] && [ ! -e "$OPT/etc/init.d/S99cudy-monitor" ] || ENT_FILES=yes
  [ ! -e "$ROOT_PATH/usr/bin/cudy-monitor-pro" ] && [ ! -e "$ROOT_PATH/etc/init.d/cudy-monitor-pro" ] || NATIVE_FILES=yes
  if opt_is_mounted; then
    ENTWARE=mounted
    # Entware's actual package manager and only read-only metadata commands.
    if ent_arches=$("$OPT/bin/opkg" print-architecture 2>/dev/null); then
      if printf '%s\n' "$ent_arches" | awk '$1=="arch" && $2=="aarch64-3.10" && $3 ~ /^[0-9]+$/ {found=1} END{exit !found}'; then
        ENT_ARCH=aarch64-3.10
      elif printf '%s\n' "$ent_arches" | awk '$1=="arch" && $2 ~ /^mipsel([_-].+)?$/ && $3 ~ /^[0-9]+$/ {found=1} END{exit !found}'; then
        ENT_ARCH=mipsel-reported
      fi
    fi
    if ent_status=$("$OPT/bin/opkg" status cudy-monitor-pro 2>/dev/null); then
      if printf '%s\n' "$ent_status" | grep -q '^Status:.* installed$'; then
        ENT_PACKAGE=installed
      elif [ -n "$ent_status" ]; then
        ENT_PACKAGE=unknown
      fi
    else
      ENT_PACKAGE=unknown
    fi
  elif [ -e "$OPT/bin/opkg" ] || [ -d "$OPT/etc/init.d" ] || [ "$ENT_FILES" = yes ]; then
    ENTWARE='incomplete/unverified mount'
  fi
  if [ -n "$NATIVE_APK" ]; then
    if "$NATIVE_APK" info -e cudy-monitor-pro >/dev/null 2>&1; then
      NATIVE_PACKAGE=installed
    else
      info_rc=$?
      [ "$info_rc" = 1 ] || NATIVE_PACKAGE=unknown
    fi
  fi
  if [ -f "$OPENWRT_RELEASE" ]; then
    # /etc/openwrt_release itself is not proof: require an exact OpenWrt ID.
    [ "$(release_field "$OPENWRT_RELEASE" DISTRIB_ID || true)" = OpenWrt ] || {
      SYSTEM='unrecognized OpenWrt metadata'; REASON='OpenWrt marker lacks a valid DISTRIB_ID'; return 0;
    }
    case "$OS_ID" in ""|openwrt|OpenWrt) ;; *)
      SYSTEM='conflicting firmware markers'; REASON='OpenWrt and other firmware markers both present'; return 0;; esac
    case "$OS_NAME" in Keenetic*) SYSTEM='conflicting firmware markers'; REASON='OpenWrt and Keenetic markers both present'; return 0;; esac
    SYSTEM=OpenWrt
    VERSION=$(release_field "$OPENWRT_RELEASE" DISTRIB_RELEASE || echo unknown)
    TARGET=$(release_field "$OPENWRT_RELEASE" DISTRIB_TARGET || echo unknown)
    PACKAGE_ARCH=$(release_field "$OPENWRT_RELEASE" DISTRIB_ARCH || echo unknown)
    if [ -n "$NATIVE_APK" ] && [ -n "$NATIVE_OPKG" ]; then
      PACKAGE_MANAGER='conflicting native apk/opkg'
      REASON='both native package managers present; refusing ambiguous route'
      return 0
    elif [ -n "$NATIVE_APK" ]; then
      PACKAGE_MANAGER='native apk'
      apk_arch=$("$NATIVE_APK" --print-arch 2>/dev/null || echo unknown)
      case "$apk_arch" in aarch64_cortex-a53|aarch64|mipsel_24kc|mipsel) NATIVE_APK_ARCH=$apk_arch ;; esac
    elif [ -n "$NATIVE_OPKG" ]; then
      PACKAGE_MANAGER='native opkg (IPK)'
      REASON='legacy OpenWrt native IPK is diagnostic only; not validated for installation'
      return 0
    else
      REASON='OpenWrt native apk unavailable; Entware fallback is forbidden'
      return 0
    fi
    printf '%s\n' "$VERSION" | grep -Eq '^25\.12\.[0-9]+$' || { REASON='only validated OpenWrt 25.12.x APK family is selected'; return 0; }
    case "$ARCH:$USER_ABI:$TARGET:$PACKAGE_ARCH:$NATIVE_APK_ARCH" in
      aarch64:arm64-le:mediatek/filogic:aarch64_cortex-a53:aarch64_cortex-a53|aarch64:arm64-le:mediatek/filogic:aarch64_cortex-a53:aarch64|arm64:arm64-le:mediatek/filogic:aarch64_cortex-a53:aarch64_cortex-a53|arm64:arm64-le:mediatek/filogic:aarch64_cortex-a53:aarch64)
        ;;
      mips:mipsel-32:ramips/mt7621:mipsel_24kc:mipsel_24kc|mips:mipsel-32:ramips/mt7621:mipsel_24kc:mipsel|mipsel:mipsel-32:ramips/mt7621:mipsel_24kc:mipsel_24kc|mipsel:mipsel-32:ramips/mt7621:mipsel_24kc:mipsel)
        REASON='MIPSEL mt7621 APK is a QA/testing target only; install/update/remove refused'; return 0;;
      *) REASON='kernel/userland ELF, OpenWrt target, package ABI or native apk architecture is unknown or incompatible'; return 0;;
    esac
    if [ "$ENT_FILES" = yes ] || [ "$ENT_PACKAGE" != absent ] || [ "$ENTWARE" = 'incomplete/unverified mount' ]; then
      REASON='Entware monitor present or ownership/mount cannot be verified; refusing conflicting native action'
      return 0
    fi
    [ "$NATIVE_PACKAGE" != unknown ] || { REASON='native package ownership could not be verified'; return 0; }
    [ "$NATIVE_FILES" = no ] || [ "$NATIVE_PACKAGE" = installed ] || {
      REASON='native monitor files exist without verified native APK ownership'; return 0;
    }
    ROUTE=native-apk
    REASON='native OpenWrt ARM64 APK installation path available (verified platform metadata)'
    return 0
  fi
  # Prefer explicit firmware metadata. Some NDM/KeeneticOS builds omit
  # os-release; an executable native ndmc is a positive NDM marker, not a
  # claim that a particular Keenetic Ported release was identified.
  case "$OS_ID:$OS_NAME" in
    keenetic:*|keeneticos:*|keenetic-ported:*|:KeeneticOS|:Keenetic|:Keenetic\ Ported) SYSTEM='Keenetic/NDM';;
    *)
      if [ -z "$OS_ID" ] && [ -n "$(find_native_tool ndmc || true)" ]; then
        SYSTEM='NDM/Keenetic-compatible (native ndmc marker)'
      else
        return 0
      fi ;;
  esac
  VERSION=$(release_field "$OS_RELEASE" VERSION_ID || echo unknown)
  PACKAGE_MANAGER='Entware opkg'
  PACKAGE_ARCH=$ENT_ARCH
  [ "$ENTWARE" = mounted ] || { REASON='persistent writable Entware /opt mount not verified'; return 0; }
  [ "$NATIVE_FILES" = no ] && [ "$NATIVE_PACKAGE" = absent ] || {
    REASON='native monitor files or package ownership detected; refusing conflicting Entware action'; return 0;
  }
  [ "$ENT_PACKAGE" != unknown ] || { REASON='Entware package ownership could not be verified'; return 0; }
  case "$ARCH:$USER_ABI:$ENT_ARCH" in
    aarch64:arm64-le:aarch64-3.10) ;;
    *) REASON='Entware CPU/userland ABI or opkg architecture unsupported (ARM64 aarch64-3.10 required)'; return 0;;
  esac
  ROUTE=entware
  REASON='Entware standalone installation path available (verified platform metadata)'
}

probe_platform
# --check must stay offline and read-only, with stable coarse diagnostics
# and no raw package metadata, addresses, tokens, serial numbers or mounts.
if [ "$ACTION" = --check ]; then
  echo "Cudy Monitor Pro — platform diagnostics (read-only)"
  echo "CPU architecture: $ARCH"
  echo "Userland ABI: $USER_ABI"
  echo "Detected system: $SYSTEM"
  echo "Firmware version: $VERSION"
  echo "Firmware target: $TARGET"
  echo "Package architecture: $PACKAGE_ARCH"
  echo "Native APK architecture: $NATIVE_APK_ARCH"
  echo "Package manager: $PACKAGE_MANAGER"
  echo "Entware: $ENTWARE"
  echo "Entware monitor package: $ENT_PACKAGE; files: $ENT_FILES"
  echo "Native monitor package: $NATIVE_PACKAGE; files: $NATIVE_FILES"
  echo "Diagnosis: $REASON"
  echo "Selected route: $ROUTE"
  echo "No network requests or router configuration changes were made."
  exit 0
fi
[ "$(id -u)" = 0 ] || die "Run as root in the router's Linux shell."
[ "$ROUTE" != unsupported ] || die "$REASON. Run --check for read-only diagnostics."

if [ "$ROUTE" = native-apk ]; then
  if [ "$ACTION" = --remove ]; then
    if [ "$NATIVE_PACKAGE" != installed ]; then
      echo "Cudy Monitor Pro native OpenWrt package is not installed."
      exit 0
    fi
    echo "Removing ONLY native OpenWrt package cudy-monitor-pro..."
    "$NATIVE_APK" del cudy-monitor-pro || die "Package removal failed."
    echo "Removed. Configuration /etc/cudy-monitor-pro was left unchanged."
    exit 0
  fi
  if [ "$ACTION" = --update ] && [ "$NATIVE_PACKAGE" != installed ]; then
    die "Native OpenWrt package is not installed. Use --install."
  fi
  echo "OpenWrt: using native APK package installer."
  WORK=$(mktemp -d /tmp/cudy-monitor-openwrt-install.XXXXXX) || die "Cannot create installer staging directory."
  FILE=$WORK/install.sh
  trap 'rm -f "$FILE"; rmdir "$WORK"' EXIT
  trap 'exit 1' HUP INT TERM
  fetch "$BASE/packaging/openwrt/install-openwrt.sh" "$FILE"
  # Keep the child installer on exactly the native apk selected by the probe.
  # In particular, never dispatch to an Entware shadow from the login PATH.
  PATH="$(dirname "$NATIVE_APK"):/sbin:/usr/sbin:/bin:/usr/bin"
  export PATH
  [ "$(command -v apk 2>/dev/null)" = "$NATIVE_APK" ] || die "Native apk changed during preflight."
  if [ -n "$LOCAL_APK" ]; then /bin/sh "$FILE" --file "$LOCAL_APK"; else /bin/sh "$FILE"; fi
elif [ "$ROUTE" = entware ]; then
  [ -z "$LOCAL_APK" ] || die "--file APK is only for native OpenWrt."
  BIN=/opt/bin/cudy-monitor-pro
  INIT=/opt/etc/init.d/S99cudy-monitor
  META=/opt/share/cudy-monitor
  PACKAGED=0
  [ "$ENT_PACKAGE" != installed ] || PACKAGED=1
  if [ "$ACTION" = --remove ]; then
    if [ "$PACKAGED" = 1 ]; then
      echo "Removing Entware IPK via its package manager (other Entware packages are untouched)..."
      /opt/bin/opkg remove cudy-monitor-pro || die "Entware package removal failed."
    elif [ -x "$BIN" ] || [ -f "$INIT" ]; then
      echo "Removing standalone Cudy Monitor Pro files only..."
      [ ! -x "$INIT" ] || "$INIT" stop || die "Monitor service could not stop. No files removed."
      rm -f "$BIN" "$BIN.previous" "$BIN.failed" "$INIT" \
        "$META/update.sh" "$META/VERSION" "$META/detect-lan.sh" "$META/openwrt-procd" \
        /opt/var/run/cudy-monitor-pro.pid
    else
      echo "Cudy Monitor Pro is not installed."
      exit 0
    fi
    echo "Removed. Saved settings in /opt/etc/cudy-monitor are preserved."
    exit 0
  fi
  if [ "$ACTION" = --update ]; then
    [ -x "$BIN" ] || die "Monitor is not installed. Use --install."
    [ "$PACKAGED" = 0 ] || die "Monitor installed with opkg IPK. Update with the Entware opkg package manager to keep package records consistent."
  fi
  [ "$PACKAGED" = 0 ] || die "Entware IPK is installed: avoid mixing opkg and script installation methods."
  echo "Keenetic Ported / Entware: installing or updating standalone monitor."
  mkdir -p /opt/tmp
  WORK=$(mktemp -d /opt/tmp/cudy-monitor-entware-install.XXXXXX) || die "Cannot create installer staging directory."
  FILE=$WORK/install.sh
  trap 'rm -f "$FILE"; rmdir "$WORK"' EXIT
  trap 'exit 1' HUP INT TERM
  fetch "$BASE/cudy-monitor/scripts/install.sh" "$FILE"
  if [ "$ACTION" = --update ] || [ -f /opt/etc/cudy-monitor/bind ]; then
    /bin/sh "$FILE" --local
  else
    /bin/sh "$FILE" --lan
  fi
else
  die "No supported installation route selected."
fi
