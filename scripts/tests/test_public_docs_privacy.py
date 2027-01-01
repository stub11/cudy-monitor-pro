#!/usr/bin/env python3
"""Regression tests for public Markdown privacy guard (no real secrets)."""
import pathlib
import json
import hashlib
import struct
import zlib
import shutil
import subprocess
import tempfile
import unittest

GUARD = pathlib.Path(__file__).resolve().parents[1] / "public_release_guard.py"


class PublicDocsPrivacyTests(unittest.TestCase):
    def check_case(self, files, expect_success):
        with tempfile.TemporaryDirectory(prefix="cudy-privacy-test-") as temp:
            root = pathlib.Path(temp)
            (root / "scripts").mkdir()
            shutil.copyfile(GUARD, root / "scripts" / "public_release_guard.py")
            shutil.copyfile(GUARD.with_name("public_privacy_rules.py"), root / "scripts" / "public_privacy_rules.py")
            for name, body in files.items():
                dest = root / name
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_bytes(body) if isinstance(body,bytes) else dest.write_text(body, encoding="utf-8")
            subprocess.run(["git", "init", "-q", str(root)], check=True,
                           stdout=subprocess.DEVNULL)
            subprocess.run(["git", "-C", str(root), "add", "."], check=True,
                           stdout=subprocess.DEVNULL)
            subprocess.run(["git", "-C", str(root), "-c", "user.name=Synthetic fixture", "-c", "user.email=fixture@local.invalid", "commit", "-qm", "fixture"], check=True, stdout=subprocess.DEVNULL)
            result = subprocess.run(["python3", str(root / "scripts" /
                                      "public_release_guard.py")],
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                    text=True, check=False)
            self.assertEqual(result.returncode == 0, expect_success,
                             f"Unexpected privacy result; stderr: {result.stderr[:250]}")
            # A privacy-check failure must never echo the matched guide contents.
            if not expect_success:
                self.assertNotIn("EXAMPLE_INTERNAL_TEXT", result.stderr)

    def test_rejects_telegram_guide(self):
        self.check_case({"docs/private-guide.md": "Telegram webhook EXAMPLE_INTERNAL_TEXT"}, False)

    def test_rejects_redis_guide(self):
        self.check_case({"bot/ops.md": "Upstash Redis setup EXAMPLE_INTERNAL_TEXT"}, False)

    def test_rejects_cyrillic_release_announcement(self):
        self.check_case({"docs/announcement.md": "автоматические анонсы релизов EXAMPLE_INTERNAL_TEXT"}, False)

    def test_allows_router_readme(self):
        self.check_case({"README.md": "Мониторинг RAM, CPU и WAN"}, True)

    def image_fixture(self, review, extra=b""):
        def chunk(kind,data):
            return struct.pack(">I",len(data))+kind+data+struct.pack(">I",zlib.crc32(kind+data)&0xffffffff)
        png=b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",1,1,8,2,0,0,0))+extra+chunk(b"IDAT",zlib.compress(b"\0\x00\x00\x00"))+chunk(b"IEND",b"")
        record={"name":"synthetic.png","bytes":len(png),"sha256":hashlib.sha256(png).hexdigest()}
        if review:record["privacy_review"]={"source":"synthetic_or_redacted","visual_reviewed":True}
        return {"docs/references/approved-ui/synthetic.png":png,"docs/references/approved-ui/manifest.json":json.dumps({"files":[record]})}

    def test_pinned_image_without_visual_review_is_refused(self):
        self.check_case(self.image_fixture(False),False)

    def test_explicit_synthetic_metadata_free_image_allowed(self):
        self.check_case(self.image_fixture(True),True)

    def test_png_with_text_metadata_refused_even_when_pinned(self):
        payload=b"Comment\0EXAMPLE_INTERNAL_TEXT";extra=struct.pack(">I",len(payload))+b"tEXt"+payload+struct.pack(">I",zlib.crc32(b"tEXt"+payload)&0xffffffff)
        self.check_case(self.image_fixture(True,extra),False)

    def test_does_not_block_runtime_code(self):
        self.check_case({"bot/api/webhook.js": "// Telegram webhook runtime source code"}, True)


if __name__ == "__main__":
    unittest.main()
