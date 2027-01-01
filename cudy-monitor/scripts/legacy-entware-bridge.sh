#!/bin/sh
# Experimental offline transaction. Not wired to the public installer/UI.
# Existing IPK ownership must use a separate package-manager transaction.
set -eu
umask 077
SYSTEM_ROOT=''
# Production never uses caller-controlled PATH. Private tests rewrite only SYSTEM_ROOT.
if [ -z "$SYSTEM_ROOT" ]; then
  PATH=/sbin:/bin:/usr/sbin:/usr/bin; export PATH
  command -v stat >/dev/null 2>&1 && command -v readlink >/dev/null 2>&1 || { echo "ERROR: native trust path tools unavailable" >&2; exit 1; }
  PATH=$PATH:/opt/bin:/opt/sbin; export PATH
fi
ROOT=$SYSTEM_ROOT/opt
CONFIG=$ROOT/etc/cudy-monitor
META=$ROOT/share/cudy-monitor
BIN=$ROOT/bin/cudy-monitor-pro
INIT=$ROOT/etc/init.d/S99cudy-monitor
OPKG=$ROOT/bin/opkg
DB=$ROOT/lib/opkg/status
TX=$META/bridge-transaction
LEGACY_LOCK=$META/.update-lock
PROC=$SYSTEM_ROOT/proc
PIDFILE=$ROOT/var/run/cudy-monitor-pro.pid
TRUST_KEY=$META/trust/bridge-release.pem
# Must be set to verified maintainer public-key SHA256 at release bootstrap.
# Never accept a key from the candidate bundle or arbitrary environment input.
TRUST_KEY_SHA=unprovisioned
FILES='cudy-monitor-pro-aarch64 S99cudy-monitor update.sh detect-lan.sh'
die(){ echo "ERROR: $*" >&2; exit 1; }
MODE=${1:---check}
case "$MODE:$#" in --check:0|--check:1|--apply:2|--recover:1|--rollback:1) ;; *) die "Usage: legacy-entware-bridge.sh --check | --apply VERIFIED_BUNDLE_DIR | --recover | --rollback";; esac
for tool in awk grep sed sha256sum readlink od stat find sort cmp df du mktemp cp mv sync; do
  command -v "$tool" >/dev/null 2>&1 || die "Required local tool unavailable: $tool"
done
version_valid(){ printf '%s\n' "$1" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'; }
newer(){ awk -v a="$1" -v b="$2" 'BEGIN{split(a,x,".");split(b,y,".");for(i=1;i<=3;i++){if(x[i]+0>y[i]+0)exit 0;if(x[i]+0<y[i]+0)exit 1}exit 1}'; }
binary_version(){
  v=$("$1" --version 2>/dev/null) || return 1
  case "$v" in 'cudy-monitor-pro '*) v=${v#cudy-monitor-pro } ;; *) return 1 ;; esac
  version_valid "$v" || return 1
  echo "$v"
}
elf_arm64(){
  bytes=$(LC_ALL=C od -An -t u1 -N 20 "$1" 2>/dev/null) || return 1
  set -- $bytes
  [ "$#" -eq 20 ] && [ "$1 $2 $3 $4 $5 $6 $7 ${19} ${20}" = '127 69 76 70 2 1 1 183 0' ]
}
owner_record(){
  # Parse the actual local package database and the package-manager response
  # independently. Empty output from a broken manager is not proof of no owner.
  awk '
    BEGIN{RS="";FS="\n"}
    {
      pn=vn=an=sn=target=0;p=v=a=s=""
      for(i=1;i<=NF;i++){
        if($i~/^Package: /){pn++;p=substr($i,10);if(p=="cudy-monitor-pro")target++}
        if($i~/^Version: /){vn++;v=substr($i,10)}
        if($i~/^Architecture: /){an++;a=substr($i,15)}
        if($i~/^Status: /){sn++;s=substr($i,9)}
      }
      if(pn!=1||vn!=1||an!=1||sn!=1)bad=1
      if(target){
        matches++
        if(pn!=1||vn!=1||an!=1||sn!=1||s!~/^install [A-Za-z]+ installed$/||v!~/^[0-9]+\.[0-9]+\.[0-9]+-[0-9]+$/||a!="aarch64-3.10")bad=1
        else value="ipk " v " " a
      }
    }
    END{if(matches>1||bad)exit 1; if(matches==1)print value;else print "standalone"}
  '
}
# Root-owned canonical ancestors, not just leaves. /opt may itself be
# a firmware-owned symlink to a verified persistent mount; all resolved
# children must stay below that mount and be real root-owned directories.
trusted_dir(){
  [ -d "$1" ] && [ ! -L "$1" ] && [ "$(stat -c '%u' "$1")" = 0 ] &&
  case "$(stat -c '%a' "$1")" in [0-7][0145][0145]) true;; *) false;; esac
}
trusted_chain(){
  targetpath=$1
  case "$targetpath" in /*) ;; *) return 1;; esac
  case "$targetpath" in *[!A-Za-z0-9._/-]*) return 1;; esac
  basepath=$SYSTEM_ROOT
  if [ -n "$basepath" ]; then
    case "$targetpath" in "$basepath"|"$basepath"/*) ;; *) return 1;; esac
    trusted_dir "$basepath" || return 1
  else
    trusted_dir / || return 1
  fi
  remainder=${targetpath#"$basepath"}
  oldifs=$IFS; IFS=/; set -- $remainder; IFS=$oldifs
  walk=$basepath
  for component in "$@"; do
    [ -n "$component" ] || continue
    case "$component" in .|..) return 1;; esac
    walk=$walk/$component
    trusted_dir "$walk" || return 1
  done
}
trusted_layout(){
  canonical=$(readlink -f "$ROOT") || return 1
  [ -n "$canonical" ] && [ "$canonical" != / ] && trusted_chain "$canonical" || return 1
  for child in bin etc etc/init.d etc/cudy-monitor share share/cudy-monitor lib lib/opkg lib/opkg/info var var/run; do
    p="$ROOT/$child"
    [ "$(readlink -f "$p")" = "$canonical/$child" ] && trusted_dir "$p" || return 1
  done
  for child in share/cudy-monitor/trust share/cudy-monitor/signed-ota share/cudy-monitor/bridge-transaction; do
    p="$ROOT/$child"
    if [ -e "$p" ] || [ -L "$p" ]; then
      [ "$(readlink -f "$p")" = "$canonical/$child" ] && trusted_dir "$p" || return 1
    fi
  done
  opkg_resolved=$(readlink -f "$OPKG") || return 1
  case "$opkg_resolved" in "$canonical"/*) ;; *) return 1;; esac
  [ -f "$opkg_resolved" ] && [ -x "$opkg_resolved" ] && [ "$(stat -c '%u' "$opkg_resolved")" = 0 ] &&
    case "$(stat -c '%a' "$opkg_resolved")" in [0-7][0145][0145]) true;; *) false;; esac || return 1
  trusted_chain "${opkg_resolved%/*}" || return 1
  [ -f "$DB" ] && [ ! -L "$DB" ] && [ "$(stat -c '%u' "$DB")" = 0 ] &&
    case "$(stat -c '%a' "$DB")" in [0-7][0145][0145]) true;; *) false;; esac || return 1
  # Native/Entware fixed search paths only, no untrusted script/tool ancestor.
  # Fixture uses mocked tools with explicitly rewritten SYSTEM_ROOT.
  if [ -z "$SYSTEM_ROOT" ]; then
    proven_dirs='|'
    for tool in awk grep sed sha256sum readlink od stat find sort cmp df du mktemp cp mv sync uname id curl pidof openssl; do
      tp=$(command -v "$tool" 2>/dev/null) || return 1
      case "$tp" in /*) ;; *) return 1;; esac
      resolvedtool=$(readlink -f "$tp") || return 1
      [ -f "$resolvedtool" ] && [ "$(stat -c '%u' "$resolvedtool")" = 0 ] &&
        case "$(stat -c '%a' "$resolvedtool")" in [0-7][0145][0145]) true;; *) false;; esac || return 1
      toolparent=${resolvedtool%/*}
      case "$proven_dirs" in *"|$toolparent|"*) ;; *)
        trusted_chain "$toolparent" || return 1
        proven_dirs=$proven_dirs$toolparent'|';;
      esac
    done
  fi
}
platform_owner(){
  [ "$(uname -m)" = aarch64 ] || die "Entware ARM64 required"
  elf_arm64 "$SYSTEM_ROOT/bin/busybox" || die "ARM64 userland required"
  [ ! -e "$SYSTEM_ROOT/etc/openwrt_release" ] || die "Legacy OpenWrt Entware is not validated"
  # Positive compatible firmware evidence; native OpenWrt never falls back.
  if ! grep -Eq '^ID=(keenetic|keeneticos|keenetic-ported|"keenetic"|"keeneticos"|"keenetic-ported")$' "$SYSTEM_ROOT/etc/os-release" 2>/dev/null; then
    [ ! -e "$SYSTEM_ROOT/etc/os-release" ] && [ -x "$SYSTEM_ROOT/bin/ndmc" ] || die "Keenetic firmware not verified"
  fi
  [ ! -e "$SYSTEM_ROOT/usr/bin/cudy-monitor-pro" ] && [ ! -e "$SYSTEM_ROOT/etc/init.d/cudy-monitor-pro" ] || die "Conflicting native monitor"
  actual=$(readlink -f "$ROOT") || die "Entware mount unresolved"
  awk -v opt="$ROOT" -v real="$actual" '
    $2==opt||$2==real {n++;valid=($3!~/^(tmpfs|ramfs|devtmpfs|overlay|rootfs|squashfs)$/&&(","$4",")~/,rw,/)}
    END{exit !(n==1&&valid)}
  ' "$PROC/mounts" || die "Persistent writable Entware mount required"
  [ -x "$OPKG" ] && [ -f "$DB" ] && [ ! -L "$DB" ] && [ -s "$DB" ] || die "Local opkg ownership database unavailable"
  archs=$("$OPKG" print-architecture) || die "Cannot query Entware architecture"
  printf '%s\n' "$archs" | grep -Eq '^arch aarch64-3\.10 [0-9]+$' || die "Entware package ABI not verified"
  db_owner=$(owner_record < "$DB") || die "Ambiguous package database ownership"
  status=$("$OPKG" status cudy-monitor-pro 2>/dev/null) || die "Cannot query package ownership"
  manager_owner=$(printf '%s\n' "$status" | owner_record) || die "Ambiguous opkg package ownership"
  [ "$db_owner" = "$manager_owner" ] || die "Conflicting package ownership evidence"
  [ "$manager_owner" != standalone ] || [ -z "$status" ] || die "Unexpected nonempty package query result"
  # A different package name could also own an installation path. Check
  # local opkg file lists without asking opkg to change or reinstall anything.
  info=$ROOT/lib/opkg/info
  [ -d "$info" ] && [ ! -L "$info" ] || die "Package file ownership lists unavailable"
  seen=0
  for list in "$info"/*.list; do
    [ -e "$list" ] || continue
    [ -f "$list" ] && [ ! -L "$list" ] && [ "$(stat -c '%u' "$list")" = 0 ] &&
      case "$(stat -c '%a' "$list")" in [0-7][0145][0145]) true;; *) false;; esac || die "Unsafe package file list"
    if grep -Eq '^/?opt/(bin/cudy-monitor-pro|etc/init.d/S99cudy-monitor|share/cudy-monitor/(update.sh|detect-lan.sh|VERSION))$' "$list"; then
      [ "${list##*/}" = cudy-monitor-pro.list ] && [ "$db_owner" != standalone ] || die "Package-owned monitor file conflict"
      seen=1
    fi
  done
  [ "$db_owner" = standalone ] || [ "$seen" = 1 ] || die "IPK monitor file ownership incomplete"
  OWNER=$db_owner
}
trusted_layout || die "Untrusted Monitor or tool ancestor layout"
platform_owner
if [ "$MODE" = --check ]; then
  printf 'Entware owner: %s\n' "$OWNER"
  echo 'No network, package changes or service operations.'
  if [ "$OWNER" != standalone ]; then echo 'IPK requires package-managed transaction; no manual replacement.'; fi
  exit 0
fi
[ "$(id -u)" = 0 ] || die "Root required"
[ "$OWNER" = standalone ] || die "IPK is package-managed; manual replacement forbidden"
[ -d "$META" ] && [ ! -L "$META" ] && [ -d "$CONFIG" ] && [ ! -L "$CONFIG" ] || die "Monitor directories absent or unsafe"
# Recovery uses the saved bind, not a possibly damaged candidate config.
BIND_CONFIG=$CONFIG
[ "$MODE" != --recover ] || BIND_CONFIG=$TX/config.backup
[ -f "$BIND_CONFIG/bind" ] && [ ! -L "$BIND_CONFIG/bind" ] && [ "$(stat -c '%u' "$BIND_CONFIG/bind")" = 0 ] &&
  case "$(stat -c '%a' "$BIND_CONFIG/bind")" in [0-7][0145][0145]) true;; *) false;; esac || die "Stored bind missing or unsafe"
[ -f "$BIN" ] && [ ! -L "$BIN" ] && [ -x "$BIN" ] && [ -f "$INIT" ] && [ ! -L "$INIT" ] && [ -x "$INIT" ] || die "Standalone installation incomplete"
bind=$(cat "$BIND_CONFIG/bind")
case "$bind" in ''|*[!0-9.:]*|*:*:*) die "Stored bind invalid" ;; esac
IP=${bind%:*}; PORT=${bind##*:}
printf '%s\n' "$IP" | awk -F. 'NF!=4{exit 1}{for(i=1;i<=4;i++)if($i !~ /^[0-9]+$/||$i<0||$i>255)exit 1}' || die "Stored bind IP invalid"
case "$IP" in 127.*|10.*|192.168.*) ;; 172.*) n=$(printf '%s' "$IP" | cut -d. -f2); [ "$n" -ge 16 ] && [ "$n" -le 31 ] || die "Stored bind not private";; *) die "Stored bind not private";; esac
case "$PORT" in ''|*[!0-9]*) die "Stored port invalid";; esac
[ "$PORT" -ge 1 ] && [ "$PORT" -le 65535 ] || die "Stored port invalid"
command -v curl >/dev/null 2>&1 && command -v pidof >/dev/null 2>&1 || die "Local health utilities required"
# A valid legacy token is understood even by 1.2.30; preserve any marker.
# Missing/corrupt key under a marker is not safe for legacy rollback.
AUTH_KEY=
if [ -e "$BIND_CONFIG/access-token" ] || [ -L "$BIND_CONFIG/access-token" ]; then
  [ -f "$BIND_CONFIG/access-token" ] && [ ! -L "$BIND_CONFIG/access-token" ] &&
  [ "$(stat -c '%u:%a' "$BIND_CONFIG/access-token")" = 0:600 ] || die "Unsafe existing access key"
  AUTH_KEY=$(cat "$BIND_CONFIG/access-token")
  printf '%s\n' "$AUTH_KEY" | grep -Eq '^[0-9a-fA-F]{64}$' || die "Corrupted access key; legacy rollback unsafe"
fi
if [ -e "$BIND_CONFIG/access-token.enabled" ] || [ -L "$BIND_CONFIG/access-token.enabled" ]; then
  [ -f "$BIND_CONFIG/access-token.enabled" ] && [ ! -L "$BIND_CONFIG/access-token.enabled" ] &&
  [ "$(stat -c '%u:%a' "$BIND_CONFIG/access-token.enabled")" = 0:600 ] &&
  [ "$(cat "$BIND_CONFIG/access-token.enabled")" = 1 ] && [ -n "$AUTH_KEY" ] || die "Enabled auth marker without valid key; legacy rollback unsafe"
fi
dest(){
  case "$1" in
    cudy-monitor-pro-aarch64) echo "$BIN";;
    S99cudy-monitor) echo "$INIT";;
    update.sh|detect-lan.sh|VERSION|update.protocol) echo "$META/$1";;
    *) return 1;;
  esac
}
regular_owned(){
  [ -f "$1" ] && [ ! -L "$1" ] && [ "$(stat -c '%u' "$1")" = 0 ] &&
    case "$(stat -c '%a' "$1")" in [0-7][0145][0145]) true;; *) false;; esac
}
# Hash contents, names, modes and ownership of only the monitor config tree;
# never print token/key content or digests outside the private journal.
config_index(){
  directory=$1
  [ -d "$directory" ] && [ ! -L "$directory" ] || return 1
  # Temporary path list outside the config tree; find errors cannot hide
  # behind a pipeline. Reject names with newlines/whitespace before parsing.
  list=$(mktemp "$TX/config-list.XXXXXX") || return 1
  (
    cd "$directory" &&
    bad=$(find . -name '*[!A-Za-z0-9._-]*' -print) && [ -z "$bad" ] &&
    find . -print > "$list" &&
    LC_ALL=C sort "$list" > "$list.sorted" &&
    while IFS= read -r item; do
      [ ! -L "$item" ] || exit 1
      if [ -f "$item" ]; then
        hash=$(sha "$item") || exit 1
      elif [ -d "$item" ]; then hash=directory
      else exit 1
      fi
      attrs=$(stat -c '%a:%u:%g' "$item") || exit 1
      printf '%s %s %s\n' "$hash" "$attrs" "$item"
    done < "$list.sorted"
  ) || { rm -f "$list" "$list.sorted"; return 1; }
  rm -f "$list" "$list.sorted"
}
phase(){ cat "$TX/phase" 2>/dev/null || echo unknown; }
write_phase(){
  printf '%s\n' "$1" > "$TX/phase.new" &&
    mv -f "$TX/phase.new" "$TX/phase" && sync
}
# The pidfile must identify the unique known monitor process, never an
# arbitrary PID. Only then call the existing owned init stop/start helper.
# Verify live executable bytes without executing /proc/PID/exe.
running_proof(){
  expected_binary_hash=$1
  pids=$(pidof cudy-monitor-pro 2>/dev/null) || return 1
  set -- $pids
  [ "$#" -eq 1 ] || return 1
  case "$1" in ''|*[!0-9]*) return 1;; esac
  regular_owned "$PIDFILE" && [ "$(cat "$PIDFILE")" = "$1" ] &&
  [ "$(readlink "$PROC/$1/exe" 2>/dev/null)" = "$BIN" ] &&
  [ "$(sha "$PROC/$1/exe")" = "$expected_binary_hash" ] &&
  [ "$(readlink "$PROC/$1/exe" 2>/dev/null)" = "$BIN" ] &&
  [ "$(cat "$PIDFILE")" = "$1" ]
}
candidate_assets_match(){
  for af in $FILES; do
    adst=$(dest "$af") || return 1
    regular_owned "$adst" && [ "$(sha "$adst")" = "$(sha "$TX/next/$af")" ] || return 1
  done
}
# 1.2.30 and signed C4 candidate have deliberately different no-key self
# access: a router cannot impersonate a verified LAN client on its own IP.
# /health remains public and exact disk/live version is verified separately.
auth_healthy(){
  profile=$1
  url="http://$bind/api/service/action-status"
  code=$(curl --proto '=http' --noproxy '*' -sS --connect-timeout 2 --max-time 4 -o /dev/null -w '%{http_code}' "$url" 2>/dev/null) || return 1
  state=$(curl --proto '=http' --noproxy '*' -fsS --connect-timeout 2 --max-time 4 "http://$bind/api/auth/status" 2>/dev/null) || return 1
  if [ -z "$AUTH_KEY" ]; then
    if [ "$profile" = legacy ]; then
      [ "$state" = '{"enabled":false}' ] && [ "$code" = 200 ]; return
    fi
    [ "$state" = '{"enabled":false,"state":"disabled","bootstrap":"local_admin"}' ] || return 1
    case "$IP" in 127.*) [ "$code" = 200 ];; *) [ "$code" = 403 ];; esac
    return
  fi
  if [ "$profile" = legacy ]; then
    [ "$state" = '{"enabled":true}' ] || return 1
  else
    [ "$state" = '{"enabled":true,"state":"enabled"}' ] || return 1
  fi
  [ "$code" = 401 ] || return 1
  # Supply key through stdin config, never argv, stdout or log.
  code=$(printf 'header = "X-Monitor-Token: %s"\n' "$AUTH_KEY" |
    curl --config - --proto '=http' --noproxy '*' -sS --connect-timeout 2 --max-time 4 -o /dev/null -w '%{http_code}' "$url" 2>/dev/null) || return 1
  [ "$code" = 200 ]
}
healthy(){
  wanted=$1; expected=$2
  if [ "$wanted" = 1.2.30 ]; then profile=legacy; else profile=c4; fi
  regular_owned "$BIN" && [ "$(sha "$BIN")" = "$expected" ] &&
  [ "$(binary_version "$BIN")" = "$wanted" ] && running_proof "$expected" &&
  curl --proto '=http' --noproxy '*' -fsS --connect-timeout 2 --max-time 4 "http://$bind/health" 2>/dev/null | grep -qx ok && auth_healthy "$profile"
}
wait_health(){
  attempt=0
  while [ "$attempt" -lt 12 ]; do
    healthy "$1" "$2" && return 0
    attempt=$((attempt+1)); sleep 1
  done
  return 1
}
stop_monitor(){
  expected_bin=$1; expected_init=$2
  trusted_layout && platform_owner && [ "$OWNER" = standalone ] && regular_owned "$BIN" && regular_owned "$INIT" &&
    [ "$(sha "$BIN")" = "$expected_bin" ] && [ "$(sha "$INIT")" = "$expected_init" ] &&
    running_proof "$expected_bin" || return 1
  "$INIT" stop || return 1
  [ -z "$(pidof cudy-monitor-pro 2>/dev/null || :)" ] || return 1
}
# Same-filesystem staged copy + rename; old config files untouched by apply.
replace_file(){
  source=$1 target=$2 mode=$3
  tmp=$(mktemp "$target.bridge.XXXXXX") || return 1
  if ! cp -p "$source" "$tmp" || ! chmod "$mode" "$tmp" || ! mv -f "$tmp" "$target"; then
    rm -f "$tmp"; return 1
  fi
}
sha(){
  result=$(sha256sum "$1") || return 1
  hash=${result%% *}
  printf '%s\n' "$hash" | grep -Eq '^[a-f0-9]{64}$' || return 1
  printf '%s\n' "$hash"
}
close_lock(){
  [ -f "$LEGACY_LOCK" ] && [ "$(cat "$LEGACY_LOCK")" = "$(cat "$TX/lock-id")" ] || return 1
  rm -f "$LEGACY_LOCK"
}
check_config(){
  config_index "$CONFIG" > "$TX/config.current" &&
  cmp -s "$TX/config.index" "$TX/config.current"
}
check_c4_config(){
  config_index "$CONFIG" > "$TX/config.current" || return 1
  if [ -n "$AUTH_KEY" ] && [ ! -e "$TX/config.backup/access-token.enabled" ]; then
    # C4 startup adds only this marker for an existing valid legacy key.
    marker=$CONFIG/access-token.enabled
    [ -f "$marker" ] && [ ! -L "$marker" ] &&
      [ "$(stat -c '%u:%a' "$marker")" = 0:600 ] &&
      [ "$(sha "$marker")" = "$(printf '1\n' | sha256sum | awk '{print $1}')" ] || return 1
    marker_record="$(sha "$marker") $(stat -c '%a:%u:%g' "$marker") ./access-token.enabled"
    { cat "$TX/config.index"; printf '%s\n' "$marker_record"; } | LC_ALL=C sort -k3,3 > "$TX/config.expected.new" || return 1
    if [ -e "$TX/config.expected" ]; then
      cmp -s "$TX/config.expected" "$TX/config.expected.new" || return 1
    else
      mv "$TX/config.expected.new" "$TX/config.expected" && sync || return 1
    fi
    cmp -s "$TX/config.expected" "$TX/config.current"
  else
    cmp -s "$TX/config.index" "$TX/config.current"
  fi
}
rollback_config_matches(){
  if [ -f "$TX/keep-migrated-marker" ]; then
    [ "$(cat "$TX/keep-migrated-marker")" = 1 ] && check_c4_config
  else
    check_config
  fi
}
restore_config(){
  # Only when a candidate damaged configuration, and only from our private
  # verified snapshot. Preserve the exact C4 marker after explicit committed
  # rollback; a failed activation restores the exact original preflight config.
  rollback_config_matches && return 0
  [ ! -e "$TX/config.failed" ] && [ ! -e "$ROOT/etc/.cudy-monitor-bridge-restore" ] || return 1
  cp -pR "$TX/config.backup" "$ROOT/etc/.cudy-monitor-bridge-restore" || return 1
  expected_index=$TX/config.index
  if [ -f "$TX/keep-migrated-marker" ]; then
    [ "$(cat "$TX/keep-migrated-marker")" = 1 ] && [ -n "$AUTH_KEY" ] &&
      [ ! -e "$TX/config.backup/access-token.enabled" ] || return 1
    printf '1\n' > "$ROOT/etc/.cudy-monitor-bridge-restore/access-token.enabled" &&
      chmod 600 "$ROOT/etc/.cudy-monitor-bridge-restore/access-token.enabled" || return 1
    expected_index=$TX/config.expected
  fi
  config_index "$ROOT/etc/.cudy-monitor-bridge-restore" > "$TX/config.restore" &&
    cmp -s "$expected_index" "$TX/config.restore" || return 1
  if [ -e "$CONFIG" ]; then mv "$CONFIG" "$TX/config.failed" || return 1; fi
  mv "$ROOT/etc/.cudy-monitor-bridge-restore" "$CONFIG" || return 1
  rollback_config_matches
}
restore_previous(){
  trusted_layout && platform_owner && [ "$OWNER" = standalone ] && verify_staged || return 1
  previous=$(cat "$TX/previous-version") || return 1
  version_valid "$previous" || return 1
  # Check all backup evidence BEFORE stopping/replacing a working monitor.
  for name in $FILES VERSION update.protocol; do
    if [ -f "$TX/backup/$name" ]; then
      regular_owned "$TX/backup/$name" && [ ! -L "$TX/backup/$name.sha" ] || return 1
      checksum=$(sha "$TX/backup/$name") || return 1
      [ "$checksum" = "$(cat "$TX/backup/$name.sha")" ] || return 1
    elif [ -f "$TX/backup/$name.absent" ]; then
      case "$name" in cudy-monitor-pro-aarch64|S99cudy-monitor|VERSION) return 1;; esac
    else return 1
    fi
  done
  [ "$(binary_version "$TX/backup/cudy-monitor-pro-aarch64")" = "$previous" ] || return 1
  config_index "$TX/config.backup" > "$TX/config.restore-check" &&
    cmp -s "$TX/config.index" "$TX/config.restore-check" || return 1
  # Do not stop a process whose identity cannot be proven. A failed
  # verification leaves the journal/lock for explicit recovery.
  if [ -n "$(pidof cudy-monitor-pro 2>/dev/null || :)" ]; then
    if verify_previous_identity "$TX/next/manifest.txt" live; then
      stop_monitor "$(sha "$TX/backup/cudy-monitor-pro-aarch64")" "$(sha "$TX/backup/S99cudy-monitor")" || return 1
    elif candidate_assets_match; then
      stop_monitor "$(sha "$TX/next/cudy-monitor-pro-aarch64")" "$(sha "$TX/next/S99cudy-monitor")" || return 1
    else return 1
    fi
  fi
  for name in $FILES VERSION update.protocol; do
    target=$(dest "$name") || return 1
    if [ -f "$TX/backup/$name" ]; then
      mode=$(stat -c %a "$TX/backup/$name") || return 1
      replace_file "$TX/backup/$name" "$target" "$mode" || return 1
    elif [ -f "$TX/backup/$name.absent" ]; then
      rm -f "$target" || return 1
    else return 1
    fi
  done
  restore_config || return 1
  trusted_layout && platform_owner && [ "$OWNER" = standalone ] && verify_previous_identity "$TX/next/manifest.txt" live && "$INIT" start || return 1
  wait_health "$previous" "$(sha "$TX/backup/cudy-monitor-pro-aarch64")" || return 1
  rollback_config_matches || return 1
  write_phase rolled-back && close_lock && sync
}
# A 1.2.30 number is not enough: old binary and support bytes must match
# the separately approved signed source identity. The old standalone installer
# did not always install detect-lan.sh; that one file may be absent.
verify_previous_identity(){
  manifest=$1; layout=$2; oldline=6
  for oldname in $FILES; do
    signed=$(sed -n "${oldline}p" "$manifest")
    digest=${signed%% *}
    printf '%s\n' "$digest" | grep -Eq '^[a-f0-9]{64}$' || return 1
    [ "$signed" = "$digest  previous:$oldname" ] || return 1
    if [ "$layout" = live ]; then
      oldfile=$(dest "$oldname") || return 1
      if [ "$oldname" = detect-lan.sh ] && [ ! -e "$oldfile" ] && [ ! -L "$oldfile" ]; then
        oldline=$((oldline+1)); continue
      fi
    else
      oldfile=$TX/backup/$oldname
      if [ "$oldname" = detect-lan.sh ] && [ -f "$oldfile.absent" ] && [ ! -e "$oldfile" ]; then
        oldline=$((oldline+1)); continue
      fi
    fi
    regular_owned "$oldfile" && [ "$(sha "$oldfile")" = "$digest" ] || return 1
    oldline=$((oldline+1))
  done
}
# A recovery must use the exact signed staged candidate and independently
# pinned trust anchor, even though it restores local retained previous bytes.
verify_staged(){
  [ -d "$TX/next" ] && [ ! -L "$TX/next" ] || return 1
  for name in manifest.txt manifest.sig trust.pem $FILES; do
    regular_owned "$TX/next/$name" || return 1
    bytes=$(stat -c %s "$TX/next/$name") || return 1
    [ "$bytes" -gt 0 ] && [ "$bytes" -le 16777216 ] || return 1
  done
  regular_owned "$TX/next/update.protocol" && [ "$(sha "$TX/next/update.protocol")" = "$(printf 'monitor-signed-inbox-v1\n' | sha256sum | awk '{print $1}')" ] || return 1
  [ "$(sha "$TX/next/trust.pem")" = "$TRUST_KEY_SHA" ] || return 1
  M=$TX/next/manifest.txt
  openssl dgst -sha256 -verify "$TX/next/trust.pem" -signature "$TX/next/manifest.sig" "$M" >/dev/null 2>&1 || return 1
  [ "$(sed -n '1p' "$M")" = monitor-pro-bridge-c4-v2 ] &&
  [ "$(sed -n '2p' "$M")" = "version=$(cat "$TX/next-version")" ] &&
  [ "$(cat "$TX/previous-version")" = 1.2.30 ] &&
  [ "$(sed -n '3p' "$M")" = arch=aarch64-3.10 ] &&
  [ "$(sed -n '4p' "$M")" = channel=stable ] &&
  [ "$(sed -n '5p' "$M")" = layout=standalone ] &&
  [ "$(wc -l < "$M" | tr -d ' ')" = 13 ] && [ -z "$(sed -n '14p' "$M")" ] || return 1
  next=$(cat "$TX/next-version") || return 1
  version_valid "$next" && newer "$next" 1.2.30 || return 1
  verify_previous_identity "$M" backup || return 2
  line=10
  for name in $FILES; do
    [ "$(sed -n "${line}p" "$M")" = "$(sha "$TX/next/$name")  $name" ] || return 1
    line=$((line+1))
  done
}
# No production key is invented: release/bootstrap must provision and pin
# the maintainer public key separately. Fail before any mutation.
printf '%s\n' "$TRUST_KEY_SHA" | grep -Eq '^[a-f0-9]{64}$' || die "Bridge release trust anchor not provisioned"
regular_owned "$TRUST_KEY" && [ "$(sha "$TRUST_KEY")" = "$TRUST_KEY_SHA" ] || die "Bridge public key mismatch"
command -v openssl >/dev/null 2>&1 || die "OpenSSL signature verification unavailable"

# A retained transaction allows explicit rollback after success if the
# config hasn't been changed since upgrade, or recovery after interruption.
if [ "$MODE" = --recover ] || [ "$MODE" = --rollback ]; then
  [ -d "$TX" ] && [ ! -L "$TX" ] && [ "$(stat -c '%u:%a' "$TX")" = 0:700 ] || die "No owned transaction journal"
  state=$(phase)
  if verify_staged; then :; else
    rc=$?
    [ "$rc" != 2 ] || die "Recovery source identity mismatch; retained backup refused"
    die "Recovery signature verification failed"
  fi
  if [ "$MODE" = --recover ]; then
    case "$state" in activating|committed|rolled-back) ;; *) die "No recoverable active transaction";; esac
    lock=$(cat "$TX/lock-id") || die "Missing recovery lock"
    case "$lock" in 'monitor-bridge '*) pid=${lock#monitor-bridge } ;; *) die "Invalid recovery lock";; esac
    case "$pid" in ''|*[!0-9]*) die "Invalid recovery owner";; esac
    if kill -0 "$pid" 2>/dev/null; then die "Previous owner may still be alive; no concurrent recovery"; fi
    [ -f "$LEGACY_LOCK" ] && [ "$(cat "$LEGACY_LOCK")" = "$lock" ] || die "Recovery lock mismatch"
  else
    [ "$state" = committed ] || die "No committed previous version"
    # Never use the initial bridge to skip back across later signed generations.
    [ ! -e "$META/signed-ota/pending" ] && [ ! -L "$META/signed-ota/pending" ] || die "Repeatable updater has pending work"
    if [ -e "$META/signed-ota/current" ]; then
      [ "$(cat "$META/signed-ota/current")" = bootstrap ] || die "Use current signed generation rollback first"
    fi
    candidate_assets_match || die "Initial candidate assets changed"
    healthy "$(cat "$TX/next-version")" "$(sha "$TX/next/cudy-monitor-pro-aarch64")" || die "Initial candidate version no longer active"
    [ "$(sha "$META/update.protocol")" = "$(sha "$TX/next/update.protocol")" ] || die "Initial candidate protocol marker changed"
    check_c4_config || die "Configuration changed since update; automatic rollback would overwrite changes"
    (set -C; printf 'monitor-bridge %s\n' "$$" > "$LEGACY_LOCK") 2>/dev/null || die "Another update is running"
    cp "$LEGACY_LOCK" "$TX/lock-id" || die "Cannot journal rollback"
    if [ -n "$AUTH_KEY" ] && [ ! -e "$TX/config.backup/access-token.enabled" ]; then
      printf '1\n' > "$TX/keep-migrated-marker" && sync || die "Cannot journal migrated auth marker"
    fi
    write_phase activating || die "Cannot journal rollback"
  fi
  mkdir "$TX/recovery-lock" 2>/dev/null || die "Recovery already held; no concurrent recovery"
  if [ "$MODE" = --recover ] && { [ "$state" = committed ] || [ "$state" = rolled-back ]; }; then
    if [ "$state" = committed ]; then
      candidate_assets_match &&
      healthy "$(cat "$TX/next-version")" "$(sha "$TX/next/cudy-monitor-pro-aarch64")" && check_c4_config || die "Final candidate asset/health/config mismatch"
      [ "$(cat "$META/VERSION")" = "$(cat "$TX/next-version")" ] || die "Final candidate version metadata mismatch"
      [ "$(sha "$META/update.protocol")" = "$(sha "$TX/next/update.protocol")" ] || die "Final candidate protocol marker mismatch"
    else
      verify_previous_identity "$TX/next/manifest.txt" live &&
      healthy "$(cat "$TX/previous-version")" "$(sha "$TX/backup/cudy-monitor-pro-aarch64")" && rollback_config_matches || die "Final rollback health/config mismatch"
      for name in $FILES VERSION update.protocol; do
        if [ -f "$TX/backup/$name" ]; then [ "$(sha "$(dest "$name")")" = "$(cat "$TX/backup/$name.sha")" ] || die "Final rollback asset mismatch"
        else [ -f "$TX/backup/$name.absent" ] && [ ! -e "$(dest "$name")" ] || die "Final rollback absent-file mismatch"; fi
      done
    fi
    close_lock && rmdir "$TX/recovery-lock" && sync || die "Final lock recovery incomplete"
    echo "Verified final standalone state; stale transaction lock cleared."
    exit 0
  fi
  if restore_previous; then
    rmdir "$TX/recovery-lock" || die "Recovery completed but recovery lock retained"
  else
    rmdir "$TX/recovery-lock" || :
    die "ROLLBACK FAILED: retained private journal; no successful recovery claimed"
  fi
  echo "Previous standalone version restored and verified."
  exit 0
fi

BUNDLE=$2
[ -d "$BUNDLE" ] && [ ! -L "$BUNDLE" ] || die "Verified bundle directory required"
regular_owned "$META/VERSION" || die "Current version metadata unsafe"
previous=$(cat "$META/VERSION") || die "Current version metadata absent"
[ "$previous" = 1.2.30 ] || die "Only exact legacy standalone 1.2.30 evaluated"
[ ! -e "$META/update.protocol" ] && [ ! -L "$META/update.protocol" ] || die "Unexpected existing signed updater marker on legacy installation"
[ -f "$META/VERSION" ] && [ "$(cat "$META/VERSION")" = "$previous" ] || die "Installed metadata version mismatch"
[ ! -e "$TX" ] || die "Previous transaction retained; recover/archive before another migration"
[ ! -e "$META/signed-ota" ] && [ ! -L "$META/signed-ota" ] || die "Unexpected existing repeatable updater state"
# Before touching any monitor files, copy bounded input into private staging
# under the persistent owned directory; never execute bytes from caller path.
for name in manifest.txt manifest.sig $FILES; do
  [ -f "$BUNDLE/$name" ] && [ ! -L "$BUNDLE/$name" ] || die "Bundle asset missing or symlink"
done
available=$(df -Pk "$META" | awk 'NR==2{print $4}')
case "$available" in ''|*[!0-9]*) die "Cannot verify free space";; esac
need=4096
for name in manifest.txt manifest.sig $FILES; do
  size=$(stat -c %s "$BUNDLE/$name") || die "Asset size unavailable"
  [ "$size" -gt 0 ] && [ "$size" -le 16777216 ] || die "Invalid or oversized asset"
  need=$((need + (size + 1023)/1024))
done
config_size=$(du -sk "$CONFIG" | awk '{print $1}') || die "Cannot size configuration"
case "$config_size" in ''|*[!0-9]*) die "Cannot size configuration";; esac
# Reserve a config backup + possible restored copy; backup files and all
# candidate files plus one copy at destination when replacing atomically.
need=$((need * 2 + config_size * 2))
for name in $FILES VERSION update.protocol; do
  target=$(dest "$name")
  if [ -e "$target" ]; then
    size=$(stat -c %s "$target") || die "Cannot size previous asset"
    need=$((need+(size+1023)/1024))
  fi
done
[ "$available" -ge "$need" ] || die "Insufficient staging/rollback space"
mkdir "$TX" || die "Cannot acquire migration journal"
if ! (set -C; printf 'monitor-bridge %s\n' "$$" > "$LEGACY_LOCK") 2>/dev/null; then rmdir "$TX"; die "Another update is running"; fi
cp "$LEGACY_LOCK" "$TX/lock-id"
write_phase staging
finish(){
  result=$?
  trap - EXIT
  if [ "$(phase)" = activating ]; then
    if ! restore_previous; then
      echo 'ROLLBACK FAILED: retained private journal; no successful recovery claimed' >&2
      exit 1
    fi
    echo 'Update failed; previous version restored and verified' >&2
  elif [ "$(phase)" = staging ]; then
    # Stage failed before any monitor mutation. Retain the journal for
    # review, but release our lock so existing service stays operational.
    write_phase rejected && close_lock || exit 1
  fi
  exit "$result"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM
mkdir "$TX/next" "$TX/backup"
for name in manifest.txt manifest.sig $FILES; do
  cp "$BUNDLE/$name" "$TX/next/$name" || die "Cannot stage bundle"
  size=$(stat -c %s "$TX/next/$name") || die "Cannot size staged asset"
  [ "$size" -gt 0 ] && [ "$size" -le 16777216 ] || die "Staged asset size changed"
done
cp "$TRUST_KEY" "$TX/next/trust.pem" && [ "$(sha "$TX/next/trust.pem")" = "$TRUST_KEY_SHA" ] || die "Staged trust key mismatch"
M=$TX/next/manifest.txt
openssl dgst -sha256 -verify "$TX/next/trust.pem" -signature "$TX/next/manifest.sig" "$M" >/dev/null 2>&1 || die "Manifest signature invalid"
# Exact fixed line order and asset names; no shell evaluation or URL input.
[ "$(sed -n '1p' "$M")" = monitor-pro-bridge-c4-v2 ] &&
[ "$(sed -n '3p' "$M")" = arch=aarch64-3.10 ] &&
[ "$(sed -n '4p' "$M")" = channel=stable ] &&
[ "$(sed -n '5p' "$M")" = layout=standalone ] &&
[ "$(wc -l < "$M" | tr -d ' ')" = 13 ] && [ -z "$(sed -n '14p' "$M")" ] || die "Manifest layout/architecture/channel invalid"
vline=$(sed -n '2p' "$M")
case "$vline" in version=*) version=${vline#version=} ;; *) die "Missing target version";; esac
version_valid "$version" && newer "$version" "$previous" || die "Release not newer or invalid"
verify_previous_identity "$M" live || die "Legacy 1.2.30 binary or support identity differs from signed source"
old_bin_hash=$(sed -n '6p' "$M" | awk '{print $1}')
healthy "$previous" "$old_bin_hash" || die "Existing signed monitor version/health mismatch"
line=10
for name in $FILES; do
  digest=$(sed -n "${line}p" "$M")
  [ "$digest" = "$(sha "$TX/next/$name")  $name" ] || die "Signed asset digest mismatch: $name"
  line=$((line+1))
done
elf_arm64 "$TX/next/cudy-monitor-pro-aarch64" || die "Candidate ELF ABI mismatch"
chmod 700 "$TX/next/cudy-monitor-pro-aarch64"
[ "$(binary_version "$TX/next/cudy-monitor-pro-aarch64")" = "$version" ] || die "Candidate binary version mismatch"
for name in S99cudy-monitor update.sh detect-lan.sh; do
  [ "$(head -n1 "$TX/next/$name")" = '#!/bin/sh' ] || die "Invalid signed support script header"
done
[ "$(/bin/sh "$TX/next/update.sh" --protocol)" = monitor-signed-inbox-v1 ] || die "Signed updater protocol mismatch"
printf 'monitor-signed-inbox-v1\n' > "$TX/next/update.protocol"

printf '%s\n' "$version" > "$TX/next/VERSION"
printf '%s\n' "$previous" > "$TX/previous-version"
printf '%s\n' "$version" > "$TX/next-version"
for name in $FILES VERSION update.protocol; do
  target=$(dest "$name")
  if [ -e "$target" ] || [ -L "$target" ]; then
    regular_owned "$target" || die "Unsafe existing monitor-owned file"
    cp -p "$target" "$TX/backup/$name"
    sha "$TX/backup/$name" > "$TX/backup/$name.sha"
  else : > "$TX/backup/$name.absent"
  fi
done
config_index "$CONFIG" > "$TX/config.index" || die "Unsupported config tree"
cp -pR "$CONFIG" "$TX/config.backup" || die "Cannot back up configuration"
config_index "$TX/config.backup" > "$TX/config.backup.index" &&
  cmp -s "$TX/config.index" "$TX/config.backup.index" && check_config || die "Configuration snapshot mismatch"
# Agent and legacy updater must still agree on ownership before stopping.
platform_owner
[ "$OWNER" = standalone ] && verify_previous_identity "$M" live && verify_previous_identity "$M" backup &&
  healthy "$previous" "$(sha "$TX/backup/cudy-monitor-pro-aarch64")" || die "Ownership, source identity or process changed during staging"
write_phase activating || die "Cannot durably journal activation"
stop_monitor "$(sha "$TX/backup/cudy-monitor-pro-aarch64")" "$(sha "$TX/backup/S99cudy-monitor")" || die "Current signed monitor could not be safely stopped"
trusted_layout && platform_owner && [ "$OWNER" = standalone ] || die "Package ownership changed after stop; recovery required"
for name in $FILES VERSION update.protocol; do
  target=$(dest "$name")
  mode=755; [ "$name" != VERSION ] || mode=644; [ "$name" != update.protocol ] || mode=600
  replace_file "$TX/next/$name" "$target" "$mode" || die "Cannot atomically activate $name"
done
trusted_layout && platform_owner && [ "$OWNER" = standalone ] && candidate_assets_match && "$INIT" start || die "Candidate signed assets/start failed"
wait_health "$version" "$(sha "$TX/next/cudy-monitor-pro-aarch64")" || die "Candidate version or health verification failed"
check_c4_config || die "Candidate changed existing configuration beyond approved auth marker migration"
mkdir "$META/signed-ota" && chmod 700 "$META/signed-ota" || die "Cannot establish private repeatable updater state"
write_phase committed && close_lock && sync || die "Cannot complete journal"
echo "Updated standalone monitor to $version; verified previous backup retained."
