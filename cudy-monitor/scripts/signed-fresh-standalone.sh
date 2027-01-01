#!/bin/sh
# Offline fresh-only standalone installer. Independently verify the launcher
# digest before running; the compiled-in public-key fingerprint is not supplied
# by the candidate bundle. No production trust root is provisioned in source.
set -eu
umask 077
SYSTEM_ROOT=''
TRUST_KEY_SHA=unprovisioned
if [ -z "$SYSTEM_ROOT" ]; then PATH=/sbin:/bin:/usr/sbin:/usr/bin:/opt/bin:/opt/sbin; export PATH; fi
ROOT=$SYSTEM_ROOT/opt; PROC=$SYSTEM_ROOT/proc
BIN=$ROOT/bin/cudy-monitor-pro; INIT=$ROOT/etc/init.d/S99cudy-monitor
CONFIG=$ROOT/etc/cudy-monitor; META=$ROOT/share/cudy-monitor; PIDFILE=$ROOT/var/run/cudy-monitor-pro.pid
LOCK=$ROOT/share/.monitor-fresh-lock; OPKG=$ROOT/bin/opkg; DB=$ROOT/lib/opkg/status
FILES='cudy-monitor-pro-aarch64 cudy-monitor-pro-mipsel S99cudy-monitor update.sh detect-lan.sh'
die(){ echo "Fresh standalone refused: $*" >&2; exit 1; }
MODE=${1:---check}
case "$MODE:$#" in --check:0|--check:1|--apply:1) ;; *) die 'Usage: signed-fresh-standalone.sh --check | --apply';; esac
for tool in awk grep sed sha256sum readlink od stat find sort cmp df mktemp cp mv sync uname id curl pidof openssl ln cat head wc tr rm mkdir rmdir sleep chmod dirname; do command -v "$tool" >/dev/null 2>&1 || die "required local tool unavailable: $tool"; done
[ "$(id -u)" = 0 ] || die 'root required'
safe_mode(){ case "$(stat -c '%a' "$1")" in [0-7][0145][0145]) return 0;; *) return 1;; esac; }
safe_dir(){ [ -d "$1" ] && [ ! -L "$1" ] && [ "$(stat -c '%u' "$1")" = 0 ] && safe_mode "$1"; }
safe_file(){ [ -f "$1" ] && [ ! -L "$1" ] && [ "$(stat -c '%u' "$1")" = 0 ] && safe_mode "$1"; }
absent(){ [ ! -e "$1" ] && [ ! -L "$1" ]; }
sha(){ sha256sum "$1" | awk '{print $1}'; }
chain(){
 p=$1; case "$p" in /*) ;; *) return 1;; esac
 case "$p" in *[!A-Za-z0-9._/-]*) return 1;; esac
 if [ -n "$SYSTEM_ROOT" ]; then case "$p" in "$SYSTEM_ROOT"|"$SYSTEM_ROOT"/*) ;; *) return 1;; esac; walk=$SYSTEM_ROOT; safe_dir "$walk" || return 1; else walk=; safe_dir / || return 1; fi
 remainder=${p#"$SYSTEM_ROOT"}; oldifs=$IFS; IFS=/; set -- $remainder; IFS=$oldifs
 for part in "$@"; do [ -n "$part" ] || continue; case "$part" in .|..) return 1;; esac; walk=$walk/$part; safe_dir "$walk" || return 1; done
}
elf_arch(){
 bytes=$(LC_ALL=C od -An -t u1 -N 20 "$1" 2>/dev/null) || return 1; set -- $bytes
 [ "$#" = 20 ] && [ "$1 $2 $3 $4 $6 $7" = '127 69 76 70 1 1' ] || return 1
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
trusted_tools(){
 [ -n "$SYSTEM_ROOT" ] && return 0
 for t in awk grep sed sha256sum readlink od stat find sort cmp df mktemp cp mv sync uname id curl pidof openssl ln cat head wc tr rm mkdir rmdir sleep chmod dirname; do
   f=$(command -v "$t") || return 1; case "$f" in /*) ;; *) return 1;; esac
   real=$(readlink -f "$f") || return 1; safe_file "$real" && chain "${real%/*}" || return 1
 done
}
owner_absent(){
 safe_file "$DB" && [ -s "$DB" ] || return 1
 awk 'BEGIN{RS="";FS="\n"}{pn=vn=an=sn=0;p="";for(i=1;i<=NF;i++){if($i~/^Package: /){pn++;p=substr($i,10)}if($i~/^Version: /)vn++;if($i~/^Architecture: /)an++;if($i~/^Status: /)sn++}if(pn!=1||vn!=1||an!=1||sn!=1||p=="cudy-monitor-pro"||seen[p]++)bad=1}END{exit !(NR>0&&!bad)}' "$DB" || return 1
 status=$("$OPKG" status cudy-monitor-pro 2>/dev/null) || return 1; [ -z "$status" ] || return 1
 safe_dir "$ROOT/lib/opkg/info" || return 1
 for list in "$ROOT/lib/opkg/info"/*.list; do [ -e "$list" ] || continue; safe_file "$list" || return 1
   ! grep -Eq '^/?opt/(bin/cudy-monitor-pro|etc/init.d/S99cudy-monitor|etc/cudy-monitor(/.*)?|share/cudy-monitor(/.*)?|var/run/cudy-monitor-pro.pid)$' "$list" || return 1
 done
}
no_existing(){
 for p in "$BIN" "$INIT" "$CONFIG" "$META" "$PIDFILE" "$SYSTEM_ROOT/usr/bin/cudy-monitor-pro" "$SYSTEM_ROOT/etc/init.d/cudy-monitor-pro" "$SYSTEM_ROOT/etc/cudy-monitor-pro" "$SYSTEM_ROOT/usr/share/cudy-monitor-pro"; do absent "$p" || return 1; done
 status=0; pidof cudy-monitor-pro >/dev/null 2>&1 || status=$?; [ "$status" = 1 ]
}
platform(){
 absent "$SYSTEM_ROOT/etc/openwrt_release" || die 'native OpenWrt uses its signed APK route, not a standalone fallback'
 if [ -f "$SYSTEM_ROOT/etc/os-release" ]; then
   awk '/^ID=/{n++;v=$0;sub(/^ID=/,"",v);gsub(/\047|"/,"",v);if(v!~/^(keenetic|keeneticos|keenetic-ported)$/)bad=1}END{exit !(n<=1&&!bad)}' "$SYSTEM_ROOT/etc/os-release" || die 'unsupported firmware identity'
 fi
 ndm=; for d in /sbin /usr/sbin /bin /usr/bin; do p=$SYSTEM_ROOT$d/ndmc; [ -x "$p" ] || continue; real=$(readlink -f "$p") || continue; case "$real" in "$ROOT"/*) continue;; esac; safe_file "$real" && chain "${real%/*}" || continue; ndm=$real; break; done
 [ -n "$ndm" ] || die 'native NDM unavailable'
 for d in /sbin /usr/sbin /bin /usr/bin; do absent "$SYSTEM_ROOT$d/uci" || die 'conflicting native firmware tool'; done
 canonical=$(readlink -f "$ROOT") || die 'Entware root unresolved'; [ "$canonical" != / ] && chain "$canonical" || die 'untrusted Entware mount'
 for child in bin etc etc/init.d share lib lib/opkg lib/opkg/info var var/run; do p=$ROOT/$child; [ "$(readlink -f "$p")" = "$canonical/$child" ] && safe_dir "$p" || die 'unsafe Entware ancestor'; done
 awk -v opt="$ROOT" -v real="$canonical" '$2==opt||$2==real{n++;ok=($3!~/^(tmpfs|ramfs|devtmpfs|overlay|rootfs|squashfs)$/&&(","$4",")~/,rw,/)}END{exit !(n==1&&ok)}' "$PROC/mounts" || die 'persistent writable Entware mount required'
 opkg_real=$(readlink -f "$OPKG") || die 'opkg unresolved'; case "$opkg_real" in "$canonical"/*) ;; *) die 'opkg outside verified Entware';; esac
 safe_file "$opkg_real" && [ -x "$opkg_real" ] && chain "${opkg_real%/*}" || die 'unsafe local package-manager executable'
 owner_absent || die 'package ownership unavailable or conflicting'
 native_shell=$(readlink -f "$SYSTEM_ROOT/bin/sh") || die 'native shell unresolved'; case "$native_shell" in "$ROOT"/*) die 'native shell not firmware-owned';; esac
 safe_file "$native_shell" && chain "${native_shell%/*}" || die 'native shell unsafe'; arch=$(elf_arch "$native_shell") || die 'native ELF architecture unknown'
 machine=$(uname -m); abi=$("$OPKG" print-architecture) || die 'Entware ABI unavailable'
 case "$arch:$machine" in
   aarch64:aarch64) printf '%s\n' "$abi" | awk '$1=="arch"&&$2=="aarch64-3.10"&&$3~/^[0-9]+$/&&NF==3{n++}END{exit !(n==1)}' || die 'ARM64 Entware ABI not verified';;
   mipsel:mips|mipsel:mipsel) printf '%s\n' "$abi" | awk '$1=="arch"&&$2=="mipsel-3.4"&&$3~/^[0-9]+$/&&NF==3{n++}END{exit !(n==1)}' || die 'MIPSEL Entware ABI not verified'; grep -Ei '^isa[[:space:]]*:.*mips32r2' "$PROC/cpuinfo" >/dev/null || die 'MIPS32r2 ISA not verified';;
   *) die 'kernel/userland architecture mismatch';;
 esac
 uname -r | awk -F. '{if($0!~/^[0-9]+\.[0-9]+([.-]|$)/)exit 1;m=$2;sub(/[^0-9].*/,"",m);if($1>4||($1==4&&m>=9))ok=1}END{exit !ok}' || die 'kernel below locally supported preflight minimum 4.9'
 selected=cudy-monitor-pro-$arch
}
trusted_tools || die 'untrusted tool paths'
printf '%s\n' "$TRUST_KEY_SHA" | grep -Eq '^[a-f0-9]{64}$' || die 'signing trust root unprovisioned'
DIR=$(CDPATH= cd -- "$(dirname "$0")" && pwd -P) || die 'bundle directory unavailable'
chain "$DIR" || die 'untrusted bundle directory'
BUNDLE=$DIR/bundle; KEY=$DIR/fresh-release.pem
safe_dir "$BUNDLE" && safe_file "$KEY" && [ "$(sha "$KEY")" = "$TRUST_KEY_SHA" ] || die 'public-key pin mismatch'
verify_bundle(){
 b=$1; safe_dir "$b" || return 1
 for f in manifest.txt manifest.sig $FILES; do safe_file "$b/$f" || return 1; size=$(stat -c %s "$b/$f") || return 1; [ "$size" -gt 0 ] && [ "$size" -le 16777216 ] || return 1; done
 [ "$(stat -c %s "$b/manifest.txt")" -le 4096 ] && [ "$(stat -c %s "$b/manifest.sig")" -le 16384 ] || return 1
 [ "$(find "$b" -mindepth 1 -maxdepth 1 | wc -l | tr -d ' ')" = 7 ] || return 1
 safe_file "$KEY" && [ "$(sha "$KEY")" = "$TRUST_KEY_SHA" ] || return 1
 openssl dgst -sha256 -verify "$KEY" -signature "$b/manifest.sig" "$b/manifest.txt" >/dev/null 2>&1 || return 1
 safe_file "$KEY" && [ "$(sha "$KEY")" = "$TRUST_KEY_SHA" ] || return 1
 mf=$b/manifest.txt; [ "$(wc -l < "$mf" | tr -d ' ')" = 9 ] && [ -z "$(sed -n '10p' "$mf")" ] || return 1
 [ "$(sed -n '1p' "$mf")" = monitor-pro-standalone-fresh-v2 ] && [ "$(sed -n '2p' "$mf")" = version=1.3.0 ] && [ "$(sed -n '3p' "$mf")" = channel=stable ] && [ "$(sed -n '4p' "$mf")" = layout=standalone ] || return 1
 i=5; for f in $FILES; do [ "$(sed -n "${i}p" "$mf")" = "$(sha "$b/$f")  $f" ] || return 1; i=$((i+1)); done
 [ "$(elf_arch "$b/cudy-monitor-pro-aarch64")" = aarch64 ] && elf_mips_static "$b/cudy-monitor-pro-mipsel" || return 1
 for f in S99cudy-monitor update.sh detect-lan.sh; do [ "$(head -n1 "$b/$f")" = '#!/bin/sh' ] || return 1; /bin/sh -n "$b/$f" || return 1; done
 [ "$(grep -Fxc "TRUST_KEY_SHA=$TRUST_KEY_SHA" "$b/update.sh")" = 1 ] || return 1
}
platform; no_existing || die 'existing or unknown Monitor install; explicit signed migration required'
verify_bundle "$BUNDLE" || die 'signed bundle identity invalid'
absent "$LOCK" || die 'fresh transaction exists; no overwrite; review retained journal'
if [ "$MODE" = --check ]; then echo "Signed fresh standalone preflight: $arch; no changes"; exit 0; fi
absent "$LOCK" && mkdir "$LOCK" || die 'fresh transaction exists; no overwrite; review retained journal'
STAGE=$LOCK/stage; mkdir "$STAGE" || die 'stage unavailable'
B_CREATED=0; I_CREATED=0; C_CREATED=0; M_CREATED=0; STARTED=0; COMMITTED=0; home=127.0.0.1; GEN_CREATED=0; TRUST_CREATED=0; STATE_CREATED=0; NEXT_CREATED=0; MARKER_CREATED=0
# Cleanup only files we created, and only if exact hashes/ownership still
# match. Unknown concurrent ownership or PID leaves the journal, not a kill.
known_process(){
 safe_file "$PIDFILE" || return 1; pid=$(cat "$PIDFILE"); case "$pid" in ''|*[!0-9]*) return 1;; esac
 [ "$pid" -gt 1 ] && kill -0 "$pid" 2>/dev/null || return 1
 actual=$(sha "$PROC/$pid/exe") || return 1; expected=$(sha "$STAGE/$selected") || return 1
 [ -n "$actual" ] && [ "$actual" = "$expected" ] && [ "$(readlink "$PROC/$pid/exe")" = "$(readlink -f "$BIN")" ] && [ "$(pidof cudy-monitor-pro 2>/dev/null)" = "$pid" ]

}
remove_exact(){ p=$1; expected=$2; absent "$p" && return 0; safe_file "$p" && safe_file "$expected" && [ "$(stat -c '%d:%i' "$p")" = "$(stat -c '%d:%i' "$expected")" ] && [ "$(sha "$p")" = "$(sha "$expected")" ] && rm -f "$p"; }
clear_stage(){ for f in manifest.txt manifest.sig $FILES fresh-release.pem; do rm -f "$STAGE/$f"; done; rmdir "$STAGE" && rm -f "$LOCK/phase" && rmdir "$LOCK"; }
cleanup(){
 [ "$COMMITTED" = 0 ] || return 0
 trap - EXIT HUP INT TERM; set +e
 if ! owner_absent; then echo 'Ownership changed; retained fresh transaction for manual recovery' >&2; return 1; fi
 if [ "$STARTED" = 1 ]; then
   if absent "$PIDFILE"; then
     status=0; pidof cudy-monitor-pro >/dev/null 2>&1 || status=$?; [ "$status" = 1 ] || { echo 'Missing PID state; retained fresh transaction' >&2; return 1; }
   else
     safe_file "$PIDFILE" || return 1; pid=$(cat "$PIDFILE"); case "$pid" in ''|*[!0-9]*) return 1;; esac; [ "$pid" -gt 1 ] || return 1
     if kill -0 "$pid" 2>/dev/null; then
       if ! known_process; then echo 'Unknown process identity; retained fresh transaction' >&2; return 1; fi
       known_process && kill "$pid" 2>/dev/null || return 1; n=0; while kill -0 "$pid" 2>/dev/null && [ "$n" -lt 5 ]; do sleep 1; n=$((n+1)); done
       if kill -0 "$pid" 2>/dev/null; then echo 'Known process did not stop; retained journal' >&2; return 1; fi
     fi
     status=0; pidof cudy-monitor-pro >/dev/null 2>&1 || status=$?; [ "$status" = 1 ] || { echo 'Unknown remaining process; retained transaction' >&2; return 1; }
     safe_file "$PIDFILE" && [ "$(cat "$PIDFILE")" = "$pid" ] && rm -f "$PIDFILE" || return 1
   fi
 fi
 if [ "$I_CREATED" = 1 ]; then remove_exact "$INIT" "$STAGE/S99cudy-monitor" || return 1; fi
 if [ "$B_CREATED" = 1 ]; then remove_exact "$BIN" "$STAGE/$selected" || return 1; fi
 if [ "$M_CREATED" = 1 ]; then
   if [ "$MARKER_CREATED" = 1 ]; then safe_file "$META/update.protocol" && [ "$(cat "$META/update.protocol")" = monitor-signed-inbox-v1 ] && rm -f "$META/update.protocol" || return 1; fi
   if [ "$NEXT_CREATED" = 1 ]; then
     for f in manifest.txt manifest.sig "$selected" S99cudy-monitor update.sh detect-lan.sh; do remove_exact "$META/signed-ota/fresh/next/$f" "$STAGE/$f" || return 1; done
     rmdir "$META/signed-ota/fresh/next" || return 1
   fi
   if [ "$GEN_CREATED" = 1 ]; then
     if ! absent "$META/signed-ota/fresh/phase"; then safe_file "$META/signed-ota/fresh/phase" && [ "$(cat "$META/signed-ota/fresh/phase")" = committed ] && rm -f "$META/signed-ota/fresh/phase" || return 1; fi
     rmdir "$META/signed-ota/fresh" || return 1
   fi
   if [ "$STATE_CREATED" = 1 ]; then
     if ! absent "$META/signed-ota/current"; then safe_file "$META/signed-ota/current" && [ "$(cat "$META/signed-ota/current")" = fresh ] && rm -f "$META/signed-ota/current" || return 1; fi
     rmdir "$META/signed-ota" || return 1
   fi
   if [ "$TRUST_CREATED" = 1 ]; then remove_exact "$META/trust/bridge-release.pem" "$STAGE/fresh-release.pem" && rmdir "$META/trust" || return 1; fi
   remove_exact "$META/detect-lan.sh" "$STAGE/detect-lan.sh" && remove_exact "$META/update.sh" "$STAGE/update.sh" || return 1
   if ! absent "$META/VERSION"; then safe_file "$META/VERSION" && [ "$(cat "$META/VERSION")" = 1.3.0 ] && rm -f "$META/VERSION" || return 1; fi; rmdir "$META" || return 1
 fi
 if [ "$C_CREATED" = 1 ]; then
   if ! absent "$CONFIG/bind"; then safe_file "$CONFIG/bind" && [ "$(cat "$CONFIG/bind")" = "$home:8237" ] && rm -f "$CONFIG/bind" || return 1; fi; rmdir "$CONFIG" || return 1
 fi
 clear_stage || return 1
 echo 'Fresh installation failed; verified owned files rolled back to absence' >&2
}
trap cleanup EXIT; trap 'exit 1' HUP INT TERM
printf 'staging\n' > "$LOCK/phase"; sync
for f in manifest.txt manifest.sig $FILES; do cp "$BUNDLE/$f" "$STAGE/$f" || die 'cannot stage signed member'; done
verify_bundle "$STAGE" || die 'staged bundle invalid'
cp "$KEY" "$STAGE/fresh-release.pem"; [ "$(sha "$STAGE/fresh-release.pem")" = "$TRUST_KEY_SHA" ] || die 'staged key mismatch' 
chmod 755 "$STAGE/$selected" "$STAGE/S99cudy-monitor" "$STAGE/update.sh" "$STAGE/detect-lan.sh"
[ "$(/bin/sh "$STAGE/update.sh" --protocol 2>/dev/null)" = monitor-signed-inbox-v1 ] || die 'signed updater protocol unavailable'
[ "$("$STAGE/$selected" --version 2>/dev/null)" = 'cudy-monitor-pro 1.3.0' ] || die 'signed binary cannot execute on this kernel'
owner_absent && no_existing || die 'existing installation appeared during staging'
# Use atomic no-overwrite hardlinks on verified same persistent mount.
mkdir "$META" || die 'metadata directory appeared'; M_CREATED=1
mkdir "$CONFIG" || die 'config directory appeared'; C_CREATED=1
ln "$STAGE/$selected" "$BIN" || die 'binary destination appeared'; B_CREATED=1
ln "$STAGE/S99cudy-monitor" "$INIT" || die 'service destination appeared'; I_CREATED=1
ln "$STAGE/detect-lan.sh" "$META/detect-lan.sh"; ln "$STAGE/update.sh" "$META/update.sh"
(set -C; printf '1.3.0\n' > "$META/VERSION") || die 'version destination appeared'
# Fixed root-owned installed binary/helper, bounded CLI; uncertain Home uses
# loopback, not a heuristic private address. Existing bind never overwritten.
home=$("$BIN" --home-lan-detect entware 2>/dev/null) || home=127.0.0.1
printf '%s\n' "$home" | awk -F. 'NF!=4{exit 1}{for(i=1;i<=4;i++)if($i!~/^(0|[1-9][0-9]?[0-9]?)$/||$i>255)exit 1;exit !($0=="127.0.0.1"||$1==10||($1==192&&$2==168)||($1==172&&$2>=16&&$2<=31))}' || die 'Home CLI returned invalid address'
(set -C; printf '%s:8237\n' "$home" > "$CONFIG/bind") || die 'bind destination appeared'
owner_absent && absent "$PIDFILE" || die 'new ownership or process conflict'
printf 'activating\n' > "$LOCK/phase"; sync
STARTED=1; /bin/sh "$INIT" start || die 'verified monitor start failed'
n=0; while [ "$n" -lt 8 ]; do
 if known_process && curl --proto '=http' --noproxy '*' -fsS --connect-timeout 1 --max-time 2 "http://$home:8237/health" 2>/dev/null | grep -qx ok; then
   auth=$(curl --proto '=http' --noproxy '*' -fsS --connect-timeout 1 --max-time 2 "http://$home:8237/api/auth/status" 2>/dev/null) || auth=
   code=$(curl --proto '=http' --noproxy '*' -sS --connect-timeout 1 --max-time 2 -o /dev/null -w '%{http_code}' "http://$home:8237/api/service/action-status" 2>/dev/null) || code=
   if [ "$auth" = '{"enabled":false,"state":"disabled","bootstrap":"local_admin"}' ]; then
     case "$home:$code" in 127.0.0.1:200) break;; 127.0.0.1:*) ;; *:403) break;; esac
   fi
 fi; n=$((n+1)); sleep 1
 done
[ "$n" -lt 8 ] && owner_absent && known_process || die 'fresh runtime identity or health not confirmed'
# Seed immutable generation only from this signed staged genesis. The updater
# sees no marker until the exact signed receipt and current reference are durable.
mkdir "$META/trust" || die 'trust directory appeared'; TRUST_CREATED=1
ln "$STAGE/fresh-release.pem" "$META/trust/bridge-release.pem" || die 'signing anchor appeared'
mkdir "$META/signed-ota" || die 'lineage directory appeared'; STATE_CREATED=1
mkdir "$META/signed-ota/fresh" || die 'fresh generation directory appeared'; GEN_CREATED=1
mkdir "$META/signed-ota/fresh/next" || die 'fresh generation assets appeared'; NEXT_CREATED=1
for f in manifest.txt manifest.sig "$selected" S99cudy-monitor update.sh detect-lan.sh; do ln "$STAGE/$f" "$META/signed-ota/fresh/next/$f" || die 'fresh receipt member appeared'; done
(set -C; printf 'committed\n' > "$META/signed-ota/fresh/phase") || die 'fresh phase appeared'
(set -C; printf 'fresh\n' > "$META/signed-ota/current") || die 'fresh pointer appeared'; sync
owner_absent && known_process || die 'fresh generation changed before enabling signed protocol'
(set -C; printf 'monitor-signed-inbox-v1\n' > "$META/update.protocol") || die 'protocol marker appeared'; MARKER_CREATED=1; sync
printf 'committed\n' > "$LOCK/phase"; sync; COMMITTED=1
clear_stage || die 'runtime verified but transaction cleanup incomplete; review retained journal'
echo "Signed fresh standalone installed ($arch); verified health and signed local-inbox genesis."
