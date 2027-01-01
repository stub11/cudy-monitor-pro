# Monitor Pro (Cudy Monitor Pro) — English overview

[Russian README](../README.md) · [Published releases](https://github.com/stub11/cudy-monitor-pro/releases) · [Issues](https://github.com/stub11/cudy-monitor-pro/issues/new/choose)

Monitor Pro is a lightweight, local Rust dashboard for router resources, services, network statistics and troubleshooting. No required cloud account, external UI dependencies or mandatory telemetry.

**Published line: 1.2.30.** The 1.3.0 source tree is an unpublished local release candidate, not an available stable or testing release. Use the documentation of the specific published release for installation and upgrades; do not install the candidate using legacy commands. Software is provided AS IS. Back up configuration and verify recovery first.

## What the candidate implements

- Eight responsive pages, Liquid Soft UI and Aurora Dark, evidence-based platform identity, available CPU/Wi-Fi temperature sensors, process search/sorting and bounded in-memory history.
- Own CPU utilization, process RSS and running executable size; unavailable package/data/log sizes are not reported as zero.
- Platform service discovery, confirmed limited lifecycle actions, per-action confirmation and an exact list of affected service IDs for bulk actions; protected services remain restricted. Package inventory API is read-only, with no arbitrary package management.
- Passive DHCP/ARP/interface observations and topology, reported names where available, private details only under verified access. These observations do not prove physical connectivity, activity or device model.
- Typed resource warnings and passive repeated system-log errors with source and freshness. A route or absence of errors does not prove DNS/Internet reachability. Active network probes are not implemented.
- Direct positively verified Home LAN is the only keyless trust zone, optional authorization and exact one-use confirmations. Do not expose the HTTP panel to the Internet, guest networks or public tunnels. Physical isolation remains to be tested.
- Locally tested signed update/rollback protocol only for standalone Entware installations, with exact version or prior-generation pair and actual running-version verification. Production signing, real migration/recovery and signed native/package-managed APK/IPK update paths remain incomplete.

## Compatibility and status

Earlier published ARM64 versions were tested on Cudy WBR3000UAX with Keenetic Ported and Netis N6 v2 with native OpenWrt. The candidate has been built locally as static ARM64 and MIPSEL executables and unsigned native APKs using the OpenWrt SDK. Limited MIPSEL CLI emulation and synthetic signatures do not establish support for hardware or provide released signed packages. No new hardware compatibility is claimed.

See the [Russian candidate notes, gaps and release gates](RELEASE-CANDIDATE-1.3.0-RU.md), [signed update/rollback constraints](SIGNED-UPDATE-TARGET.md) and [blocking release gates](C4-RELEASE-BLOCKERS.md). No public deployment until the exact signed artifacts, physical hardware tests, recovery and release approval have been verified.

Never publish unredacted IP/MAC addresses, SSIDs, device names, backups, credentials, or logs. Review any local log export before sharing. [Privacy](PRIVACY.ru.md) · [Security](../SECURITY.md).

MIT-licensed independent project; not affiliated with hardware or firmware vendors.
