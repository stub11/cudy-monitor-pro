#!/bin/sh
# Experimental repeatable signed C4 standalone updater, staged inbox only.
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
BOOT=$META/bridge-transaction
STATE=$META/signed-ota
INBOX=$STATE/inbox
TX=
CURRENT_FILE=$STATE/current
PENDING_FILE=$STATE/pending
LEGACY_LOCK=$META/.update-lock
FRESH_INSTALL_LOCK=$ROOT/share/.monitor-fresh-lock
PROC=$SYSTEM_ROOT/proc
PIDFILE=$ROOT/var/run/cudy-monitor-pro.pid
TRUST_KEY=$META/trust/bridge-release.pem
PROTOCOL_MARKER=$META/update.protocol
# Must be set to verified maintainer public-key SHA256 at release bootstrap.
# Never accept a key from the candidate bundle or arbitrary environment input.
TRUST_KEY_SHA=unprovisioned
ARCH=aarch64
ABI=aarch64-3.10
BINARY_NAME=cudy-monitor-pro-aarch64
FILES="$BINARY_NAME S99cudy-monitor update.sh detect-lan.sh"
die(){ echo "ERROR: $*" >&2; exit 1; }
MODE=${1:---check}
if [ "$MODE" = --protocol ] && [ "$#" = 1 ]; then printf 'monitor-signed-inbox-v1\n'; exit 0; fi
case "$MODE:$#" in --check:0|--check:1|--apply:2|--recover:1|--rollback-check:1|--rollback:1|--rollback:3) ;;
  *) die "Usage: signed-standalone-ota.sh --check | --apply EXACT_TARGET_VERSION | --rollback-check | --rollback [EXACT_CURRENT EXACT_PREVIOUS] | --recover";;
esac
REQUESTED_TARGET=${2:-}
ROLLBACK_EXPLICIT=0
ROLLBACK_EXPECT_CURRENT=
ROLLBACK_EXPECT_PREVIOUS=
if [ "$MODE" = --rollback ] && [ "$#" = 3 ]; then
  ROLLBACK_EXPLICIT=1
  ROLLBACK_EXPECT_CURRENT=$2
  ROLLBACK_EXPECT_PREVIOUS=$3
fi
for tool in awk grep sed sha256sum readlink od stat find sort cmp df du mktemp cp mv sync; do
  command -v "$tool" >/dev/null 2>&1 || die "Required local tool unavailable: $tool"
done
version_valid(){ [ "${#1}" -le 29 ] && printf '%s\n' "$1" | grep -Eq '^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$'; }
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
elf_arch(){
  bytes=$(LC_ALL=C od -An -t u1 -N 20 "$1" 2>/dev/null) || return 1
  set -- $bytes; [ "$#" = 20 ] && [ "$1 $2 $3 $4 $6 $7" = '127 69 76 70 1 1' ] || return 1
  case "$5:${19}:${20}" in 2:183:0) echo aarch64;; 1:8:0) echo mipsel;; *) return 1;; esac
}
# MIPSEL package/standalone assets use the actually built MIPS32r2 o32
# soft-float static ELF. Native userland arch detection alone is insufficient
# for a signed update candidate: refuse unsupported ABI or PT_INTERP.
elf_mips_static(){
  ef=$1; size=$(stat -c %s "$ef") || return 1
  [ "$size" -ge 108 ] && [ "$size" -le 16777216 ] || return 1
  header=$(LC_ALL=C od -An -v -t u1 -N 52 "$ef" 2>/dev/null) || return 1
  fields=$(printf '%s\n' "$header" | awk -v size="$size" '
    {for(i=1;i<=NF;i++){if($i!~/^[0-9]+$/||$i>255)bad=1;b[++n]=$i}}
    END{if(bad||n!=52||b[1]!=127||b[2]!=69||b[3]!=76||b[4]!=70||b[5]!=1||b[6]!=1||b[7]!=1||b[17]!=2||b[18]!=0||b[19]!=8||b[20]!=0||b[37]!=5||b[38]!=16||b[39]!=0||b[40]!=112||b[41]!=52||b[42]!=0||b[43]!=32||b[44]!=0)exit 1;
      ph=b[29]+256*b[30]+65536*b[31]+16777216*b[32];count=b[45]+256*b[46];if(ph<52||count<1||count>32||ph+count*32>size)exit 1;print ph " " count}') || return 1
  set -- $fields; [ "$#" = 2 ] || return 1; ph=$1; count=$2
  table=$(LC_ALL=C od -An -v -t u1 -j "$ph" -N "$((count*32))" "$ef" 2>/dev/null) || return 1
  offset=$(printf '%s\n' "$table" | awk -v count="$count" -v size="$size" '
    {for(i=1;i<=NF;i++){if($i!~/^[0-9]+$/||$i>255)bad=1;b[++n]=$i}}
    END{if(bad||n!=count*32)exit 1;for(i=1;i<=n;i+=32){if(b[i]==3&&b[i+1]==0&&b[i+2]==0&&b[i+3]==0)exit 1;
      if(b[i]==3&&b[i+1]==0&&b[i+2]==0&&b[i+3]==112){found++;off=b[i+4]+256*b[i+5]+65536*b[i+6]+16777216*b[i+7];fs=b[i+16]+256*b[i+17]+65536*b[i+18]+16777216*b[i+19];if(fs!=24||off<52||off+24>size)exit 1}}
      if(found!=1)exit 1;print off}') || return 1
  abi=$(LC_ALL=C od -An -v -t u1 -j "$offset" -N 24 "$ef" 2>/dev/null) || return 1
  set -- $abi
  [ "$*" = '0 0 32 2 1 0 0 3 0 0 0 0 0 0 0 0 1 0 0 0 0 0 0 0' ]
}
elf_selected(){ if [ "$ARCH" = aarch64 ]; then elf_arm64 "$1"; else elf_mips_static "$1"; fi; }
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
  if [ -e "$STATE/fresh" ] || [ -L "$STATE/fresh" ]; then
    private_dir "$STATE/fresh" || die "Fresh lineage directory unsafe"
    native_shell=$(readlink -f "$SYSTEM_ROOT/bin/sh") || die "Native shell unresolved"
    case "$native_shell" in "$ROOT"/*) die "Native shell outside firmware";; esac
    safe_file "$native_shell" && trusted_chain "${native_shell%/*}" || die "Native shell unsafe"
    ARCH=$(elf_arch "$native_shell") || die "Native userland ELF not verified"
    case "$ARCH:$(uname -m)" in
      aarch64:aarch64) ABI=aarch64-3.10;;
      mipsel:mips|mipsel:mipsel) ABI=mipsel-3.4; grep -Ei '^isa[[:space:]]*:.*mips32r2' "$PROC/cpuinfo" >/dev/null || die "MIPS32r2 ISA not verified";;
      *) die "Kernel/userland architecture mismatch";;
    esac
    uname -r | awk -F. '{if($0!~/^[0-9]+\.[0-9]+([.-]|$)/)exit 1;m=$2;sub(/[^0-9].*/,"",m);if($1>4||($1==4&&m>=9))ok=1}END{exit !ok}' || die "Kernel below fresh preflight minimum"
    native_ndm=;for d in /sbin /usr/sbin /bin /usr/bin; do p=$SYSTEM_ROOT$d/ndmc; [ -x "$p" ] || continue; rr=$(readlink -f "$p") || continue; case "$rr" in "$ROOT"/*) continue;; esac; safe_file "$rr" && trusted_chain "${rr%/*}" || continue; native_ndm=$rr;break;done
    [ -n "$native_ndm" ] || die "Native NDM unavailable"
    for d in /sbin /usr/sbin /bin /usr/bin; do [ ! -e "$SYSTEM_ROOT$d/uci" ] && [ ! -L "$SYSTEM_ROOT$d/uci" ] || die "Conflicting firmware tool";done
  else
    [ "$(uname -m)" = aarch64 ] || die "Legacy Entware ARM64 required"
    elf_arm64 "$SYSTEM_ROOT/bin/busybox" || die "ARM64 userland required"
    ARCH=aarch64; ABI=aarch64-3.10
  fi
  BINARY_NAME=cudy-monitor-pro-$ARCH; FILES="$BINARY_NAME S99cudy-monitor update.sh detect-lan.sh"
  [ ! -e "$SYSTEM_ROOT/etc/openwrt_release" ] || die "Legacy OpenWrt Entware is not validated"
  # Positive compatible firmware evidence; native OpenWrt never falls back.
  if ! grep -Eq '^ID=(keenetic|keeneticos|keenetic-ported|"keenetic"|"keeneticos"|"keenetic-ported")$' "$SYSTEM_ROOT/etc/os-release" 2>/dev/null; then
    [ ! -e "$SYSTEM_ROOT/etc/os-release" ] && { [ -x "$SYSTEM_ROOT/bin/ndmc" ] || [ -n "${native_ndm:-}" ]; } || die "Keenetic firmware not verified"
  fi
  [ ! -e "$SYSTEM_ROOT/usr/bin/cudy-monitor-pro" ] && [ ! -e "$SYSTEM_ROOT/etc/init.d/cudy-monitor-pro" ] || die "Conflicting native monitor"
  actual=$(readlink -f "$ROOT") || die "Entware mount unresolved"
  awk -v opt="$ROOT" -v real="$actual" '
    $2==opt||$2==real {n++;valid=($3!~/^(tmpfs|ramfs|devtmpfs|overlay|rootfs|squashfs)$/&&(","$4",")~/,rw,/)}
    END{exit !(n==1&&valid)}
  ' "$PROC/mounts" || die "Persistent writable Entware mount required"
  [ -x "$OPKG" ] && [ -f "$DB" ] && [ ! -L "$DB" ] && [ -s "$DB" ] || die "Local opkg ownership database unavailable"
  archs=$("$OPKG" print-architecture) || die "Cannot query Entware architecture"
  printf '%s\n' "$archs" | awk -v abi="$ABI" '$1=="arch"&&$2==abi&&$3~/^[0-9]+$/&&NF==3{n++}END{exit !(n==1)}' || die "Entware package ABI not verified"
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
load_config(){
 BIND_CONFIG=$1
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
if [ -n "$AUTH_KEY" ]; then [ -f "$BIND_CONFIG/access-token.enabled" ] || return 1; fi
}
dest(){
  case "$1" in
    "$BINARY_NAME") echo "$BIN";;
    S99cudy-monitor) echo "$INIT";;
    update.sh|detect-lan.sh|VERSION) echo "$META/$1";;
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
# Never execute /proc/PID/exe. Match its actual bytes to the signed
# executable, not merely the symlink text or a self-reported version.
running_proof(){
  expected_binary_hash=$1
  pids=$(pidof cudy-monitor-pro 2>/dev/null) || return 1
  set -- $pids
  [ "$#" -eq 1 ] || return 1
  case "$1" in ''|*[!0-9]*) return 1;; esac
  regular_owned "$PIDFILE" && [ "$(cat "$PIDFILE")" = "$1" ] || return 1
  expected_path=$(readlink -f "$BIN") || return 1
  [ "$(readlink "$PROC/$1/exe" 2>/dev/null)" = "$expected_path" ] &&
  [ "$(sha "$PROC/$1/exe")" = "$expected_binary_hash" ] &&
  [ "$(readlink "$PROC/$1/exe" 2>/dev/null)" = "$expected_path" ] &&
  [ "$(cat "$PIDFILE")" = "$1" ]
}
installed_assets(){
  asdir=$1
  for af in $FILES; do
    adst=$(dest "$af") || return 1
    safe_file "$adst" && safe_file "$asdir/$af" &&
      [ "$(sha "$adst")" = "$(sha "$asdir/$af")" ] || return 1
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
  wanted=$1; healthdir=$2
  profile=c4
  installed_assets "$healthdir" &&
  [ "$(binary_version "$BIN")" = "$wanted" ] &&
  running_proof "$(sha "$healthdir/$BINARY_NAME")" &&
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
  stopdir=$1
  trusted_layout && platform_owner && [ "$OWNER" = standalone ] && installed_assets "$stopdir" &&
  running_proof "$(sha "$stopdir/$BINARY_NAME")" || return 1
  # The exact signed init must still be the current executable script.
  safe_file "$INIT" && [ "$(sha "$INIT")" = "$(sha "$stopdir/S99cudy-monitor")" ] || return 1
  "$INIT" stop || return 1
  [ -z "$(pidof cudy-monitor-pro 2>/dev/null || :)" ] || return 1
}
verified_start(){
  startdir=$1
  trusted_layout && platform_owner && [ "$OWNER" = standalone ] && installed_assets "$startdir" && safe_file "$INIT" &&
    [ "$(sha "$INIT")" = "$(sha "$startdir/S99cudy-monitor")" ] || return 1
  "$INIT" start
}
stop_tx_monitor(){
  # verify_tx authenticates both expected signed asset sets. Never execute
  # a partial or mixed source/target INIT/BIN, even in recovery.
  verify_tx || return 1
  if installed_assets "$TX/backup"; then
    stop_monitor "$TX/backup"
  elif installed_assets "$TX/next"; then
    stop_monitor "$TX/next"
  else
    return 1
  fi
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
# Trust and all journal/inbox paths are root-owned, no symlinks, no caller URLs.
owned_safe(){
  [ ! -L "$1" ] && [ "$(stat -c '%u' "$1")" = 0 ] &&
  case "$(stat -c '%a' "$1")" in [0-7][0145][0145]) true;; *) false;; esac
}
safe_dir(){ [ -d "$1" ] && owned_safe "$1"; }
private_dir(){ safe_dir "$1" && [ "$(stat -c %a "$1")" = 700 ]; }
safe_file(){ regular_owned "$1" && owned_safe "$1"; }
generation_valid(){ printf '%s\n' "$1" | grep -Eq '^gen\.[A-Za-z0-9]{6,12}$'; }
ref_valid(){ [ "$1" = bootstrap ] || [ "$1" = fresh ] || generation_valid "$1"; }
ref_dir(){
  case "$1" in bootstrap) echo "$BOOT";; fresh) echo "$STATE/fresh";; *) generation_valid "$1" && echo "$STATE/$1";; esac
}
read_ref(){
  safe_file "$1" || return 1
  ref=$(cat "$1") || return 1
  ref_valid "$ref" || return 1
  echo "$ref"
}
write_ref(){
  destref=$1; value=$2
  ref_valid "$value" || return 1
  tmpref=$(mktemp "$STATE/ref.XXXXXX") || return 1
  printf '%s\n' "$value" > "$tmpref" && mv -f "$tmpref" "$destref" && sync
}
current_ref(){
  if [ -e "$CURRENT_FILE" ] || [ -L "$CURRENT_FILE" ]; then read_ref "$CURRENT_FILE"; else echo bootstrap; fi
}
# Signed v2 bootstrap lineage or v3 subsequent immutable release. Separate
# current and target hashes; candidate cannot supply its own trust anchor.
verify_manifest(){
  release_dir=$1
  safe_dir "$release_dir" || return 1
  for rf in manifest.txt manifest.sig; do
    safe_file "$release_dir/$rf" || return 1
    rsize=$(stat -c %s "$release_dir/$rf") || return 1
    [ "$rsize" -gt 0 ] && [ "$rsize" -le 16777216 ] || return 1
  done
  [ "$(stat -c %s "$release_dir/manifest.txt")" -le 4096 ] && [ "$(stat -c %s "$release_dir/manifest.sig")" -le 16384 ] || return 1
  rmf=$release_dir/manifest.txt
  safe_file "$TRUST_KEY" && [ "$(sha "$TRUST_KEY")" = "$TRUST_KEY_SHA" ] || return 1
  openssl dgst -sha256 -verify "$TRUST_KEY" -signature "$release_dir/manifest.sig" "$rmf" >/dev/null 2>&1 || return 1
  safe_file "$TRUST_KEY" && [ "$(sha "$TRUST_KEY")" = "$TRUST_KEY_SHA" ] || return 1
  REL_KIND=$(sed -n '1p' "$rmf")
  case "$REL_KIND" in
    monitor-pro-standalone-fresh-v2)
      REL_SOURCE=; REL_TARGET=$(sed -n '2s/^version=//p' "$rmf")
      [ "$REL_TARGET" = 1.3.0 ] && [ "$(sed -n '3p' "$rmf")" = channel=stable ] && [ "$(sed -n '4p' "$rmf")" = layout=standalone ] &&
      [ "$(wc -l < "$rmf" | tr -d ' ')" = 9 ] && [ -z "$(sed -n '10p' "$rmf")" ] || return 1
      ri=5;for rf in cudy-monitor-pro-aarch64 cudy-monitor-pro-mipsel S99cudy-monitor update.sh detect-lan.sh; do
        line=$(sed -n "${ri}p" "$rmf"); digest=${line%% *}; printf '%s\n' "$digest" | grep -Eq '^[a-f0-9]{64}$' && [ "$line" = "$digest  $rf" ] || return 1; ri=$((ri+1))
      done
      return 0;;
    monitor-pro-bridge-c4-v2)
      [ "$ARCH" = aarch64 ] || return 1
      REL_SOURCE=1.2.30
      REL_TARGET=$(sed -n '2s/^version=//p' "$rmf")
      REL_PREV=6; REL_NEXT=10; relcount=13
      [ "$(sed -n '3p' "$rmf")" = arch=aarch64-3.10 ] &&
      [ "$(sed -n '4p' "$rmf")" = channel=stable ] &&
      [ "$(sed -n '5p' "$rmf")" = layout=standalone ] || return 1 ;;
    monitor-pro-standalone-ota-v3)
      REL_SOURCE=$(sed -n '2s/^current=//p' "$rmf")
      REL_TARGET=$(sed -n '3s/^version=//p' "$rmf")
      REL_PREV=7; REL_NEXT=11; relcount=14
      [ "$(sed -n '4p' "$rmf")" = "arch=$ABI" ] &&
      [ "$(sed -n '5p' "$rmf")" = channel=stable ] &&
      [ "$(sed -n '6p' "$rmf")" = layout=standalone ] || return 1 ;;
    *) return 1 ;;
  esac
  version_valid "$REL_SOURCE" && version_valid "$REL_TARGET" && newer "$REL_TARGET" "$REL_SOURCE" &&
    [ "$(wc -l < "$rmf" | tr -d ' ')" = "$relcount" ] &&
    [ -z "$(sed -n "$((relcount+1))p" "$rmf")" ] || return 1
  rp=$REL_PREV; rn=$REL_NEXT
  for rf in $FILES; do
    oldline=$(sed -n "${rp}p" "$rmf")
    odigest=${oldline%% *}
    printf '%s\n' "$odigest" | grep -Eq '^[a-f0-9]{64}$' || return 1
    [ "$oldline" = "$odigest  previous:$rf" ] || return 1
    newline=$(sed -n "${rn}p" "$rmf")
    ndigest=${newline%% *}
    printf '%s\n' "$ndigest" | grep -Eq '^[a-f0-9]{64}$' || return 1
    [ "$newline" = "$ndigest  $rf" ] || return 1
    rp=$((rp+1)); rn=$((rn+1))
  done
}
verify_release(){
  verify_manifest "$1" || return 1
  if [ "$REL_KIND" != monitor-pro-standalone-fresh-v2 ]; then rn=$REL_NEXT; else
    [ "$(find "$release_dir" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')" = 6 ] || return 1
  fi
  for rf in $FILES; do
    safe_file "$release_dir/$rf" || return 1
    rsize=$(stat -c %s "$release_dir/$rf") || return 1
    [ "$rsize" -gt 0 ] && [ "$rsize" -le 16777216 ] || return 1
    if [ "$REL_KIND" = monitor-pro-standalone-fresh-v2 ]; then
      case "$rf" in cudy-monitor-pro-aarch64) rn=5;; cudy-monitor-pro-mipsel) rn=6;; S99cudy-monitor) rn=7;; update.sh) rn=8;; detect-lan.sh) rn=9;; *) return 1;; esac
    fi
    [ "$(sed -n "${rn}p" "$rmf")" = "$(sha "$release_dir/$rf")  $rf" ] || return 1
    rn=$((rn+1))
  done
  elf_selected "$release_dir/$BINARY_NAME" || return 1
  for rf in S99cudy-monitor update.sh detect-lan.sh; do [ "$(head -n1 "$release_dir/$rf")" = '#!/bin/sh' ] || return 1; done
}
lineage_release(){
  lref=$1; ldir=$(ref_dir "$lref") || return 1
  private_dir "$ldir" && safe_file "$ldir/phase" && [ "$(cat "$ldir/phase")" = committed ] || return 1
  verify_release "$ldir/next" || return 1
  case "$lref:$REL_KIND" in fresh:monitor-pro-standalone-fresh-v2|bootstrap:monitor-pro-bridge-c4-v2|gen.*:monitor-pro-standalone-ota-v3) ;; *) return 1;; esac
  LINEAGE_DIR=$ldir
  LINEAGE_VERSION=$REL_TARGET
}
installed_release(){
  live_ref=$1
  lineage_release "$live_ref" || return 1
  live_version=$LINEAGE_VERSION; live_dir=$LINEAGE_DIR
  # Never execute installed binary or init before verifying signed digests.
  installed_assets "$live_dir/next" && safe_file "$META/VERSION" &&
    [ "$(cat "$META/VERSION")" = "$live_version" ] && protocol_marker_valid || return 1
  if [ "$MODE" = --check ] || [ "$MODE" = --rollback-check ]; then
    # Notification preflight avoids self-HTTP worker deadlock.
    [ "$(binary_version "$BIN")" = "$live_version" ] &&
      running_proof "$(sha "$live_dir/next/$BINARY_NAME")" || return 1
  else
    healthy "$live_version" "$live_dir/next" || return 1
  fi
}
# Verify signed source digests against previous signed lineage, never a
# candidate assertion alone. Current source must also exactly match live.
source_matches(){
  srcdir=$1; canddir=$2; cs=$3; cn=$4; cpidx=$5
  [ "$cs" = "$cn" ] || return 1
  si=$cpidx
  for sf in $FILES; do
    [ "$(sed -n "${si}p" "$canddir/manifest.txt")" = "$(sha "$srcdir/$sf")  previous:$sf" ] || return 1
    si=$((si+1))
  done
}
# Signed remote feed acquisition draft, intended to embed in signed updater.
# No URL is accepted from a manifest, configuration, client or environment.
# Publication of the fixed signed feed namespace is independent release work.
REMOTE_TEMP=
remote_cleanup(){
  if [ -n "$REMOTE_TEMP" ] && [ -d "$REMOTE_TEMP" ] && [ ! -L "$REMOTE_TEMP" ]; then
    # Owned mktemp path, only files generated by this fetcher; never recursive
    # deletion of caller-selected path or application journals.
    for n in manifest.txt manifest.sig $FILES headers; do
      rm -f "$REMOTE_TEMP/$n"
    done
    rmdir "$REMOTE_TEMP" 2>/dev/null || :
  fi
}
remote_gate(){
  safe_file "$STATE/remote.enabled" &&
    [ "$(stat -c %a "$STATE/remote.enabled")" = 600 ] &&
    [ "$(sha "$STATE/remote.enabled")" = "$(printf '1\n' | sha256sum | awk '{print $1}')" ]
}
# Curl never follows redirects itself. A GitHub release asset may redirect
# at most once to exact allowed static CDN HTTPS host. No authorization
# headers, no router/owner secrets, no arbitrary URL, no query printed.
fetch_fixed(){
  fetch_url=$1; fetch_dest=$2; fetch_limit=$3; fetch_kind=$4
  case "$fetch_kind:$fetch_url" in
    metadata:https://raw.githubusercontent.com/stub11/cudy-monitor-pro/refs/heads/monitor-signed-ota-v1/standalone/*/manifest.txt|metadata:https://raw.githubusercontent.com/stub11/cudy-monitor-pro/refs/heads/monitor-signed-ota-v1/standalone/*/manifest.sig|asset:https://github.com/stub11/cudy-monitor-pro/releases/download/monitor-pro-signed-v*/*) ;;
    *) return 1 ;;
  esac
  fetch_headers=$REMOTE_TEMP/headers
  connecttime=5
  if [ "$fetch_kind" = metadata ]; then
    if [ "$MODE" = --check ]; then maxtime=2.5; connecttime=2; else maxtime=10; fi
  else maxtime=45; fi
  code=$(curl -q --proto '=https' --tlsv1.2 --noproxy '*' --max-redirs 0 --connect-timeout "$connecttime" --max-time "$maxtime" --max-filesize "$fetch_limit" -sS -D "$fetch_headers" -o "$fetch_dest" -w '%{http_code}' "$fetch_url" 2>/dev/null) || return 1
  if [ "$code" = 302 ] && [ "$fetch_kind" = asset ]; then
    location=$(awk 'tolower(substr($0,1,9))=="location:"{n++;v=substr($0,10);sub(/^[ \t]+/,"",v);sub(/\r$/,"",v)} END{if(n==1&&v!="")print v;else exit 1}' "$fetch_headers") || return 1
    [ "${#location}" -le 4096 ] || return 1
    printf '%s\n' "$location" | grep -Eq '^https://(release-assets|objects)\.githubusercontent\.com/[A-Za-z0-9._/%?=&+~:;,@!-]+$' || return 1
    code=$(curl -q --proto '=https' --tlsv1.2 --noproxy '*' --max-redirs 0 --connect-timeout 5 --max-time "$maxtime" --max-filesize "$fetch_limit" -sS -D "$fetch_headers" -o "$fetch_dest" -w '%{http_code}' "$location" 2>/dev/null) || return 1
  fi
  rm -f "$fetch_headers"
  [ "$code" = 200 ] && [ -f "$fetch_dest" ] && [ ! -L "$fetch_dest" ] || return 1
  got=$(stat -c %s "$fetch_dest") || return 1
  [ "$got" -gt 0 ] && [ "$got" -le "$fetch_limit" ]
}
remote_metadata(){
  # Fresh genesis can have a different exact source digest from a migration
  # with the same version. No remote feed until lineage-specific publication.
  [ "$ARCH" = aarch64 ] && [ ! -e "$STATE/fresh" ] && [ ! -L "$STATE/fresh" ] || return 1
  remote_gate || return 1
  version_valid "$live_version" || return 1
  if [ "$MODE" = --apply ]; then
    free=$(df -Pk "$STATE" | awk 'NR==2{print $4}') || return 1
    case "$free" in ''|*[!0-9]*) return 1;; esac
    [ "$free" -ge 16384 ] || return 1
    REMOTE_TEMP=$(mktemp -d "$STATE/fetch.XXXXXX") || return 1
  else
    REMOTE_TEMP=$(mktemp -d /tmp/cudy-signed-ota.XXXXXX) || return 1
  fi
  chmod 700 "$REMOTE_TEMP" || return 1
  prefix="https://raw.githubusercontent.com/stub11/cudy-monitor-pro/refs/heads/monitor-signed-ota-v1/standalone/$live_version"
  fetch_fixed "$prefix/manifest.txt" "$REMOTE_TEMP/manifest.txt" 4096 metadata &&
  fetch_fixed "$prefix/manifest.sig" "$REMOTE_TEMP/manifest.sig" 16384 metadata || return 1
  # The caller verifies signed canonical metadata, current source lineage and
  # exact selected target before invoking remote_assets. Nothing else fetched.
  INBOX=$REMOTE_TEMP
}
remote_assets(){
  version_valid "$candidate_version" && [ "$candidate_version" = "$REQUESTED_TARGET" ] || return 1
  prefix="https://github.com/stub11/cudy-monitor-pro/releases/download/monitor-pro-signed-v$candidate_version"
  for remote_file in $FILES; do
    case "$remote_file" in "$BINARY_NAME") cap=8388608;; *) cap=524288;; esac
    fetch_fixed "$prefix/$remote_file" "$REMOTE_TEMP/$remote_file" "$cap" asset || return 1
  done
}

verify_inbox(){
  if [ -e "$INBOX" ] || [ -L "$INBOX" ]; then
    verify_release "$INBOX" || return 1
  else
    remote_metadata || return 1
    verify_manifest "$INBOX" || return 1
  fi
  [ "$(sed -n '1p' "$INBOX/manifest.txt")" = monitor-pro-standalone-ota-v3 ] || return 1
  candidate_version=$REL_TARGET; candidate_source=$REL_SOURCE; candidate_offset=$REL_PREV
  candidate_manifest_sha=$(sha "$INBOX/manifest.txt") || return 1
  source_matches "$live_dir/next" "$INBOX" "$candidate_source" "$live_version" "$candidate_offset" || return 1
  if [ -n "$REMOTE_TEMP" ] && [ "$MODE" = --apply ]; then
    version_valid "$REQUESTED_TARGET" && [ "$REQUESTED_TARGET" = "$candidate_version" ] || return 1
    remote_assets || return 1
    verify_release "$INBOX" &&
      [ "$candidate_manifest_sha" = "$(sha "$INBOX/manifest.txt")" ] || return 1
  fi
}
exact_config(){
  config_index "$CONFIG" > "$TX/config.current" && cmp -s "$TX/config.index" "$TX/config.current"
}
verify_tx_identity(){
  private_dir "$TX" && verify_release "$TX/next" || return 1
  tx_source=$REL_SOURCE; tx_target=$REL_TARGET; tx_offset=$REL_PREV
  [ "$(sed -n '1p' "$TX/next/manifest.txt")" = monitor-pro-standalone-ota-v3 ] || return 1
  prior=$(read_ref "$TX/prior") || return 1
  lineage_release "$prior" || return 1
  [ "$LINEAGE_VERSION" = "$tx_source" ] &&
    source_matches "$LINEAGE_DIR/next" "$TX/next" "$tx_source" "$LINEAGE_VERSION" "$tx_offset" || return 1
  for tf in $FILES; do
    safe_file "$TX/backup/$tf" &&
      [ "$(sha "$TX/backup/$tf")" = "$(sha "$LINEAGE_DIR/next/$tf")" ] || return 1
  done
  safe_file "$TX/backup/VERSION" && [ "$(cat "$TX/backup/VERSION")" = "$tx_source" ] &&
    safe_file "$TX/config.index"
}
verify_tx(){
  verify_tx_identity &&
    config_index "$TX/config.backup" > "$TX/config.backup.verify" &&
    cmp -s "$TX/config.index" "$TX/config.backup.verify"
}
# Read-only rollback eligibility. Use only a private ephemeral scratch
# directory; never write into retained signed generation or issue router
# self HTTP/network requests. Actual rollback repeats full auth/health.
rollback_config_readonly(){
  (
    rt=$(mktemp -d /tmp/cudy-rollback-check.XXXXXX) || exit 1
    chmod 700 "$rt" || exit 1
    trap 'rm -f "$rt/current" "$rt/backup" "$rt"/config-list.*; rmdir "$rt" 2>/dev/null || :' EXIT
    trap 'exit 1' HUP INT TERM
    retained=$TX
    TX=$rt
    config_index "$CONFIG" > "$rt/current" &&
      config_index "$retained/config.backup" > "$rt/backup" &&
      cmp -s "$retained/config.index" "$rt/current" &&
      cmp -s "$retained/config.index" "$rt/backup"
  )
}
rollback_targets_match(){
  if [ "$ROLLBACK_EXPLICIT" = 0 ]; then return 0; fi
  version_valid "$ROLLBACK_EXPECT_CURRENT" && version_valid "$ROLLBACK_EXPECT_PREVIOUS" &&
    [ "$ROLLBACK_EXPECT_CURRENT" = "$tx_target" ] &&
    [ "$ROLLBACK_EXPECT_PREVIOUS" = "$tx_source" ]
}
# Never overwrite a changed auth/config tree automatically. If state changed,
# preserve journal and stop the verified candidate if appropriate; manual
# recovery is safer than silently restoring now-stale credentials.
restore_previous(){
  trusted_layout && platform_owner && [ "$OWNER" = standalone ] && verify_tx && exact_config || return 1
  if [ -n "$(pidof cudy-monitor-pro 2>/dev/null || :)" ]; then stop_tx_monitor || return 1; fi
  for rf in $FILES VERSION; do
    replace_file "$TX/backup/$rf" "$(dest "$rf")" "$(stat -c %a "$TX/backup/$rf")" || return 1
  done
  verified_start "$TX/backup" && wait_health "$tx_source" "$TX/backup" && exact_config && protocol_marker_valid || return 1
  write_phase rolled-back && write_ref "$CURRENT_FILE" "$prior"
}
take_lock(){
  (set -C; printf 'monitor-signed-ota %s %s\n' "$$" "${TX##*/}" > "$LEGACY_LOCK") 2>/dev/null || return 1
  cp "$LEGACY_LOCK" "$TX/lock-id" && sync
}
clear_lock(){
  safe_file "$LEGACY_LOCK" && [ "$(cat "$LEGACY_LOCK")" = "$(cat "$TX/lock-id")" ] || return 1
  [ "$(read_ref "$PENDING_FILE")" = "${TX##*/}" ] || return 1
  # Phase and current pointer already durable. Remove pending first; if
  # power is lost before lock unlink, explicit recovery must inspect final.
  rm -f "$PENDING_FILE" && sync && rm -f "$LEGACY_LOCK" && sync
}
stale_lock(){
  lock=$(cat "$TX/lock-id") || return 1
  set -- $lock
  [ "$#" = 3 ] && [ "$1" = monitor-signed-ota ] && [ "$3" = "${TX##*/}" ] || return 1
  lockpid=$2
  case "$lockpid" in ''|*[!0-9]*) return 1;; esac
  ! kill -0 "$lockpid" 2>/dev/null && safe_file "$LEGACY_LOCK" && [ "$(cat "$LEGACY_LOCK")" = "$lock" ]
}
trusted_layout || die "Untrusted Monitor or tool ancestor layout"
[ ! -e "$FRESH_INSTALL_LOCK" ] && [ ! -L "$FRESH_INSTALL_LOCK" ] || die "Fresh installer journal retained; recover before any update or rollback"
platform_owner
[ "$(id -u)" = 0 ] && [ "$OWNER" = standalone ] || die "Verified standalone root required"
safe_dir "$META" && private_dir "$CONFIG" && private_dir "$STATE" || die "Signed OTA state not provisioned or unsafe"
printf '%s\n' "$TRUST_KEY_SHA" | grep -Eq '^[a-f0-9]{64}$' || die "Signing root not provisioned"
safe_file "$TRUST_KEY" && [ "$(sha "$TRUST_KEY")" = "$TRUST_KEY_SHA" ] || die "Signing root mismatch"
protocol_marker_valid(){ safe_file "$PROTOCOL_MARKER" && [ "$(stat -c %a "$PROTOCOL_MARKER")" = 600 ] && [ "$(sha "$PROTOCOL_MARKER")" = "$(printf 'monitor-signed-inbox-v1\n' | sha256sum | awk '{print $1}')" ]; }
protocol_marker_valid || die "Signed updater protocol marker missing or invalid"
command -v openssl >/dev/null 2>&1 || die "Signature verifier unavailable"
if [ "$MODE" = --recover ]; then
  if [ -e "$PENDING_FILE" ] || [ -L "$PENDING_FILE" ]; then
    gen=$(read_ref "$PENDING_FILE") || die "Invalid pending generation"
  else
    # Crash after final pointer/phase and pending removal, before lock unlink.
    # Find unique retained generation whose owner lock is byte-identical.
    safe_file "$LEGACY_LOCK" || die "No pending generation or retained lock"
    matches=0; gen=
    for item in "$STATE"/gen.*; do
      [ -d "$item" ] || continue
      private_dir "$item" && safe_file "$item/lock-id" || continue
      if cmp -s "$item/lock-id" "$LEGACY_LOCK"; then matches=$((matches+1)); gen=${item##*/}; fi
    done
    [ "$matches" = 1 ] || die "Unidentified retained lock; explicit review required"
    TX=$STATE/$gen
    case "$(phase)" in committed|rolled-back) ;; *) die "Incomplete stage without pending pointer";; esac
  fi
  generation_valid "$gen" || die "Invalid pending generation"
  TX=$STATE/$gen
  private_dir "$TX" && stale_lock || die "Active or unverifiable transaction lock"
  load_config "$TX/config.backup" || die "Saved authentication config invalid"
  mkdir "$TX/recovery-lock" 2>/dev/null || die "Another recovery in progress"
  verify_tx || die "Recovery signature/source/backup not verified; retained journal"
  case "$(phase)" in
    activating|rolling-back)
      restore_previous || die "Recovery required; retained journal, config or service uncertain";;
    committed)
      installed_release "$gen" && exact_config && write_ref "$CURRENT_FILE" "$gen" || die "Committed candidate could not be verified";;
    rolled-back)
      installed_release "$prior" && exact_config && write_ref "$CURRENT_FILE" "$prior" || die "Rolled-back source could not be verified";;
    *) die "Incomplete stage requires explicit review; no service mutation";;
  esac
  if [ -e "$PENDING_FILE" ]; then clear_lock || die "Recovery verified but cleanup incomplete"
  else
    safe_file "$LEGACY_LOCK" && cmp -s "$LEGACY_LOCK" "$TX/lock-id" &&
      rm -f "$LEGACY_LOCK" && sync || die "Recovery verified but final lock retained"
  fi
  rmdir "$TX/recovery-lock" || die "Recovery verified but recovery lock retained"
  echo "Signed transaction recovery verified"
  exit 0
fi
[ ! -e "$PENDING_FILE" ] && [ ! -L "$PENDING_FILE" ] && [ ! -e "$LEGACY_LOCK" ] && [ ! -L "$LEGACY_LOCK" ] || die "Pending or locked transaction; recover before changes"
load_config "$CONFIG" || die "Current authentication config invalid"
current=$(current_ref) || die "Current signed generation unknown"
trap remote_cleanup EXIT
trap 'exit 1' HUP INT TERM
installed_release "$current" || die "Current installed assets or signed lineage mismatch"
if [ "$MODE" = --check ]; then
  verify_inbox || die "No newer valid signed inbox for current release"
  printf '%s %s\n' "$candidate_version" "$live_version"
  exit 0
fi
if [ "$MODE" = --rollback-check ]; then
  generation_valid "$current" || { [ "$current" != bootstrap ] || die "Initial migration rollback uses trusted local bootstrap recovery"; die "Fresh genesis has no previous signed generation"; }
  TX=$STATE/$current
  verify_tx_identity && [ "$tx_target" = "$live_version" ] && rollback_config_readonly ||
    die "Rollback source, signature, backup or config changed"
  printf '%s %s\n' "$tx_source" "$tx_target"
  exit 0
fi
if [ "$MODE" = --rollback ]; then
  generation_valid "$current" || { [ "$current" != bootstrap ] || die "Initial migration rollback uses trusted bootstrap recovery"; die "Fresh genesis has no previous signed generation"; }
  TX=$STATE/$current
  verify_tx && [ "$tx_target" = "$live_version" ] && exact_config || die "Rollback source, signature, backup or config changed"
  rollback_targets_match || die "Signed rollback versions differ from confirmed current/previous"
  take_lock || die "Cannot lock rollback"
  if [ "$(current_ref)" != "$current" ] || ! installed_release "$current" || ! verify_tx || ! rollback_targets_match || ! exact_config; then
    safe_file "$LEGACY_LOCK" && cmp -s "$LEGACY_LOCK" "$TX/lock-id" && rm -f "$LEGACY_LOCK" && sync || die "Rollback preflight changed; retained lock"
    die "Current signed generation changed before rollback"
  fi
  write_ref "$PENDING_FILE" "$current" && write_phase rolling-back || die "Cannot journal rollback"
  restore_previous && clear_lock || die "Rollback not verified; retained journal and lock"
  echo "Previous signed standalone version restored"
  exit 0
fi
[ "$MODE" = --apply ] || die "Unsupported mode"
verify_inbox || die "No newer valid signed inbox for current release"
version_valid "$REQUESTED_TARGET" && [ "$REQUESTED_TARGET" = "$candidate_version" ] || die "Signed target differs from confirmed update version"
# Bound retained generations by disk free space. Retention cleanup is a
# separate explicitly reviewed operation; never delete a rollback journal.
available=$(df -Pk "$STATE" | awk 'NR==2{print $4}')
need=4096
case "$available" in ''|*[!0-9]*) die "Cannot check available storage";; esac
for f in manifest.txt manifest.sig $FILES; do n=$(stat -c %s "$INBOX/$f") || die "Cannot size candidate"; need=$((need+(n+1023)/1024)); done
for f in $FILES VERSION; do n=$(stat -c %s "$(dest "$f")") || die "Cannot size backup"; need=$((need+(n+1023)/1024)); done
n=$(du -sk "$CONFIG" | awk '{print $1}') || die "Cannot size configuration"
case "$n" in ''|*[!0-9]*) die "Cannot size configuration";; esac
need=$((need*2+n*2))
[ "$available" -ge "$need" ] || die "Insufficient staging/rollback space"
TX=$(mktemp -d "$STATE/gen.XXXXXX") || die "Cannot allocate private generation"
gen=${TX##*/}
generation_valid "$gen" || die "Invalid generation directory"
take_lock || die "Concurrent update; retained empty private directory"
write_ref "$PENDING_FILE" "$gen" && write_phase staging || die "Cannot journal signed stage"
finish(){
  result=$?
  trap - EXIT
  remote_cleanup
  case "$(phase)" in
    staging) write_phase rejected && clear_lock || exit 1;;
    activating)
      if restore_previous; then clear_lock || exit 1; echo "Signed update failed; previous version restored and verified" >&2
      else
        if [ -n "$(pidof cudy-monitor-pro 2>/dev/null || :)" ]; then stop_tx_monitor || :; fi
        echo "Recovery required: retained journal and lock; no rollback success claimed" >&2
      fi;;
    *) :;;
  esac
  exit "$result"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM
mkdir "$TX/next" "$TX/backup"
for f in manifest.txt manifest.sig $FILES; do cp -p "$INBOX/$f" "$TX/next/$f" || die "Cannot stage signed asset"; done
verify_release "$TX/next" || die "Staged signature/asset verification failed"
[ "$(sha "$TX/next/manifest.txt")" = "$candidate_manifest_sha" ] &&
  [ "$REL_TARGET" = "$candidate_version" ] && [ "$REL_TARGET" = "$REQUESTED_TARGET" ] && [ "$REL_SOURCE" = "$live_version" ] &&
  source_matches "$live_dir/next" "$TX/next" "$REL_SOURCE" "$live_version" "$REL_PREV" || die "Staged source mismatch"
chmod 700 "$TX/next/$BINARY_NAME"
[ "$(binary_version "$TX/next/$BINARY_NAME")" = "$candidate_version" ] || die "Candidate binary version mismatch"
[ "$(/bin/sh "$TX/next/update.sh" --protocol)" = monitor-signed-inbox-v1 ] || die "Signed candidate updater protocol mismatch"
printf '%s\n' "$current" > "$TX/prior"
for f in $FILES VERSION; do cp -p "$(dest "$f")" "$TX/backup/$f" || die "Cannot back up current asset"; done
config_index "$CONFIG" > "$TX/config.index" &&
  cp -pR "$CONFIG" "$TX/config.backup" || die "Cannot snapshot configuration"
[ "$(current_ref)" = "$current" ] && verify_tx && exact_config && installed_release "$current" || die "Source/backup/config changed during staging"
if [ -n "$REMOTE_TEMP" ]; then remote_gate || die "Remote signed feed disabled during staging"; fi
write_phase activating || die "Cannot durably journal activation"
stop_monitor "$live_dir/next" || die "Cannot safely stop verified signed current monitor"
trusted_layout && platform_owner && [ "$OWNER" = standalone ] || die "Package ownership changed after stop; recovery required"
exact_config || die "Configuration changed during activation; retain journal for explicit recovery"
printf '%s\n' "$candidate_version" > "$TX/next/VERSION"
for f in $FILES VERSION; do
  mode=755; [ "$f" != VERSION ] || mode=644
  replace_file "$TX/next/$f" "$(dest "$f")" "$mode" || die "Cannot activate signed asset"
done
verified_start "$TX/next" && wait_health "$candidate_version" "$TX/next" && exact_config && protocol_marker_valid || die "Candidate health/config/protocol verification failed"
write_phase committed && write_ref "$CURRENT_FILE" "$gen" && clear_lock || die "Commit or lock cleanup incomplete"
echo "Updated signed standalone monitor to $candidate_version; previous verified generation retained"
