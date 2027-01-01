#!/usr/bin/env python3
"""Emit safe GitHub Actions outputs for the exact MIPSEL QA APK filename."""
import re
import sys
import tomllib
from pathlib import Path


def metadata(root: Path) -> tuple[str, str]:
    cargo = tomllib.loads((root / "cudy-monitor/Cargo.toml").read_text())
    package = cargo["package"]
    if package["name"] != "cudy-monitor-pro":
        raise ValueError("unexpected Cargo package name")
    version = package["version"]
    if not isinstance(version, str) or not re.fullmatch(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)", version):
        raise ValueError("expected numeric X.Y.Z Cargo version")
    makefile = (root / "packaging/openwrt/Makefile").read_text()

    def field(name: str) -> str:
        # Reject duplicates, alternate operators and variable expansion.
        assignments = re.findall(rf"(?m)^[ \t]*{name}[ \t]*[:?+]?=[^\n]*$", makefile)
        if len(assignments) != 1:
            raise ValueError(f"expected exactly one {name} assignment")
        prefix = f"{name}:="
        if not assignments[0].startswith(prefix):
            raise ValueError(f"expected literal {name}:= assignment")
        return assignments[0][len(prefix):]

    if field("PKG_NAME") != package["name"] or field("PKG_VERSION") != version:
        raise ValueError("Cargo and OpenWrt package metadata disagree")
    release = field("PKG_RELEASE")
    if not re.fullmatch(r"[1-9][0-9]*", release):
        raise ValueError("expected positive integer package release")
    return version, release


if __name__ == "__main__":
    try:
        version, release = metadata(Path(__file__).resolve().parents[1])
    except (OSError, KeyError, TypeError, ValueError) as error:
        print(f"Invalid package metadata: {error}", file=sys.stderr)
        sys.exit(1)
    print(f"version={version}\nrelease={release}")
