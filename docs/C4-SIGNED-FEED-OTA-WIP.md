# C4 signed standalone feed — executable offline-fixture candidate, no live publication

> Integration status: Integrated in the unpublished 1.3.0 local candidate with immutable browser updater snapshots and exact version confirmation. Feed transport remains disabled by default and has not been published; the source publisher explicitly blocks the new protocol until signed artifacts and physical approval validation are implemented.

Base d4329cd33a2e04714b1dce745169b0609559e781, prior repeatable core and bootstrap. Current feature runtime c60b42a/5ed7ae3 and independent exact-target web integration remain separate. This successor adds gated remote signed metadata/artifact acquisition into the existing repeatable transaction, and offline successor-feed builder. No production key, no router, no published signed branch/tag, no changed GitHub latest.

## Fixed public channel (future separately approved publication)

- All existing legacy 1.2.30 latest metadata and assets remain untouched: old updater only updates a binary, cannot learn a new independent signer or install C4 Home helper safely. New initial signed bootstrap one command after independently verified PC transfer; initial exact old source and key fingerprints checked. Do not mark new C4 release latest.
- New updater signed-inbox protocol supports root-owned local staged inbox; if that directory exists it is authoritative. An invalid or empty local inbox never falls back to remote.
- Remote acquisition OFF by default (absent remote.enabled). Enable only after actual signed channel and owner consent verified: root-owned mode-0600 /opt/share/cudy-monitor/signed-ota/remote.enabled, exact 1 + newline. No arbitrary URL, token or credentials through client inputs. Fixed metadata path:

  https://raw.githubusercontent.com/stub11/cudy-monitor-pro/refs/heads/monitor-signed-ota-v1/standalone/<exact-current-version>/manifest.txt

  plus manifest.sig. These proposed paths are not currently published. Current version verified from signed installed lineage before request. Signed v3 canonical manifest binds old version+exact four old hashes to higher target+four new hashes, expected architecture/layout/channel; detached RSA SHA256 with independent installed public-key fingerprint. No legacy latest fallback.
- Immutable candidate assets constructed solely from signed numeric target and fixed filenames:

  https://github.com/stub11/cudy-monitor-pro/releases/download/monitor-pro-signed-v<exact-target-version>/<exact-fixed-filename>

  tag must explicitly not become GitHub latest. Never re-sign/reuse a version with modified artifact bytes. User-visible confirmation binds exact selected version; staged manifest digest additionally checked between apply preflight and staged copy. Stronger binding across separate check/apply to exact manifest digest remains a possible follow-up if multiple signed records for same version ever permitted; current release policy forbids that.
- --check downloads only signed manifest/signature (two bounded calls), verifies current lineage/source hashes and target version, prints exactly latest current. No candidate binary or persistent state mutation. --apply requires exact confirmed version; metadata signature/source+target checked before downloading four assets, verifies each SHA/ELF/script/protocol and immutable staged manifest under same generation transaction. No arbitrary executable script download from mutable branch. --rollback/--recover operate only on retained local signed artifacts, no downloads.
- Curl -q disables config, HTTPS-only with TLS1.2, direct no proxy, bounded connect/time/size, no automatic redirects. Metadata must return HTTP 200 without redirect. Release asset may return exactly one 302 to explicit release-assets.githubusercontent.com or objects.githubusercontent.com HTTPS path; duplicate/unknown host/URL/status refused before second call. No response body or CDN query printed. Actual official GitHub redirect behavior/curl BusyBox compatibility and blocked network cases still need physical test. Metadata small temp in /tmp; apply uses private persistent fetch staging under signed-ota (space preflight and per-file caps). Deletes only own known temp files; interrupted orphan fetch directory needs explicit later bounded cleanup.

## Off-device release tooling (no signing or network)

scripts/prepare-c4-legacy-bootstrap.py prepares initial exact 1.2.30 standalone bootstrap manifest and verifies signed candidate with independently authenticated public key and reviewed updater/helper digest. Candidate source must contain reviewed signed-standalone-ota.sh as actual update.sh with public SHA fingerprint pinned (not unprovisioned, not old unsigned helper). Requires approved higher version and exact compiled artifact build ledger. Maintainer real private key kept offline; scripts never sign or output private key.

scripts/prepare-c4-ota-feed.py prepare:

    python scripts/prepare-c4-ota-feed.py prepare --previous <PREVIOUS_SIGNED_BUNDLE_DIR> --public-key <AUTH_PUBLIC_PEM> --public-key-sha256 <INDEPENDENT_FINGERPRINT> --updater-sha256 <REVIEWED_EXACT_UPDATE_SHA> --repo <REVIEWED_SOURCE_REPO> --commit <EXACT_FULL_SHA> --version <APPROVED_HIGHER_VERSION> --binary <ARM64_BUILD> --binary-sha256 <INDEPENDENT_BUILD_LEDGER_SHA> --output <NEW_UNSIGNED_SUCCESSOR_DIR>

Verifies previous detached signature and exact assets; known legacy source SHA for v2; source Git commit/Cargo version and verified candidate binary SHA/ARM64 ELF/shebangs/updater public-key pin. Produces 14-line canonical v3 unsigned manifest (exact prior current version and old/new asset hashes). Authorized offline signer must sign exact manifest separately; no production key used here.

    python scripts/prepare-c4-ota-feed.py verify --previous <PREVIOUS_SIGNED_BUNDLE_DIR> --candidate <SIGNED_SUCCESSOR_DIR> --public-key <AUTH_PUBLIC_PEM> --public-key-sha256 <INDEPENDENT_FINGERPRINT> --updater-sha256 <REVIEWED_EXACT_UPDATE_SHA>

Verifies both signatures, exact canonical source/target identities and candidate artifact. Prints verified predecessor/target, manifest SHA and proposed feed path + non-latest asset tag; no actual publish or API credentials. Review each supported source-to-target mapping; if multiple versions update directly to same target, each signed source-specific manifest is distinct but target immutable release asset digest must be identical. Stable legacy latest remains unchanged until actual safe compatibility strategy separately approved.

## Testing

- Existing repeat standalone suite exercises actual /bin/sh -s immutable executor, real RSA signatures, temp owned file/journal transactions and mocked kernel/opkg/process/network; preserve two consecutive signed updates, rollback, recovery and marker/config/disk/target refusals.
- Remote test cases: gate OFF no requests; signed metadata-only check two calls; wrong target and bad signature no candidate assets; malicious redirect never contacted; allowed four candidate assets via exact versioned release tag and single CDN redirects; successful update/rollback, no leftover fetch directory; invalid explicit local inbox cannot trigger remote fallback. All synthetic; no actual GitHub requests.
- Extracted transport unit: direct fixed metadata, allowed CDN redirect, wrong host, metadata redirect, duplicate/evil redirect, HTTP404, size cap; no actual network.
- Updated offline builder fixture: previous v2 signed bootstrap → signed v3 successor from synthetic Git repo/Cargo version/ELF, real disposable RSA; wrong key/artifact/template refuses. Private fixture keys deleted; no production trust.
- No physical power-cut or actual external feed availability tested. Partial staging before pending pointer, corrupted owner configuration and uncertain process identity remains fail-closed/manual recovery; no universal rollback promise. Multiple journals retained (capacity checked; safe retention cleanup still needed).

## Release gates not solved here

Actual signer provisioning/rotation, approved higher version and real ARM64 artifact from exact combined runtime, new package/release pipeline not latest, initial verified owner bootstrap and hardware test on spare equivalent Keenetic Ported/Entware, Home vs guest/WAN and resource budget, remote redirect/timeouts on actual firmware, web exact-target/nonce and immutable updater invocation, actual integrated browser check/apply/rollback test. Auth C4 remains mandatory; update protocol marker from signed initial helper only, root-owned immutable. Existing IPK/native package owners require separate signed package-manager adapters and lifecycle/hook/DB/power-loss tests. MIPSEL testing not stable. Do not ship merely because offline fixture passed.

## Independent security review hardening (mandatory before merge)

QA found that an earlier candidate invoked an installed binary for --version / self-health before comparing its signed asset digest, and recovery could invoke a tampered INIT. Correct order here: verify signed lineage and exact installed bytes first; compare actual live /proc/PID/exe SHA256 with signed binary, never execute /proc/PID/exe; invoke signed BIN for version only after digest check. Stop/start only after verified exact signed source or target asset set and process proof. Mixed or tampered running state is refused with retained recovery journal before executing INIT. Separate tests replace BIN/INIT with harmless marker scripts and assert marker not executed. No bypass to attain health success.

Production PATH fixed native-first, then verified Entware directories; native stat/readlink required, trusted canonical /opt mount ancestors and root-owned non-group/world-writable directory/tool/opkg/DB/file list checks. A writable ancestor or symlinked child under /opt refuses. Exact real Keenetic canonical /opt (e.g. possible sticky temporary mount ancestor) has not been validated; no permissive exception is assumed. Synthetic fixture explicitly rewrites SYSTEM_ROOT and uses mocked root ownership for temp-only tests.

Runtime has 8s bound for update check. Notification-only --check verifies signed lineage, exact disk and live /proc bytes/version, and protocol marker, but never calls router self HTTP (could exhaust HTTP worker pool). Detached apply/rollback/recovery repeat complete local health/auth proof before and after mutations. Remote check metadata connect2s/max2.5s each, <=5s external request time, outer runtime timeout still fails cleanly if network or local proof exceeds budget. No unsafe slow fallback. Apply network metadata max10s each and asset max45s each, background only. Signed generation current pointer and remote gate rechecked under lock immediately before activation; rollback current pointer rechecked after lock.
