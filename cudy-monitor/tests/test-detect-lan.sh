#!/bin/sh
# Isolated firmware home-LAN fixture, no real tools or network access.
set -eu
ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
DIR=$(mktemp -d)
trap 'rm -rf "$DIR"' EXIT
# Generated synthetic-only address octets; not captured user data.
ip4() { printf '%s.%s.%s.%s' "$1" "$2" "$3" "$4"; }
export HOME_IP=$(ip4 10 77 1 1)
export GUEST_IP=$(ip4 10 77 2 1)
export MULTI_IP=$(ip4 10 77 3 1)
export OTHER_IP=$(ip4 10 77 1 2)
export HOME_NET=$(ip4 10 77 1 0)
export GUEST_NET=$(ip4 10 77 2 0)
export WAN_IP=$(ip4 192 168 10 2)
export WAN_GW=$(ip4 192 168 10 1)
export WAN_NET=$(ip4 192 168 10 0)
export MASK_IP=$(ip4 255 255 255 0)
mkdir -p "$DIR/fs/etc" "$DIR/fs/sbin"
sed "s|^SYSTEM_ROOT=''$|SYSTEM_ROOT='$DIR/fs'|" "$ROOT/scripts/detect-lan.sh" > "$DIR/fixture.sh"
cat > "$DIR/fs/sbin/timeout" <<'INNER'
#!/bin/sh
shift
exec "$@"
INNER
cat > "$DIR/fs/sbin/ip" <<'INNER'
#!/bin/sh
case "$*" in
 '-4 -o addr show')
  [ "$TEST_CASE" != missing_addr ] || exit 1
  printf '%s\n' "2: br-home inet ${HOME_IP}/24 scope global br-home" "3: br-guest inet ${GUEST_IP}/24 scope global br-guest" "4: wan inet ${WAN_IP}/24 scope global wan"
  case "$TEST_CASE" in duplicate) echo "5: other inet ${HOME_IP}/24 scope global other";; multi) echo "6: br-home inet ${MULTI_IP}/24 scope global br-home";; esac ;;
 '-4 route show')
  [ "$TEST_CASE" != missing_route ] || exit 1
  printf '%s\n' "default via ${WAN_GW} dev wan" "${GUEST_NET}/24 dev br-guest scope link" "${WAN_NET}/24 dev wan scope link"
  case "$TEST_CASE" in
   offlink) echo "${HOME_NET}/24 via ${OTHER_IP} dev br-home";;
   default_home) printf '%s\n' "${HOME_NET}/24 dev br-home scope link" "default via ${OTHER_IP} dev br-home";;
   duplicate_route) printf '%s\n' "${HOME_NET}/24 dev br-home scope link" "${HOME_NET}/24 dev br-guest scope link";;
   *) echo "${HOME_NET}/24 dev br-home scope link";;
  esac ;;
 *) exit 1;;
esac
INNER
cat > "$DIR/uci" <<'INNER'
#!/bin/sh
case "$*" in
 '-q get network.lan') echo interface;;
 '-q get network.lan.device') case "$TEST_CASE" in conflict|openwrt|duplicate|multi|offlink|default_home|duplicate_route|missing_addr|missing_route|guest_alias|guest_zone_device|duplicate_zone_lan|foreign_wildcard_zone) echo br-home;; guest_uci) echo br-guest;; bad_device) echo 'br-home br-guest';; *) exit 1;; esac ;;
 '-q show network')
   printf '%s\n' "network.lan=interface" "network.guest=interface" "network.guest.device='br-guest'" ;
   case "$TEST_CASE" in guest_alias) echo "network.guest.ifname='@lan'";; esac ;;
 '-q show firewall')
   printf '%s\n' "firewall.@zone[0]=zone" "firewall.@zone[0].name='lan'" "firewall.@zone[0].network='lan'" "firewall.@zone[1]=zone" "firewall.@zone[1].name='guest'" "firewall.@zone[1].network='guest'" ;
   case "$TEST_CASE" in guest_zone_device) echo "firewall.@zone[1].device='br-home'";;
     duplicate_zone_lan) printf '%s\n' "firewall.@zone[2]=zone" "firewall.@zone[2].name='lan'" "firewall.@zone[2].device='br-home'";;
     foreign_wildcard_zone) echo "firewall.@zone[1].device='br+'";; esac ;;
 '-q get network.lan.ifname') case "$TEST_CASE" in conflict) echo br-guest;; legacy) echo br-home;; *) exit 1;; esac ;;
 *) exit 1;;
esac
INNER
cat > "$DIR/ndmc" <<'INNER'
#!/bin/sh
[ "$*" = '-c show interface Home' ] || exit 1
# Synthetic values, real observed alignment only: top-level colons at 17,
# nested address/link colons at 25. No actual router addresses or identities.
width=17
[ "$TEST_CASE" != ndm_flat ] || width=0
field() { printf '%*s: %s\n' "$width" "$1" "$2"; }
field id Bridge0; field type Bridge; field interface-name Home
field link up; field state up; field address "$HOME_IP"; field mask "$MASK_IP"; field global no
case "$TEST_CASE" in ndm_bad_value) field security-level public;; *) field security-level private;; esac
case "$TEST_CASE" in
 ndm_nested|ndm_no_timeout)
  printf '%25s: %s\n' address "$GUEST_IP" address "$OTHER_IP" link down ;;
 ndm_duplicate) echo "address: ${GUEST_IP}";;
 ndm_duplicate_equal) field address "$GUEST_IP";;
 ndm_bad) echo 'security-level: public';;
 ndm_nested_ambiguous) printf '%18s: %s\n' address "$GUEST_IP";;
 ndm_nested_shallower) printf '%16s: %s\n' link down;;
 ndm_tab) printf '\taddress: %s\n' "$GUEST_IP";;
esac
INNER
chmod +x "$DIR/"uci "$DIR/"ndmc "$DIR/fs/sbin/"*
export TEST_CASE=openwrt
cp "$DIR/uci" "$DIR/fs/sbin/uci"
printf '%s\n' "DISTRIB_ID='OpenWrt'" > "$DIR/fs/etc/openwrt_release"
run() { sh "$DIR/fixture.sh" "$@"; }
yes_ip() { [ "$(run "$@")" = ${HOME_IP} ]; }
no() { if run "$@" >"$DIR/out" 2>"$DIR/err"; then echo "Unexpected acceptance: $TEST_CASE $*" >&2; exit 1;fi; grep -q 'Cannot uniquely identify a trusted LAN IPv4' "$DIR/err"; }
yes_ip detect
printf '%s\n' ID=other > "$DIR/fs/etc/os-release"; no detect; rm "$DIR/fs/etc/os-release"
yes_ip validate ${HOME_IP}
yes_ip verify-home ${HOME_IP} br-home
no validate ${GUEST_IP}
no validate ${WAN_IP}
no validate 127.0.0.1
no validate fd00::1
no verify-home ${HOME_IP} br-guest
for TEST_CASE in conflict bad_device duplicate multi offlink default_home duplicate_route missing_addr missing_route; do no detect; done
TEST_CASE=legacy; yes_ip detect
# UCI lan accidentally sharing guest device cannot grant anonymous access.
for TEST_CASE in guest_uci guest_alias guest_zone_device duplicate_zone_lan foreign_wildcard_zone; do no detect; done
rm "$DIR/fs/etc/openwrt_release" "$DIR/fs/sbin/uci"
TEST_CASE=unknown; no detect
cp "$DIR/ndmc" "$DIR/fs/sbin/ndmc"
TEST_CASE=ndm; yes_ip detect; printf '%s\n' ID=other > "$DIR/fs/etc/os-release"; no detect; rm "$DIR/fs/etc/os-release"; yes_ip validate ${HOME_IP}; no validate ${GUEST_IP}
for TEST_CASE in ndm_nested ndm_flat; do yes_ip detect; yes_ip verify-home ${HOME_IP} br-home; done
for TEST_CASE in ndm_duplicate ndm_duplicate_equal ndm_bad ndm_bad_value ndm_nested_ambiguous ndm_nested_shallower ndm_tab; do no detect; no verify-home ${HOME_IP} br-home; done
# Real Keenetic Ported preflight had no native timeout. Daemon verify-home
# is already process-group bounded in Rust; fixture models that parent via
# host timeout. Standalone detect/validate cannot silently execute unbounded.
rm "$DIR/fs/sbin/timeout"
TEST_CASE=ndm_no_timeout; no detect; no validate ${HOME_IP}
[ "$(timeout 5 sh "$DIR/fixture.sh" verify-home ${HOME_IP} br-home)" = "${HOME_IP}" ]
[ "$(timeout 5 sh "$DIR/fixture.sh" detect-bounded)" = "${HOME_IP}" ]
[ "$(timeout 5 sh "$DIR/fixture.sh" validate-bounded ${HOME_IP})" = "${HOME_IP}" ]
no validate-bounded ${GUEST_IP}
no verify-home ${HOME_IP} br-guest
cat > "$DIR/fs/sbin/timeout" <<'INNER'
#!/bin/sh
shift
exec "$@"
INNER
chmod +x "$DIR/fs/sbin/timeout"
cp "$DIR/uci" "$DIR/fs/sbin/uci"
TEST_CASE=conflicting_tools; no detect
echo "PASS strict UCI LAN/legacy UCI and documented NDM Home schema; rejects guest explicit bind, WAN, duplicates, ambiguity, routes, unknown/conflicting firmware; no heuristic fallback"
