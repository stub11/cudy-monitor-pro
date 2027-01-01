#!/usr/bin/env python3
"""Exercise the actual CLI against isolated source metadata fixtures."""
import shutil
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts/openwrt-qa-package-meta.py"

with TemporaryDirectory() as work:
    root = Path(work)
    (root / "scripts").mkdir()
    (root / "cudy-monitor").mkdir()
    (root / "packaging/openwrt").mkdir(parents=True)
    target = root / "scripts" / SCRIPT.name
    shutil.copyfile(SCRIPT, target)

    def verify(cargo: str, makefile: str, expected: str | None):
        (root / "cudy-monitor/Cargo.toml").write_text(cargo)
        (root / "packaging/openwrt/Makefile").write_text(makefile)
        p = subprocess.run([sys.executable, str(target)], capture_output=True, text=True)
        if expected is None:
            assert p.returncode != 0 and not p.stdout, p
        else:
            assert p.returncode == 0 and p.stdout == expected and not p.stderr, p

    cargo = '[package]\nname = "cudy-monitor-pro"\nversion = "2.3.4"\n'
    make = 'PKG_NAME:=cudy-monitor-pro\nPKG_VERSION:=2.3.4\nPKG_RELEASE:=2\n'
    verify(cargo, make, "version=2.3.4\nrelease=2\n")
    verify(cargo, make.replace("2.3.4", "1.2.27"), None)
    verify(cargo, make + "PKG_VERSION:=2.3.4\n", None)
    verify(cargo, make + "PKG_VERSION?=2.3.4\n", None)
    verify(cargo, make.replace("PKG_RELEASE:=2", "PKG_RELEASE:=0"), None)
    verify(cargo, make.replace("PKG_RELEASE:=2", "PKG_RELEASE:=$(VAR)"), None)
    verify(cargo, make.replace("PKG_NAME:=cudy-monitor-pro", "PKG_NAME:=other"), None)
    verify(cargo.replace("2.3.4", "2.3.4-beta"), make, None)
    verify(cargo.replace("version = ", "version = {workspace = true}\nother = "), make, None)

print("PASS: nine package metadata CLI cases")
