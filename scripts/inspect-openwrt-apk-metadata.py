#!/usr/bin/env python3
"""Read the actual OpenWrt SDK APK v3 ADB artifact before release.

This is metadata/script validation only, not native publisher signature or an
installation. The caller must pass the host apk from a checksum-pinned SDK.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

FILES = {
    "etc/init.d/cudy-monitor-pro": 0o755,
    "lib/apk/packages/cudy-monitor-pro.list": 0o644,
    "usr/bin/cudy-monitor-lan": 0o755,
    "usr/bin/cudy-monitor-pro": 0o755,
    "usr/share/cudy-monitor-pro/detect-lan.sh": 0o755,
    "usr/share/cudy-monitor-pro/update-native.sh": 0o755,
}
DIRS = {"", "etc", "etc/init.d", "lib", "lib/apk", "lib/apk/packages", "usr", "usr/bin", "usr/share", "usr/share/cudy-monitor-pro"}
SCRIPTS = {"post-install", "post-upgrade", "pre-deinstall"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique_object(items):
    result = {}
    for key, value in items:
        require(key not in result, "duplicate ADB JSON key")
        result[key] = value
    return result


def acl(value, mode):
    require(value == {"mode": mode, "user": "root", "group": "root"}, "unexpected ADB owner or permission")


def validate(data, version, arch):
    require(re.fullmatch(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)-r[1-9][0-9]*", version), "invalid expected package version")
    require(arch in {"aarch64_cortex-a53", "mipsel_24kc"}, "unsupported metadata inspection ABI")
    require(set(data) == {"info", "paths", "scripts"}, "unexpected ADB section")
    info = data["info"]
    require(set(info) == {"name", "version", "hashes", "description", "arch", "license", "origin", "maintainer", "url", "installed-size", "depends", "provides"}, "unexpected ADB package info field")
    require(info["name"] == "cudy-monitor-pro" and info["version"] == version and info["arch"] == arch, "package identity/version/architecture mismatch")
    require(info["depends"] == ["libc"] and info["provides"] == ["cudy-monitor-pro-any"], "unexpected package relationship")
    paths, dirs = {}, set()
    for rec in data["paths"]:
        require(set(rec) <= {"name", "acl", "files"}, "unexpected ADB directory attribute")
        name = rec.get("name", "")
        require(name in DIRS and name not in dirs, "unexpected/duplicate ADB path")
        dirs.add(name)
        acl(rec["acl"], 0o755)
        for entry in rec.get("files", []):
            require(set(entry) == {"name", "acl", "size", "mtime", "hash"}, "unexpected ADB file attribute")
            path = f"{name}/{entry['name']}" if name else entry["name"]
            require(path in FILES and path not in paths, "unexpected/duplicate ADB owned file")
            acl(entry["acl"], FILES[path])
            require(type(entry["size"]) is int and 0 < entry["size"] <= 16 * 1024 * 1024, "invalid ADB file size")
            require(re.fullmatch(r"[a-f0-9]{64}", entry["hash"]), "invalid ADB file SHA256")
            paths[path] = entry["hash"]
    require(set(paths) == set(FILES), "missing ADB owned paths")
    scripts = data["scripts"]
    require(set(scripts) == SCRIPTS, "unexpected native package scriptlets")
    digests = {}
    for name, body in scripts.items():
        require(isinstance(body, str) and body.startswith("#!/bin/sh\n") and 0 < len(body) <= 65536, "invalid ADB scriptlet")
        # Do not execute package scriptlets. The actual v1.2.30 artifact had
        # syntax errors and an always-nonempty IPKG_INSTROOT due doubled '$'.
        syntax = subprocess.run(["/bin/sh", "-n"], input=body, text=True, capture_output=True, timeout=5)
        require(syntax.returncode == 0, f"generated {name} has invalid shell syntax")
        require("$$IPKG_INSTROOT" not in body and "$$LAN_IP" not in body and "LAN_IP=$$(" not in body, f"generated {name} has incorrect Make escaping")
        require('[ -n "$IPKG_INSTROOT" ] && exit 0' in body, f"generated {name} missing offline-root guard")
        if name != "pre-deinstall":
            require('if [ ! -e /etc/cudy-monitor-pro/bind ]; then' in body and 'LAN_IP=$(/usr/bin/cudy-monitor-pro --home-lan-detect native' in body, f"generated {name} missing fresh-config Home selection")
            require('if grep -qx "127.0.0.1:8237"' not in body, "generated hook could rewrite existing loopback bind")
        digests[name] = hashlib.sha256(body.encode()).hexdigest()
    return {"metadata": "verified", "version": version, "architecture": arch, "owned_file_sha256": paths,
            "scriptlet_sha256": digests, "install_authorized": False}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--apk-tool", required=True, type=Path)
    p.add_argument("--artifact", required=True, type=Path)
    p.add_argument("--version", required=True)
    p.add_argument("--arch", required=True)
    a = p.parse_args()
    try:
        require(a.apk_tool.is_file() and a.artifact.is_file() and not a.artifact.is_symlink() and 0 < a.artifact.stat().st_size <= 16 * 1024 * 1024, "invalid APK tool/artifact")
        with tempfile.TemporaryDirectory(prefix="monitor-apk-meta-") as temp:
            root, keys = Path(temp) / "root", Path(temp) / "keys"
            root.mkdir(); keys.mkdir()
            result = subprocess.run([str(a.apk_tool.resolve()), "--network=no", "--logfile=no", "--root", str(root), "--keys-dir", str(keys), "adbdump", "--format", "json", str(a.artifact.resolve())], capture_output=True, text=True, timeout=15, check=False)
        require(result.returncode == 0 and 0 < len(result.stdout) <= 1024 * 1024, "SDK ADB metadata inspection failed")
        print(json.dumps(validate(json.loads(result.stdout, object_pairs_hook=unique_object), a.version, a.arch), sort_keys=True))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
        print(f"Native APK metadata refused: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
