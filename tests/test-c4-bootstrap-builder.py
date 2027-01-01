#!/usr/bin/env python3
"""Offline fixture for signed C4 bootstrap. Generates/deletes a disposable key."""
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TOOL = ROOT / "scripts/prepare-c4-legacy-bootstrap.py"
TEMPLATE = ROOT / "cudy-monitor/scripts/legacy-entware-bridge.sh"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(args, ok=True):
    result = subprocess.run([str(x) for x in args], capture_output=True, timeout=30)
    assert (result.returncode == 0) == ok, (args[0], result.stderr.decode(errors="replace")[:200])
    return result.stdout.decode()


with tempfile.TemporaryDirectory() as work:
    p = Path(work)
    key, pub = p / "private-fixture-only.pem", p / "public.pem"
    run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", key])
    run(["openssl", "pkey", "-in", key, "-pubout", "-out", pub])
    repo = p / "repo"
    (repo / "cudy-monitor/scripts").mkdir(parents=True)
    (repo / "cudy-monitor/Cargo.toml").write_text('[package]\nname="fixture"\nversion="1.2.31"\n')
    for n in ("S99cudy-monitor", "update.sh", "detect-lan.sh"):
        (repo / "cudy-monitor/scripts" / n).write_text("#!/bin/sh\n# fixture only\n")
    updater = repo / "cudy-monitor/scripts/update.sh"
    updater.write_bytes((ROOT / "cudy-monitor/scripts/signed-standalone-ota.sh").read_bytes().replace(
        b"TRUST_KEY_SHA=unprovisioned\n", ("TRUST_KEY_SHA="+sha(pub)+"\n").encode()))
    run(["git", "init", "-q", repo])
    run(["git", "-C", repo, "add", "."])
    run(["git", "-C", repo, "-c", "user.name=Fixture", "-c", "user.email=" + "fixture" + "@" + "example.invalid", "commit", "-qm", "synthetic release fixture"])
    commit = run(["git", "-C", repo, "rev-parse", "HEAD"]).strip()
    binary = p / "fixture-arm64-not-executable"
    binary.write_bytes(b"\x7fELF\x02\x01\x01" + bytes(11) + b"\xb7\x00" + b"SYNTHETIC ONLY")
    prepare = [sys.executable, TOOL, "prepare", "--repo", repo, "--commit", commit, "--version", "1.2.31",
               "--binary", binary, "--binary-sha256", sha(binary), "--updater-sha256", sha(updater), "--public-key-sha256", sha(pub)]
    bundle = p / "bundle"
    run(prepare + ["--output", bundle])
    assert len((bundle / "manifest.txt").read_text().splitlines()) == 13
    # Reject same version / wrong source commit / wrong independently verified binary digest.
    for field, value in (("--version", "1.2.30"), ("--binary-sha256", "0" * 64), ("--commit", "abcd")):
        bad = prepare.copy()
        bad[bad.index(field) + 1] = value
        run(bad + ["--output", p / "refused"], False)
        assert not (p / "refused").exists()
    run(["openssl", "dgst", "-sha256", "-sign", key, "-out", bundle / "manifest.sig", bundle / "manifest.txt"])
    verify = [sys.executable, TOOL, "verify", "--bundle", bundle, "--public-key", pub,
              "--public-key-sha256", sha(pub), "--updater-sha256", sha(updater), "--bridge-template", TEMPLATE, "--bridge-template-sha256", sha(TEMPLATE)]
    final = p / "bootstrap"
    run(verify + ["--output", final])
    assert "TRUST_KEY_SHA=" + sha(pub) in (final / "bridge.sh").read_text()
    assert "TRUST_KEY_SHA=unprovisioned" not in (final / "bridge.sh").read_text()
    assert "BRIDGE_SHA=" + sha(final / "bridge.sh") in (final / "bootstrap.sh").read_text()
    assert "PUBLIC_KEY_SHA=" + sha(pub) in (final / "bootstrap.sh").read_text()
    assert not any("private" in x.name for x in final.rglob("*"))
    for line in (final / "bootstrap-checksums.txt").read_text().splitlines():
        digest, name = line.split("  ", 1)
        assert sha(final / name) == digest
    for field in ("--public-key-sha256", "--bridge-template-sha256", "--updater-sha256"):
        bad = verify.copy()
        bad[bad.index(field) + 1] = "0" * 64
        run(bad + ["--output", p / "refused"], False)
        assert not (p / "refused").exists()
    # Prepare and verify a separately signed successor feed from exact signed
    # bootstrap bytes. No production key or actual GitHub publication.
    feed_tool = ROOT / "scripts/prepare-c4-ota-feed.py"
    (repo / "cudy-monitor/Cargo.toml").write_text('[package]\nname="fixture"\nversion="1.2.32"\n')
    run(["git", "-C", repo, "add", "."])
    run(["git", "-C", repo, "-c", "user.name=Fixture", "-c", "user.email=" + "fixture" + "@" + "example.invalid", "commit", "-qm", "synthetic successor fixture"])
    next_commit = run(["git", "-C", repo, "rev-parse", "HEAD"]).strip()
    binary2 = p / "next-fixture-arm64"
    binary2.write_bytes(binary.read_bytes() + b" next")
    candidate = p / "successor"
    common = ["--previous", bundle, "--public-key", pub, "--public-key-sha256", sha(pub), "--updater-sha256", sha(updater)]
    next_prepare = [sys.executable, feed_tool, "prepare", *common, "--repo", repo, "--commit", next_commit, "--version", "1.2.32",
                    "--binary", binary2, "--binary-sha256", sha(binary2), "--output", candidate]
    run(next_prepare)
    assert len((candidate / "manifest.txt").read_text().splitlines()) == 14
    run(["openssl", "dgst", "-sha256", "-sign", key, "-out", candidate / "manifest.sig", candidate / "manifest.txt"])
    next_verify = [sys.executable, feed_tool, "verify", *common, "--candidate", candidate]
    out = run(next_verify)
    assert "monitor-pro-signed-v1.2.32" in out and "standalone/1.2.31/manifest.txt" in out
    # Bad independently trusted key or mismatched asset refuses even with otherwise valid files.
    wrong = next_verify.copy()
    wrong[wrong.index("--public-key-sha256") + 1] = "0"*64
    run(wrong, False)
    (candidate / "detect-lan.sh").write_bytes(b"#!/bin/sh\n# corrupt successor")
    run(next_verify, False)
    orig = (bundle / "manifest.sig").read_bytes()
    (bundle / "manifest.sig").write_bytes(b"not signed")
    run(verify + ["--output", p / "refused"], False)
    (bundle / "manifest.sig").write_bytes(orig)
    (bundle / "detect-lan.sh").write_bytes(b"#!/bin/sh\n# tampered")
    run(verify + ["--output", p / "refused"], False)
    assert not (p / "refused").exists()
print("PASS offline bootstrap builder: exact source version/commit + build digest, known legacy source hashes, RSA signed bundle, independent key/helper pins, checksum inventory + signed successor feed, bad key/template/signature/support rejected; no actual release key or router execution")
