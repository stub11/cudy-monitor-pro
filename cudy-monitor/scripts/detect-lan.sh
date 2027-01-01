#!/bin/sh
# Read-only firmware-designated home LAN discovery. No address heuristics.
# The same proof is required for explicit --bind-ip: it is not an override.
set -eu
SYSTEM_ROOT=''
ROOT=${SYSTEM_ROOT%/}
fail() { echo "Cannot uniquely identify a trusted LAN IPv4: $*. Use --local or obtain verified home LAN diagnostics; no network settings changed." >&2; exit 1; }
native_tool() {
  for d in /sbin /usr/sbin /bin /usr/bin; do
    candidate=$ROOT$d/$1
    [ -x "$candidate" ] || continue
    real=$(readlink -f "$candidate" 2>/dev/null) || return 1
    opt=$(readlink -f "$ROOT/opt" 2>/dev/null || echo "$ROOT/opt")
    case "$real" in "$ROOT/opt"/*|"$opt"/*) continue ;; esac
    printf '%s\n' "$candidate"; return 0
  done
  return 1
}
IP_TOOL=$(native_tool ip || true)
[ -n "$IP_TOOL" ] || fail "native ip unavailable"
bounded() {
  # verify-home is invoked by the daemon inside its own 500ms capped process
  # group. Do not start a nested timeout group that could escape cancellation.
  case "$MODE" in verify-home|detect-bounded|validate-bounded) "$@" 2>/dev/null;; *) "$TIMEOUT" 3 "$@" 2>/dev/null;; esac
}
valid_iface() { case "$1" in ''|lo|*[!a-zA-Z0-9_.-]*) return 1;; esac; [ "${#1}" -le 15 ]; }
one_line() { [ -n "$1" ] && [ "$(printf '%s\n' "$1" | wc -l | tr -d ' ')" = 1 ]; }
private_ipv4() {
  printf '%s\n' "$1" | awk -F. 'NF!=4{exit 1}{for(i=1;i<=4;i++)if($i !~ /^(0|[1-9][0-9]?[0-9]?)$/||$i>255)exit 1;exit !($1==10||($1==192&&$2==168)||($1==172&&$2>=16&&$2<=31))}'
}
case "${1:-}" in
 detect|detect-bounded) [ "$#" = 1 ] || exit 2 ;;
 validate|validate-bounded) [ "$#" = 2 ] || exit 2; private_ipv4 "$2" || fail "not a private IPv4" ;;
 verify-home) [ "$#" = 3 ] || exit 2; private_ipv4 "$2" && valid_iface "$3" || fail "invalid home pair" ;;
 *) echo "Usage: $0 detect | validate PRIVATE_HOME_IPV4 | verify-home PRIVATE_HOME_IPV4 INTERFACE" >&2; exit 2 ;;
esac
MODE=$1
# Internal modes are called only by Rust with a hard process-group bound.
# Legacy shell entrypoints have no such parent and retain native timeout.
TIMEOUT=
case "$MODE" in verify-home|detect-bounded|validate-bounded) ;; *)
  TIMEOUT=$(native_tool timeout || true)
  [ -n "$TIMEOUT" ] || fail "bounded native command unavailable";;
esac
WANTED_IP=${2:-}; WANTED_IFACE=${3:-}
OS_ID=
if [ -f "$ROOT/etc/os-release" ]; then
  OS_ID=$(awk '
    /^ID=/{n++;v=substr($0,4);gsub(/\047|"/,"",v);if(v!~/^[A-Za-z0-9._-]+$/)bad=1}
    END{if(n>1||bad)exit 1;print v}
  ' "$ROOT/etc/os-release") || fail "invalid OS identity"
fi
IFACE=; DESIGNATED_IP=; NDM_MASK=
if [ -f "$ROOT/etc/openwrt_release" ]; then
  # Only validated OpenWrt marker, never source shell release metadata.
  count=$(awk '/^DISTRIB_ID=/{n++; if($0=="DISTRIB_ID=\047OpenWrt\047" || $0=="DISTRIB_ID=\"OpenWrt\"" || $0=="DISTRIB_ID=OpenWrt")ok++}END{print n==1&&ok==1?"yes":"no"}' "$ROOT/etc/openwrt_release")
  [ "$count" = yes ] || fail "unrecognized OpenWrt firmware"
  case "$OS_ID" in ""|openwrt|OpenWrt) ;; *) fail "conflicting OS identity";; esac
  [ -z "$(native_tool ndmc || true)" ] || fail "conflicting firmware tools"
  UCI=$(native_tool uci || true)
  [ -n "$UCI" ] || fail "native UCI unavailable"
  [ "$(bounded "$UCI" -q get network.lan || true)" = interface ] || fail "logical LAN missing"
  dev=$(bounded "$UCI" -q get network.lan.device || true)
  old=$(bounded "$UCI" -q get network.lan.ifname || true)
  if [ -n "$dev" ]; then
    [ -z "$old" ] || [ "$dev" = "$old" ] || fail "conflicting LAN device declarations"
    IFACE=$dev
  else
    IFACE=$old
  fi
  valid_iface "$IFACE" || fail "LAN device ambiguous"
  # A logical LAN must be exclusively assigned to the named home firewall
  # zone. Reject missing/ambiguous zones and network aliases on that device.
  netcfg=$(bounded "$UCI" -q show network) || fail "network inventory unavailable"
  [ "${#netcfg}" -le 16384 ] || fail "network inventory too large"
  printf '%s\n' "$netcfg" | awk -v iface="$IFACE" '
    /^network\.[^.]+\.(device|ifname)=/ {
      key=$0; sub(/=.*/,"",key); split(key,k,".");
      value=$0; sub(/^[^=]*=/,"",value); gsub(/\047/,"",value);
      n=split(value,dev," "); for(i=1;i<=n;i++)if((dev[i]==iface||dev[i]=="@lan")&&k[2]!="lan")bad=1
    }END{exit bad?1:0}
  ' || fail "LAN device shared by another logical network"
  zones=$(bounded "$UCI" -q show firewall) || fail "firewall zone inventory unavailable"
  [ "${#zones}" -le 16384 ] || fail "firewall inventory too large"
  printf '%s\n' "$zones" | awk -v iface="$IFACE" '
    /^firewall\.[^.]+=(zone|\047zone\047)$/ {k=$0; sub(/=.*/,"",k); zone[k]=1}
    /^firewall\.[^.]+\.(name|network|device)=/ {
      key=$0; sub(/=.*/,"",key); base=key; sub(/\.[^.]+$/,"",base);
      value=$0; sub(/^[^=]*=/,"",value); gsub(/\047/,"",value);
      if(key~/\.name$/){name[base]=value; names[base]++}
      else if(key~/\.network$/){net[base]=value; networks[base]++}
      else{devices[base]=value; device_count[base]++}
    }
    END{
      for(k in zone){
        if(names[k]!=1||networks[k]>1||device_count[k]>1)bad=1;
        if(name[k]=="lan"){home_names++; home_key=k}
        n=split(net[k],words," "); for(i=1;i<=n;i++)if(words[i]=="lan"){
          found++; if(name[k]=="lan"&&names[k]==1&&networks[k]==1&&n==1)valid++;
        }
      }
      if(home_names!=1)bad=1;
      for(k in zone){
        d=split(devices[k],dev," "); for(j=1;j<=d;j++){
          if(k!=home_key&&(dev[j]==iface||dev[j]~/[^A-Za-z0-9_.-]/))bad=1;
        }
      }
      exit !(found==1&&valid==1&&!bad)
    }
  ' || fail "logical LAN does not belong exclusively to the home firewall zone"
else
  # NDM Home queried via the native CLI, not an Entware executable or a
  # guessed br0. Recognized textual schema only: any new schema fails closed.
  case "$OS_ID" in ""|keenetic|keeneticos|keenetic-ported) ;; *) fail "unrecognized NDM firmware identity";; esac
  NDM=$(native_tool ndmc || true)
  [ -n "$NDM" ] || fail "firmware has no recognized home-LAN source"
  [ -z "$(native_tool uci || true)" ] || fail "conflicting firmware tools"
  ndm_out=$(bounded "$NDM" -c 'show interface Home') || fail "NDM Home query failed"
  [ "${#ndm_out}" -le 16384 ] || fail "NDM response too large"
  ndm_fields=$(printf '%s\n' "$ndm_out" | awk '
    /^[ \t]*(id|type|interface-name|address|mask|security-level|global|state|link):[ \t]*/ {
      # NDM aligns field colons at each hierarchy level; nested address/link
      # must not overwrite Home values. Tabs have ambiguous visual columns.
      key=$0; sub(/^[ \t]*/,"",key); sub(/:.*/,"",key)
      indent=match($0,/[^ \t]/)-1; column=index($0,":")-1
      if(substr($0,1,indent)~/\t/)bad=1
      v=$0; sub(/^[^:]*:[ \t]*/,"",v); sub(/[ \t\r]+$/,"",v);
      rec++; k[rec]=key; val[rec]=v; ind[rec]=indent; col[rec]=column;
      if(rec==1||column<minimum)minimum=column;
      if(indent>0)aligned=1
    }
    END{
      if(bad||!rec)exit 1;
      # Legacy unindented schema has no nested records. Aligned schema
      # requires each required key exactly once at the common minimum column.
      for(j=1;j<=rec;j++)if(!aligned||col[j]==minimum){
        n[k[j]]++; f[k[j]]=val[j]; if(ind[j]>maxindent)maxindent=ind[j]
      }
      # A deeper colon alone is insufficient: the nested field must also
      # start beyond every top-level key. Mixed/shallower alignment denies.
      if(aligned)for(j=1;j<=rec;j++)if(col[j]>minimum&&ind[j]<=maxindent)exit 1;
      split("id type interface-name address mask security-level global state link",keys," ");
      for(i in keys) if(n[keys[i]]!=1)exit 1;
      if(f["id"] !~ /^Bridge[0-9]+$/||f["type"]!="Bridge"||f["interface-name"]!="Home"||f["security-level"]!="private"||f["global"]!="no"||f["state"]!="up"||f["link"]!="up")exit 1;
      print f["address"] " " f["mask"]
    }') || fail "NDM Home schema missing or ambiguous"
  set -- $ndm_fields
  [ "$#" = 2 ] || fail "NDM address/mask missing"
  DESIGNATED_IP=$1; NDM_MASK=$2
  private_ipv4 "$DESIGNATED_IP" || fail "NDM Home is not private IPv4"
fi
# All addresses, not a single device query, to reject duplicate IPs.
# Strict ip -o schema. Reject malformed, loopback and non-unicast /31+/0.
addresses=$(bounded "$IP_TOOL" -4 -o addr show) || fail "kernel addresses unavailable"
[ "${#addresses}" -le 16384 ] || fail "address inventory too large"
selected=$(printf '%s\n' "$addresses" | awk -v iface="$IFACE" -v ip="$DESIGNATED_IP" '
  NF==0{next}
  {if(NF<6||$1 !~ /^[0-9]+:$/||$3!="inet")bad=1
   name=$2; sub(/@if[0-9]+$/,"",name)
   split($4,a,"/"); if(a[2] !~ /^[0-9]+$/)bad=1
   count[a[1]]++;
   if((iface!="" && name==iface)||(ip!="" && a[1]==ip)){
      n++; chosen=name " " a[1] " " a[2]; addr=a[1];
      if(a[2]<1||a[2]>30)bad=1;
      scoped=0; for(i=5;i<NF;i++) if($i=="scope"&&($(i+1)=="global"||$(i+1)=="link"))scoped++;
      if(scoped!=1)bad=1;
   }}
  END{if(bad||n!=1||count[addr]!=1)exit 1; print chosen}
') || fail "home address missing, duplicate or ambiguous"
# Save arguments before splitting fixed validated output.
set -- $selected
[ "$#" = 3 ] || fail "invalid kernel address record"
HOME_IFACE=$1; HOME_IP=$2; PREFIX=$3
valid_iface "$HOME_IFACE" && private_ipv4 "$HOME_IP" || fail "home device/address invalid"
# Verify assigned address is a usable host, match the NDM mask when supplied,
# and derive the exact connected-network address to find in the kernel FIB.
network=$(awk -v ip="$HOME_IP" -v p="$PREFIX" -v mask="$NDM_MASK" 'BEGIN{
  split(ip,a,"."); n=0; for(i=1;i<=4;i++)n=n*256+a[i];
  block=2^(32-p); lo=int(n/block)*block; hi=lo+block-1;
  if(n==lo||n==hi)exit 1;
  m=4294967296-block; result=""; actual="";
  for(i=3;i>=0;i--){d=int(lo/(256^i))%256;k=int(m/(256^i))%256; result=result (i==3?"":".") d; actual=actual (i==3?"":".") k}
  if(mask!=""&&mask!=actual)exit 1; print result "/" p
}') || fail "home mask or network mismatch"
routes=$(bounded "$IP_TOOL" -4 route show) || fail "kernel routes unavailable"
[ "${#routes}" -le 16384 ] || fail "route inventory too large"
printf '%s\n' "$routes" | awk -v iface="$HOME_IFACE" -v net="$network" '
  {dev="";scope="";via=0; for(i=1;i<NF;i++){if($i=="dev")dev=$(i+1);if($i=="scope")scope=$(i+1);if($i=="via")via=1}
   if($1=="default"&&dev==iface)bad=1
   if($1==net){n++;if(dev==iface&&!via&&scope=="link")valid++}
  }END{exit !(n==1&&valid==1&&!bad)}
' || fail "home device has no unique on-link route or is an uplink"
# The caller's requested pair is retained in variables by the dispatch below.
case "$MODE" in
 detect|detect-bounded) printf '%s\n' "$HOME_IP" ;;
 validate|validate-bounded) [ "$WANTED_IP" = "$HOME_IP" ] || fail "requested address is not designated Home"; printf '%s\n' "$HOME_IP" ;;
 verify-home) [ "$WANTED_IP" = "$HOME_IP" ] && [ "$WANTED_IFACE" = "$HOME_IFACE" ] || fail "listener does not match designated Home"; printf '%s\n' "$HOME_IP" ;;
esac
