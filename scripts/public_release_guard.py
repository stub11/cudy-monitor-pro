#!/usr/bin/env python3
"""Low-noise privacy guard for a public repository. Never prints matched secret values."""
from __future__ import annotations
import hashlib
import ipaddress
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
tracked = subprocess.check_output(["git", "-C", str(ROOT), "ls-files", "--cached", "--others", "--exclude-standard", "-z"])
paths = [ROOT / part.decode("utf-8", "replace") for part in tracked.split(b"\0") if part]
bad = []
# Approved UI mockups are the only binary files allowed in the repository. They
# must match docs/references/approved-ui/manifest.json byte for byte, so an
# accidental replacement or an extra blob fails this check.
IMAGE_DIR = "docs/references/approved-ui/"
IMAGE_MANIFEST = ROOT / IMAGE_DIR / "manifest.json"
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
MAX_IMAGE_BYTES = 6_000_000


def approved_images() -> dict:
    try:
        data = json.loads(IMAGE_MANIFEST.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    return {
        item.get("name"): item
        for item in data.get("files", [])
        if isinstance(item, dict) and item.get("name")
    }


def matches_manifest(relative: str, payload: bytes) -> bool:
    if not relative.startswith(IMAGE_DIR) or not relative.endswith(".png"):
        return False
    entry = approved_images().get(Path(relative).name)
    if not entry:
        return False
    if payload[:8] != PNG_MAGIC or len(payload) > MAX_IMAGE_BYTES:
        return False
    return entry.get("bytes") == len(payload) and \
        entry.get("sha256") == hashlib.sha256(payload).hexdigest()


secrets = [
    ("GitHub token", re.compile(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{25,}\b|github_pat_[A-Za-z0-9_]{25,}")),
    ("API token", re.compile(r"\bsk-(?:proj-)?[A-Za-z0-9_-]{24,}\b")),
    ("Private key", re.compile(r"-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----")),
    ("AWS key", re.compile(r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b")),
]
emails = re.compile(r"(?<![\w])[\w.+%-]+@[\w.-]+\.[A-Za-z]{2,}")
ips = re.compile(r"(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])")
allowed_ips = {"127.0.0.1", "192.168.1.1", "10.0.0.1", "0.0.0.0"}
# RFC 5737 reserves these documentation-only IPv4 ranges for public examples.
documentation_ips = tuple(ipaddress.ip_network(block) for block in (
    "192.0.2.0/24", "198.51.100.0/24", "203.0.113.0/24"
))
for path in paths:
    rel = path.relative_to(ROOT).as_posix()
    if path.suffix.lower() in {".pem", ".p12", ".pfx", ".key", ".ppk", ".env", ".bak", ".log"}:
        bad.append((rel, "sensitive file extension"))
        continue
    # Approved mockups are larger than ordinary text files but stay bounded.
    size_limit = MAX_IMAGE_BYTES if rel.startswith(IMAGE_DIR) else 2_000_000
    if not path.is_file() or path.stat().st_size > size_limit:
        continue
    b = path.read_bytes()
    if b"\0" in b[:2048]:
        if matches_manifest(rel, b):
            continue
        bad.append((rel, "binary file in tracked content"))
        continue
    try:
        content = b.decode("utf-8-sig")
    except UnicodeDecodeError:
        bad.append((rel, "non-UTF8 content"))
        continue
    # Telegram/Cudyapp operations belong to private documentation only.
    # Limit this rule to Markdown: do not break the public bot's runtime,
    # release publisher, or CI tests that still rely on public source code.
    if path.suffix.lower() == ".md":
        private_ops = re.compile(
            r"telegram|cudyapp|upstash|redis|webhook|"
            r"телеграм|телеграм-бот|анонс(?:ы|ов)?\s+релизов",
            re.I,
        )
        if private_ops.search(content):
            bad.append((rel, "Telegram operational documentation must remain private"))
    for name, regex in secrets:
        if regex.search(content):
            bad.append((rel, name))
    for match in emails.finditer(content):
        if not match.group(0).lower().endswith("@users.noreply.github.com"):
            bad.append((rel, "personal/contact email"))
            break
    for match in ips.finditer(content):
        raw = match.group(0)
        try:
            ip = ipaddress.ip_address(raw)
        except ValueError:
            continue
        if ip.is_private and raw not in allowed_ips and not any(ip in block for block in documentation_ips):
            bad.append((rel, "non-example private IPv4"))
            break
    if re.search(r"\b(?:imei|serial.?number|router.?password)\s*[:=]\s*[A-Za-z0-9]{12,}", content, re.I):
        bad.append((rel, "possible unique device credential"))
if bad:
    for rel, kind in sorted(set(bad)):
        print(f"PUBLIC CONTENT CHECK FAILED: {rel}: {kind}", file=sys.stderr)
    sys.exit(1)
print(f"Public content guard OK: {len(paths)} repository files inspected")
