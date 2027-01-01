#!/usr/bin/env python3
"""Low-noise privacy guard for a public repository. Never prints matched secret values."""
from __future__ import annotations
import hashlib
import ipaddress
import json
from pathlib import Path
import re
import subprocess
import struct
import zlib
import sys
sys.dont_write_bytecode = True
from public_privacy_rules import findings as extra_privacy_findings, allowed_email, safe_author_email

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


def metadata_free_png(payload: bytes) -> bool:
    # Strictly bounded structural/CRC validation. Reject free-form metadata
    # chunks (including EXIF, text, ICC, unknown chunks). Visual OCR/manual
    # privacy review is still mandatory; hash and CRC do not inspect pixels.
    if not payload.startswith(PNG_MAGIC):
        return False
    offset=8
    allowed={b"IHDR",b"PLTE",b"IDAT",b"IEND",b"tRNS",b"gAMA",b"cHRM",b"sRGB",b"pHYs",b"sBIT",b"bKGD"}
    seen_header=False;seen_data=False
    while offset+12<=len(payload):
        length=struct.unpack_from(">I",payload,offset)[0];kind=payload[offset+4:offset+8]
        end=offset+12+length
        if end>len(payload) or kind not in allowed:
            return False
        data=payload[offset+8:offset+8+length]
        if zlib.crc32(kind+data)&0xffffffff != struct.unpack_from(">I",payload,offset+8+length)[0]:
            return False
        if not seen_header:
            if kind!=b"IHDR" or length!=13:return False
            width,height=struct.unpack_from(">II",data)
            if not (0<width<=4096 and 0<height<=4096):return False
            seen_header=True
        elif kind==b"IHDR":return False
        if kind==b"IDAT":seen_data=True
        if kind==b"IEND":return length==0 and seen_header and seen_data and end==len(payload)
        offset=end
    return False


def matches_manifest(relative: str, payload: bytes) -> bool:
    if not relative.startswith(IMAGE_DIR) or not relative.endswith(".png"):
        return False
    entry = approved_images().get(Path(relative).name)
    if not entry:
        return False
    if len(payload) > MAX_IMAGE_BYTES or not metadata_free_png(payload):
        return False
    review=entry.get("privacy_review", {})
    return (isinstance(review, dict) and review.get("source") == "synthetic_or_redacted"
        and review.get("visual_reviewed") is True
        and entry.get("bytes") == len(payload)
        and entry.get("sha256") == hashlib.sha256(payload).hexdigest())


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
    if path.is_symlink() or not path.is_file():
        bad.append((rel,"non-regular or missing candidate file"));continue
    try:
        if path.stat().st_size > size_limit:
            bad.append((rel,"oversized payload requires explicit safe review"));continue
        b=path.read_bytes()
    except OSError:
        bad.append((rel,"unreadable candidate payload"));continue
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
        line=content[content.rfind("\n",0,match.start())+1:content.find("\n",match.end()) if content.find("\n",match.end())!=-1 else len(content)]
        if not allowed_email(match.group(0),rel,line):
            bad.append((rel, "personal/contact email"))
            break
    for number,category in extra_privacy_findings(content,rel):
        bad.append((f"{rel}:{number}",category))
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
# Exact commit metadata is also part of a public Git object, even if not in
# release archives. Never print author/committer contact values.
try:
    meta=subprocess.check_output(["git","-C",str(ROOT),"show","-s","--format=%ae%x00%ce","HEAD"],text=True).strip().split("\0")
    if len(meta)!=2 or not all(safe_author_email(x) for x in meta):bad.append(("git HEAD metadata","author/committer contact identity requires review"))
except (OSError,subprocess.CalledProcessError):bad.append(("git HEAD metadata","cannot verify release author/committer metadata"))
if bad:
    for rel, kind in sorted(set(bad)):
        rel=emails.sub("[REDACTED_EMAIL]",rel)
        rel=ips.sub("[REDACTED_IP]",rel)
        rel=re.sub(r"-100\d{7,15}","[REDACTED_ROUTE]",rel)
        print(f"PUBLIC CONTENT CHECK FAILED: {rel}: {kind}", file=sys.stderr)
    sys.exit(1)
print(f"Public content guard OK: {len(paths)} repository files inspected")
