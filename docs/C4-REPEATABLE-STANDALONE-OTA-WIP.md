# C4 repeatable standalone signed OTA — local transaction prototype

> Integration status: The repeatable standalone prototype is integrated into the unpublished 1.3.0 local candidate. See C4-SIGNED-FEED-OTA-WIP.md for the separately gated remote feed successor; it is disabled by default and has no live publication.

Base 1ebd17d1760b18b26ce14a25a4769201cfe6923d, reviewed C4 runtime c60b42a/5ed7ae3. **Not a release**; no production signer, higher version, physical router, or publication. Keep historical GitHub latest 1.2.30 unchanged.

The actual initial standalone bridge stages a root-owned 0600 update.protocol with exact monitor-signed-inbox-v1 newline only after signed update.sh returns this protocol. Marker backed up and removed/restored on initial rollback; later bootstrap rollback refuses skipping repeat generations. Bootstrap creates private signed-ota state; independent trust root stays pinned. Builder requires exact independently reviewed candidate updater SHA, authenticated public-key fingerprint and exact candidate Git commit/version/build digest; sign exact source+target manifest offline. Temporary gate is superseded by this repeatable prototype, not an ordinary final updater until all release gates pass.

Repeat updater is signed-standalone-ota.sh (must be installed as signed update.sh). It has fixed paths, no self-path reliance, never accepts a caller URL or key:

- --protocol: exact one line monitor-signed-inbox-v1, no other I/O.
- --check: verifies trusted installed lineage and exact installed assets, locally staged root-owned signed inbox, source version/hash identity and higher target, returns numeric target current. No mutation/network.
- --apply EXACT_TARGET_VERSION: requires confirmed exact version, verifies manifest SHA between preflight and staged copy, exact target once again under lock. Real signed source and target assets, package-owner/ABI/mount/space checks, disk/live/health/auth, unchanged C4 config. Candidate protocol must match. Config change after activation leaves private recovery journal and stops only identified monitor instead of blindly overwriting changed owner auth/config.
- --rollback: explicit previous signed generation only (initial transition rollback uses independently verified bootstrap), exact retained source backup, config unchanged, signed lineage, process + actual health. No arbitrary downgrade or forced package replacement.
- --recover: verifies stale lock unique generation+dead PID, signed current/previous/backup, handles coherent activating/rolling-back, committed and rolled-back final state with/without pending pointer. Incomplete staging/unknown partial state refuses with retained journal. No unsafe stale-lock deletion.
- Uses root-owned 0700 state /opt/share/cudy-monitor/signed-ota; private gen directories, current/pending pointers, common update lock. Prior verified generation retained during all stages, no silent journal deletion; initial release does not implement bounded archive/purge. Disk budget refuses insufficient space before mutation. Existing auth key/marker and local LAN verification not weakened; valid C4 token requires marker. Actual power-loss persistence on hardware still unverified.

Canonical 14-line signed subsequent manifest:

    monitor-pro-standalone-ota-v3
    current=<verified installed C4 version>
    version=<higher exact target>
    arch=aarch64-3.10
    channel=stable
    layout=standalone
    <sha>  previous:cudy-monitor-pro-aarch64
    <sha>  previous:S99cudy-monitor
    <sha>  previous:update.sh
    <sha>  previous:detect-lan.sh
    <sha>  cudy-monitor-pro-aarch64
    <sha>  S99cudy-monitor
    <sha>  update.sh
    <sha>  detect-lan.sh

Signed source digest must match trusted previous release manifest bytes AND installed actual bytes. v2 initial trusted bootstrap retained as first lineage. No new trusted key accepted from candidate. Exact installed version (including response from live executable) verified. Candidate metadata checked before executable starts. Same version/replay, wrong signed target, corrupt digest/signature and insufficient disk refuse without stop. Remote GitHub feed remains a separate gated acquisition increment; locally staged signed inbox is compatible with actual in-app executor (read/check, explicit confirmed version apply, rollback backend needed), not automatic remote publication.

Verification: existing 38 legacy bridge entrypoint cases PASS (real OpenSSL/temp file hashes, mock firmware/opkg/HTTP/PID); updated bootstrap builder PASS; one-time bootstrap launcher fixture PASS; repeatable suite 18 assertions PASS (initial 1.2.30→1.2.31, then .32→.33, rollback .33→.32, failed target restores prior, reapply, interrupted activation recovery, final stale-lock cleanup, tampered signatures, wrong target, disk/config/marker drift, unsafe config leaves verified service stopped+retained journal). Actual /bin/sh -s -- immutable script bytes used in repeated suite. Synthetic ARM64 binaries never real executable firmware; no network or production key in tests.

Outstanding before release: signed remote feed acquisition and signer distribution, exact reviewed source/target higher version build, current C4 runtime integration (capability marker, exact-version nonce, immutable updater execution and explicit rollback UI), hardware tests/spare router, power interruption handling before pending pointer setup or partial config, retention cleanup, IPK/Native signed package adapters. No claim universal or 18:00 release-ready.
