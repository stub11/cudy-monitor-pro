# Browser updates and optional authorization (v1.2.8)

> Historical published 1.2.x policy. The unpublished 1.3.0 candidate uses [verified Home LAN](C4-LOCAL-TRUST-ADDENDUM.md) and [exact signed standalone update](SIGNED-UPDATE-TARGET.md); legacy native browser OTA is blocked until an equivalent signed package adapter exists. Do not use older update commands to install the candidate.

## User-facing behavior (P0 hardened policy)
- Authorization is off by default; anonymous trusted LAN users may only read telemetry. All web mutations are denied without an authenticated key. HTTP is not encrypted; never expose TCP 8237 to the internet or guest networks.
- First enable in the administrator's local router shell: Entware `/opt/bin/cudy-monitor-pro --enable-auth`; native OpenWrt `CUDY_MONITOR_NATIVE_APK=1 /usr/bin/cudy-monitor-pro --enable-auth`. Save the generated 256-bit access key securely and reload the panel. Anonymous web enable is deliberately denied.
- Access keys are root-readable `0600` files, with a persistent sibling `access-token.enabled` marker. Existing valid keys migrate at startup. A missing, empty, unreadable or malformed enabled key locks data and management; health and the static shell remain available for diagnosis.
- If a key is lost, the local administrator may rename **only** the damaged or old `access-token` file to a private backup, preserving the `.enabled` marker, then run `--enable-auth` above to provision a new key. Never delete both files as routine recovery. The panel remains locked between the two steps.
- Authenticated first-party users can explicitly disable authorization in Settings; this returns the panel to read-only LAN access. Browser keys stay in sessionStorage.
- Service and web update controls additionally require explicit local administrator opt-in. Write `1` to `service-actions` or `update-actions` in `/opt/etc/cudy-monitor/` (Entware) or `/etc/cudy-monitor-pro/` (native); restart only the monitor if its init script caches the service flag. Native service management is intentionally disabled by its init wrapper pending physical QA. Module-specific environment flags can override local files. Missing or invalid permissions deny.
- No modification of DNS, Wi-Fi, routing, firewall or other packages is required for authorization.

## In-browser update
- Native OpenWrt 25.12 ARM64 build has an installed fixed-path updater at `/usr/share/cudy-monitor-pro/update-native.sh`.
- The built-in update checker reads only the pinned GitHub repository's releases; installer selects the newest versioned `cudy-monitor-openwrt-vX.Y.Z` release.
- Before installation, it downloads the currently installed and target APK, validating both against **SHA-256 digests supplied by GitHub's release API**.
- It uses `apk add --allow-untrusted` only for the verified local Cudy Monitor Pro package. It never issues a general `apk upgrade`.
- The former APK is retained in `/tmp` while upgrading. On an installation or health-check error the updater **attempts** rollback; recovery is not guaranteed if storage/power fails. Update runs detached from the UI; logs at `/tmp/cudy-monitor-update.log`.
- The dashboard POST endpoint requires `X-Monitor-Action: apply` and matching Origin/Host, as well as the valid access key and explicit web-update opt-in. The web UI asks for an explicit user confirmation.
- For a router lacking `jsonfilter`, the update check fails with a clear explanation; the standard SSH one-command installer remains usable.
- The updater uses `curl` first (matching Netis N6 v2 tester's network behavior) and falls back to `wget`.

## Testing
- Rust backend auth tests: local key creation/marker, permission mode 0600, denial of anonymous mutation, invalid and missing key lock, authenticated removal, and bad/duplicate-origin checks.
- Native OpenWrt script source/syntax checks. Actual firmware-package update and rollback require a physical OpenWrt router.
- No remote router modifications were performed as part of this implementation.
