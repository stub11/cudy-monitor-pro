# Monitor Pro 1.3.0 — unpublished candidate release gate

The candidate is not a public release or a router-ready one-command installer. The published stable releases and their existing installation metadata must remain untouched until the new trust chain is proven. The legacy public publisher intentionally hard-blocks all 1.3.0-or-newer versions in both testing and stable channels, even with reviewed notes or green CI. It may only be replaced by an independently reviewed validator of the signed artifacts and physical approval for the exact release tree.

## What the local code and fixtures demonstrate

- Exact direct Home LAN proof, optional authorization, one-use target-bound confirmations and protected DNS/network/SSH services. No anonymous guest, proxy or unknown route authorization. Current firmware-specific helper schema and real isolation still require hardware testing.
- Passive resource/device/journal evidence, with unknown, unavailable and stale values explicit. No active DNS/Internet reachability claim, no raw journal text in typed alert export.
- Standalone ARM64 Entware signed migration/upgrade/recovery and optional signed-feed acquisition prototypes with synthetic keys and isolated temporary roots, exact source identities and retained rollback. Remote feed is disabled by default and no live signed channel exists. The browser only accepts a verified signed updater protocol and the exact displayed version or signed current/previous rollback pair, and executes an immutable unlinked script snapshot. Initial legacy migration rollback remains trusted local-only. No real release key, signed production bundle or hardware update is implied.

## Blocking gates before a public release

1. Independently authenticated maintainer signing key and approved public key fingerprint; build and sign only the exact reviewed source commit and architecture artifacts. Verify signed initial migration, repeated upgrades, rollback and power-loss recovery. Never trust a new key solely because it arrived with the payload it signs.
2. Test the exact current Keenetic Ported and OpenWrt native source schemas and Home/Guest isolation on authorized hardware, including lower-resource architecture QA, valid and denied accesses, resource budget and recovery without changing unrelated network settings. An x86 fixture or ARM64 ELF inspection is not hardware evidence.
3. Signed package-owned Entware IPK and native OpenWrt APK install/upgrade/rollback with package-manager ownership, exact running/disk version and support-file consistency. Those adapters are not completed in this candidate; their browser update path remains blocked. Never advertise standalone migration as a package-owned upgrade.
4. Complete and review requested package lifecycle where supported. Current package inventory is read-only and `package_actions_enabled=false`; do not advertise reinstall, removal or update of arbitrary installed packages. Existing supported service lifecycle is separate, confirmed and restricted.
5. Public privacy review of exact final tree, source ancestry, binary/package contents and rendered artifacts; no raw user identifiers, credentials, private histories or unreviewed images. Use safe service commit metadata and a single reviewed-tree commit on verified public base; do not publish intermediate work history.
6. Explicit release approval after all preceding gates pass. Until then, keep stable public latest, existing packages, signing keys and real router configuration untouched. No release notes or testing tag can override the code gate.


## Offline fresh bundle verification (independent preparation gate)

An isolated verifier is available for the fresh standalone bundle only. It never signs, downloads, uploads, executes the candidate or grants install/release approval. An unsigned `prepare` result is not sufficient. Run verification on a trusted Linux operator environment after independent offline maintainer signing and again on the exact downloaded bytes before any distribution (not on a router):

```sh
python3 scripts/prepare-signed-fresh-standalone.py verify \
  --repo <REVIEWED_SOURCE_REPO> --commit <FULL_REVIEWED_COMMIT> \
  --expected-tree <REVIEWED_TREE> --arm64-sha256 <INDEPENDENT_ARM64_BUILD_DIGEST> \
  --mipsel-sha256 <INDEPENDENT_MIPSEL_BUILD_DIGEST> \
  --public-key <AUTHENTICATED_PUBLIC_PEM> --public-key-sha256 <OUT_OF_BAND_KEY_PIN> \
  --launcher-sha256 <OUT_OF_BAND_LAUNCHER_PIN> --bundle-root <SIGNED_DOWNLOAD_DIR>
```

All pins and exact source identity must come from an independently trusted build/review ledger, not the package being inspected. The verifier requires exact directory membership, safe bounded regular files, architecture and prior build digests, the pinned key, key size (RSA >=2048), byte-for-byte reviewed init/helper/updater/launcher, the canonical fresh v2 manifest, and a valid detached signature over those exact bytes. It refuses extras, symlinks, unsigned bundles, tampered binaries, substituted keys, changed source trees and even valid signatures over unreviewed content. It checks the captured file snapshot only; after transfer, recheck independently authenticated digests before use. `install_authorized=false; release_authorized=false` is invariant even on successful verification. No existing public publisher gate is modified.

This does not validate production signing, independent reviewer authority, native IPK/APK package ownership and SDK provenance, actual router hardware, interruption/recovery or the final publication decision. The separate physical approval and privacy gates above remain mandatory. Temporary test keys and synthetic ELF headers exercise the verifier only; they are not distributable artifacts.
