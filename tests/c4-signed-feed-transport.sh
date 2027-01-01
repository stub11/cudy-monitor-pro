#!/bin/sh
set -eu
REPO=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
mkdir "$W/mock" "$W/temp"
SOURCE=$W/helper.sh
sed -n '/^# Signed remote feed acquisition draft/,/^verify_inbox(){/p' "$REPO/cudy-monitor/scripts/signed-standalone-ota.sh" | sed '$d' > "$SOURCE"
[ -s "$SOURCE" ]
export TRACE=$W/trace TEST_MODE=direct MODE=--check
cat > "$W/mock/curl" <<'MOCK'
#!/bin/sh
header= output= max=
while [ "$#" -gt 1 ]; do
 case "$1" in
 -D) header=$2; shift 2;;
 -o) output=$2; shift 2;;
 --max-filesize) max=$2; shift 2;;
 -w|--proto|--noproxy|--max-redirs|--connect-timeout|--max-time) shift 2;;
 *) shift;;
 esac
done
url=$1
printf '%s\n' "$url" >> "$TRACE"
case "$TEST_MODE:$url" in
 direct:*) printf 'HTTP/2 200\r\n\r\n' > "$header"; printf data > "$output"; echo 200;;
 redirect:https://github.com/*) printf 'HTTP/2 302\r\nLocation: https://release-assets.githubusercontent.com/github-production-release-asset/ok?sig=fixture\r\n\r\n' > "$header"; printf redirect > "$output"; echo 302;;
 redirect:https://release-assets.githubusercontent.com/*) printf 'HTTP/2 200\r\n\r\n' > "$header"; printf data > "$output"; echo 200;;
 badredirect:*) printf 'HTTP/2 302\r\nLocation: https://evil.invalid/anything\r\n\r\n' > "$header"; printf discard > "$output"; echo 302;;
 duplicate:*) printf 'HTTP/2 302\r\nLocation: https://release-assets.githubusercontent.com/one\r\nLocation: https://release-assets.githubusercontent.com/two\r\n\r\n' > "$header"; printf discard > "$output"; echo 302;;
 oversize:*) printf 'HTTP/2 200\r\n\r\n' > "$header"; printf data-too-long > "$output"; echo 200;;
 missing:*) printf 'HTTP/2 404\r\n\r\n' > "$header"; printf discard > "$output"; echo 404;;
 *) exit 92;;
esac
MOCK
chmod +x "$W/mock/curl"
export PATH="$W/mock:$PATH"
ARCH=aarch64; BINARY_NAME=cudy-monitor-pro-aarch64; FILES="$BINARY_NAME S99cudy-monitor update.sh detect-lan.sh"
STATE=$W/state; mkdir "$STATE"
. "$SOURCE"
REMOTE_TEMP=$W/temp
meta=https://raw.githubusercontent.com/stub11/cudy-monitor-pro/refs/heads/monitor-signed-ota-v1/standalone/1.2.31/manifest.txt
asset=https://github.com/stub11/cudy-monitor-pro/releases/download/monitor-pro-signed-v1.2.32/update.sh
testcount(){ [ "$(wc -l < "$TRACE" | tr -d ' ')" = "$1" ]; }
: > "$TRACE"; fetch_fixed "$meta" "$REMOTE_TEMP/manifest.txt" 4096 metadata; testcount 1
TEST_MODE=redirect; : > "$TRACE"; fetch_fixed "$asset" "$REMOTE_TEMP/update.sh" 4096 asset; testcount 2
for TEST_MODE in badredirect duplicate missing; do : > "$TRACE"; ! fetch_fixed "$asset" "$REMOTE_TEMP/update.sh" 4096 asset; testcount 1; done
TEST_MODE=redirect; : > "$TRACE"; ! fetch_fixed "$meta" "$REMOTE_TEMP/manifest.txt" 4096 metadata; testcount 1
TEST_MODE=oversize; : > "$TRACE"; ! fetch_fixed "$meta" "$REMOTE_TEMP/manifest.txt" 4 metadata; testcount 1
TEST_MODE=direct; : > "$TRACE"; ! fetch_fixed 'https://evil.invalid/manifest.txt' "$REMOTE_TEMP/manifest.txt" 4096 metadata; testcount 0
remote_cleanup
[ ! -e "$REMOTE_TEMP" ]
# Fresh same-version lineage has distinct exact previous hashes; no shared
# migration feed request may be made. MIPS likewise has no approved feed.
: > "$TRACE"; mkdir "$STATE/fresh"; ! remote_metadata; testcount 0
rmdir "$STATE/fresh"; ARCH=mipsel; ! remote_metadata; testcount 0
echo 'PASS fixed GitHub signed feed transport unit: direct pinned metadata, one approved CDN redirect, reject arbitrary/duplicate redirect, wrong host, 404, oversize; no network'
