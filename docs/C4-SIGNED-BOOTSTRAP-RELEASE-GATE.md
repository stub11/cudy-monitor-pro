# Monitor Pro C4 trusted migration — standalone candidate, NOT a finished OTA release

> Integration status: The following text records the initial 1.2.30-baseline prototype. It is now integrated in the unpublished 1.3.0 local candidate together with a repeatable signed standalone updater and exact-version browser confirmation. No production trust anchor or physical migration has been approved; package-owned/native signed updates remain blocked.

Baseline: exact migration WIP 6503cab4bb9691177404dd0ad8586a875a9db091. C4 combined functionality observed c60b42a1dfbe50b308e72486c2f90bc479884993, diagnostic test successor 5ed7ae3. Its Cargo version is still 1.2.30. This branch is isolated migration tooling, not merged into final runtime. No real key, router operation, upload, publish, GitHub latest change or network download done here.

## 1. Crucial release incompatibility

Stable Entware 1.2.30 (tag 4413aff) installed update.sh reads GitHub releases/latest/download/latest.txt (two-line version + SHA256). It downloads only raw cudy-monitor-pro-aarch64 from release tag. The old updater does not verify a maintainer signature, does not update init/helper/updater together, and may overwrite an opkg-owned binary without updating package ownership. Old standalone setup may not even contain the LAN helper; C4 requires a verified Home helper before granting no-key local accesses. If we publish new raw C4 binary as ordinary GitHub latest, users who click old UI updater could lose verified Home access, retain unsafe updater, or corrupt IPK version agreement. **Do not make C4 latest or alter existing 1.2.30 assets/metadata.** The current stable must stay functional until migration is verified.

No cryptographic way to retroactively teach the old updater new trust through an untrusted release channel. A signed manifest received from the same untrusted endpoint does not itself authenticate a new key. The only honest initial route is an independently authenticated owner/maintainer bootstrap; one local command after verified file transfer, no reinstall or deletion. Do not promise old UI automatic direct upgrade.

## 2. Narrow direct candidate: exact 1.2.30 standalone ARM64 Entware

Known historical binary SHA256 from actual stable download: 405a6868545ead7d4c302c3f3fbb98e722e7818c2b49cd5ef34d2e135e03f9e2. Old init/updater/detector bytes derived from stable tag. Signed source identities included; stale binary-only-updated installs with different support scripts explicitly refused, not called "all 1.2.30 compatible". Old detect-lan.sh may legitimately be absent (old standalone installer omission); if present its bytes must match. Current binary/version, process, package ownership/mount, config and health all checked. Exact previous bytes retained privately.

New canonical 13-line manifest monitor-pro-bridge-c4-v2:

    monitor-pro-bridge-c4-v2
    version=<explicit approved higher release version>
    arch=aarch64-3.10
    channel=stable
    layout=standalone
    <oldsha>  previous:cudy-monitor-pro-aarch64
    <oldsha>  previous:S99cudy-monitor
    <oldsha>  previous:update.sh
    <oldsha>  previous:detect-lan.sh
    <newsha>  cudy-monitor-pro-aarch64
    <newsha>  S99cudy-monitor
    <newsha>  update.sh
    <newsha>  detect-lan.sh

Channel means verified stable eligibility, **not** actual GitHub latest. Exact candidate bundle (four assets + manifest.txt + detached RSA/SHA256 signature) verified before executing candidate binary or service stop. New version must be higher than 1.2.30. Verification includes ARM64 ELF header, version, root-owned paths, exact old source and target hashes, sufficient storage, rollback snapshot and process identity. No scripts from mutable main and no arbitrary URL in manifest.

C4-specific self-health:
- Legacy no-key action-status 200; candidate C4 no-key router self on loopback 200 maintenance, router self on private LAN listener expected 403 (not Home peer). Candidate /health exact ok and disk/running version verified even with intentional local self denial. Auth status exact known JSON and valid-key negative/positive checks. No send of key in argv/logs.
- Legacy valid token lacking marker: candidate may add exactly root-owned 0600 marker containing 1 + newline, and no other config drift. New expected config index fixed after initial success. Existing marker/key unchanged. Failed activation restores original settings; explicit rollback of successful C4 transition retains newly migrated marker with still-valid key; legacy 1.2.30 honors that key. Invalid/missing token under marker refuses. No early candidate self health 403 accepted for wrong auth profile.
- Recovery again verifies independently pinned key, exact signed staged candidate/old backup, phase and owner lock. Coherent interrupted activation restores previous; committed/rolled-back stale lock can be cleared only after final version/health/config/hash checks. Corrupted staged signature or previous backup refuses before stopping any service. Actual flash power loss, partially written journal before snapshot and interrupted config directory rename remain unverified; no broad recovery promise.

## 3. Offline builder and exact one-command entrypoint (after approvals)

Tools scripts/prepare-c4-legacy-bootstrap.py, cudy-monitor/scripts/bootstrap-c4-standalone.sh, legacy-entware-bridge.sh. No production key generated or bundled; bridge templates remain unprovisioned. Maintainer keeps private signing key offline, authenticated public-key fingerprint and exact audited helper template SHA provided out-of-band. Use controlled PC (not router or browser agent) with exact approved candidate source commit and verified ARM64 build artifact.

1. Choose higher version only after owner/maintainer approval; build reproducible reviewed final code. **Current source version 1.2.30 is not acceptable.** Initial offline packer insists the candidate updater is exact update-c4-gate.sh content copied as update.sh in reviewed candidate source. It fails closed for legacy binary-only unsigned updater. This temporary gate deliberately does not provide repeatable in-app OTA; cannot be released as final intended functionality.
2. Off-device:
   
       python scripts/prepare-c4-legacy-bootstrap.py prepare --repo <REVIEWED_CANDIDATE_REPO> --commit <EXACT_FULL_SHA> --version <APPROVED_HIGHER_VERSION> --binary <ARM64_BUILD> --binary-sha256 <INDEPENDENT_BUILD_LEDGER_SHA> --output <NEW_PRIVATE_BUNDLE_DIR>
   
   It reads Git commit bytes, checks Cargo version and binary ELF/digest, known 1.2.30 previous asset identities, writes canonical unsigned manifest. It never signs/executes binary.
3. Authorized offline maintainer signs **exact manifest bytes** with independently protected real key: detached RSA/SHA256 signature. Never transfer private key to router/chat/CI/log. This is a deliberate release operation outside this local work.
4. Off-device:
   
       python scripts/prepare-c4-legacy-bootstrap.py verify --bundle <SIGNED_BUNDLE> --public-key <AUTHENTICATED_PUBLIC_PEM> --public-key-sha256 <VERIFIED_OUT_OF_BAND_FINGERPRINT> --bridge-template cudy-monitor/scripts/legacy-entware-bridge.sh --bridge-template-sha256 <INDEPENDENT_REVIEWED_TEMPLATE_SHA> --output <NEW_PRIVATE_VERIFIED_BOOTSTRAP_DIR>
   
   Verify signature, exact assets/old identity, independent key/template fingerprints, output pinned bridge.sh, public key, signed bundle, pinned bootstrap.sh + checksum inventory. Fixture key used only in temporary test and deleted. The checksum inventory and bootstrap.sh digest themselves must be authenticated separately; do not obtain both from unverified artifact source.
5. On spare supported router only after explicit authorized hardware test and local backup/rollback route, transfer the exact **verified directory** via existing authenticated SSH/SCP. Use root-owned private directory, compare independently authenticated launcher/directory checksums before execution. Run sh bootstrap.sh --check to validate pins, signed manifest and read-only platform/owner, then one command sh bootstrap.sh --apply after owner reviews preflight. It copies only independently pinned public trust key into Monitor-owned trust directory (never overwrites different key, leaves verified key for recovery), then invokes signed transaction. No arbitrary download, login bypass, firewall/DNS/other service changes. Bridge checks actual source assets, config, disk, live process, ownership, no-key/auth health before accepting update. Explicit trusted same bridge --recover or --rollback after verified transfer, not old updater; don't run on live user router from this runbook.
6. Initial artifact can only be non-latest explicit migration package after independent release approval and physical tests. Do not replace historical latest or advertise all installs. Existing exact 1.2.30 IPK/Native need their own signed transactions (§5).

## 4. Repeatable signed in-app OTA / rollback: concrete necessary design (not implemented)

This is the actual user requirement. Temporary updater gate is **not final**. Minimal path is to extend the already tested signed transaction core, not re-enable old binary-only helper or weaken Home proof.

- Persist authenticated signer fingerprint and trusted installed release identity (manifest and detached signature, exact installed owned asset bytes and version), transaction generation and rollback record under root-owned Monitor metadata. Verify installed manifest versus actual current package/standalone bytes before any further check/apply. Each new signed canonical manifest includes exact source current version/asset identities, layout/ABI/channel, higher target and target artifact hashes. Monotonic upgrade check and trusted source identity prohibit replay/downgrade; rollback only to retained verified previous version. Signer rotation/revocation follows prior runbook; no candidate-provided trust root.
- New fixed signed update channel distinct from legacy GitHub latest, e.g. explicit immutable versioned release assets plus signed index. Download only pre-approved exact repo host/path (HTTPS with bounded retries, no unsafe redirect or non-HTTPS fallback); verify detached signature with pinned key, schema, signer/channel, source version/identity, target asset hashes before parsing metadata/use. A mutable index is only an untrusted transport; trust comes from signature and monotonic installed version. No arbitrary executable content. Legacy clients remain on historical latest until compatibility separately proven.
- New signed updater --check can verify metadata only and emit existing UI-compatible numeric latest/current plus verified changelog; no actual install. --apply must use exact signed release manifest and same persistent transaction lock, staged assets, ownership-preserving commit, config/auth/health proof. --rollback validates retained previous signed asset and immutable config/marker guarantees. C4 browser session/owner nonce confirmation remains mandatory; update/rollback only explicit allowlisted action. Current runtime legacy --apply path is insufficient; rollback UI and dispatcher must show real done/failed/recovery-required, not "202 started = done".
- Journal design for multiple cycles: preserve original trusted transaction while staging next generation, separately fsync verified staging, atomically transition durable generation pointer and lock before stop, retain previous good generation until new version verified; only then bounded safe cleanup of older owned journals with explicit retained rollback floor. Current WIP single retained journal refuses second update; removing or renaming it blindly is not safe. Power cut at every stage (including before lock copy, staging, after stop, partial write, after commit before lock removal and during rollback) must reconcile exact signed generation; no arbitrary process kill or unrelated opkg action.
- Tests first: same/older release rejection, revoked/wrong key/signature/digest, mutable-manifest tamper, mismatched source/current version, no free space, replay or concurrent actions, Home proof still valid, no key local-self expected denial, valid old token marker migration, actual two consecutive signed updates (e.g. 1.2.30→approved A→approved B) then rollback B→A, interrupted second update retains A. Physical hardware and actual signed candidate required. Until tested, **block stable release** for promised repeatable OTA.

## 5. Remaining routes/critical gates

- Entware IPK: prior WIP signed package inspector + opkg adapter exact old 1.2.30-1. It hard-pins legacy postinst/prerm SHA; C4 changed postinst to fresh-only Home bind. Neither actual new reviewed hook allowlist nor C4-specific health/marker migration is integrated here. Do not manually copy package-managed files; semantic package DB, exact source/current/target artifact and opkg solver/rollback needed. Legacy old UI binary-only cannot be used. Actual opkg partial recovery still blocked.
- Native APK: legacy easy-install --update pinned old prerelease 1.2.25; WIP strict native dispatcher routes existing 1.2.28–30 safe checks but no complete signed APK transaction, native C4 health/marker/verified rollback proof. Must implement separate package-owned transaction. MIPSEL/testing and unsupported platforms remain diagnostics only.
- Hardware/default LAN: current combined C4 code needs Home read-only source evidence and client-vs-guest/WAN test on actual Keenetic Ported and OpenWrt firmware, host tool/NDM CLI schema, resource budget and stop/health/rollback after verified ARM64 artifact. Router own IP self denial is **not** proof that actual home client gets access, and cannot be bypassed to pass test.
- Source/CI: explicit approved higher version + verified candidate build SHA, root-owned helper trust, no production key yet; independent security QA, actual signer and trusted delivery route; no default WAN exposure. No GitHub latest or old assets modified. No stable general release or definitive 18:00 completion promise before these gates.

## 6. Reproduction and bounded estimate

Local fixtures: sh tests/entware-bridge-transaction.sh (real OpenSSL signatures/digests and private temp file/journal ops; mock ARM64 binaries/process/opkg/HTTP), python tests/test-c4-bootstrap-builder.py (synthetic Git source+ELF, real RSA temp key), sh tests/c4-bootstrap-launcher.sh (real signature/pins and key provision in temp; mocked platform/bridge only). No fixture is a deployable artifact. Earlier prior WIP hardware release ledger remains valid; exact stable asset bytes and package hash evidence already recorded.

Relative to local readiness: the one-time standalone bootstrap is narrow executable prototype, repeatable signed OTA engine and multi-generation journal are still significant coding/QA (several hours best-case for isolated fixture implementation, plus unbounded independent review/hardware availability). IPK/native and physical scope cannot honestly be guaranteed by 18:00. Prioritize a verified C4 feature candidate and explicit BLOCKED migration/OTA release gate; do not substitute a less safe updater just to meet deadline.
