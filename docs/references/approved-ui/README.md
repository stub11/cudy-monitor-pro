# Approved UI references

Two approved mockups define the final visual direction of the panel. They replace the earlier
single `8237.png` reference, which is not stored in this repository.

| File | What it defines |
|---|---|
| `monitor-pro-dashboard-1.3.0.png` | primary dashboard: sidebar, status bar, six metric tiles, traffic chart, system status, event feed, device list, resources, storage, quick actions |
| `monitor-pro-services-1.3.0.png` | service manager: search, categories, per-service status/PID/autostart/actions, bulk actions, quick actions panel |

`manifest.json` pins the SHA-256 and byte size of every file. `scripts/public_release_guard.py`
accepts binary files only from this directory, and only when they match the manifest exactly, so a
replacement or an accidental extra blob fails the public-content check.

All values inside the mockups are synthetic demo data. Do not add screenshots taken from a real
router: they contain addresses, MAC addresses and service names of a private network.

Acceptance still compares rendered pages with these files, but a mockup is a visual specification,
not a source of real telemetry.
