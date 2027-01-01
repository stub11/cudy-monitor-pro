#!/usr/bin/env python3
"""Offline C4 1.2.30 standalone bootstrap packer/verifier. Never signs or executes router assets."""
import argparse
import hashlib
import pathlib
import re
import stat
import subprocess
import sys
import tempfile
import tomllib

FILES = ("cudy-monitor-pro-aarch64", "S99cudy-monitor", "update.sh", "detect-lan.sh")
PREVIOUS = "1.2.30"
# Actual stable asset API SHA256 == downloaded bytes, verified in P1 runbook.
OLD_DIGESTS = (
    "405a6868545ead7d4c302c3f3fbb98e722e7818c2b49cd5ef34d2e135e03f9e2",
    "e45b66489f41c5ae587773450d1821580ea11e53eb93184b415996cdc19c8c4f",
    "3d18edfd8ca2a3234cae8d884a1c4a5d121b5309ab2d5ad8c8b450079acd726c",
    "7b4143cfbecb2e0ba189c85fc9fe4d8b6a9cd1dd2c8ac238a8fafb570e234a8b",
)
MAX_ASSET = 16 * 1024 * 1024
HEX = re.compile(r"[a-f0-9]{64}\Z")
VERSION = re.compile(r"(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\Z")


def need(ok, message):
    if not ok:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(path, limit=MAX_ASSET):
    st = path.lstat()
    need(stat.S_ISREG(st.st_mode) and 0 < st.st_size <= limit, "unsafe/missing/oversized input")
    data = path.read_bytes()
    need(len(data) == st.st_size and len(data) <= limit, "input changed while reading")
    return data


def version_ok(version):
    return bool(VERSION.fullmatch(version)) and tuple(map(int, version.split("."))) > (1, 2, 30)


def git_bytes(repo, commit, file):
    # Fixed paths, full commit SHA. No shell/evaluation or execution of source.
    need(re.fullmatch(r"[a-f0-9]{40}", commit) is not None, "exact full candidate commit required")
    result = subprocess.run(["git", "-C", str(repo), "show", f"{commit}:{file}"],
                            capture_output=True, check=True, timeout=20)
    need(0 < len(result.stdout) <= MAX_ASSET, "candidate source asset invalid")
    return result.stdout


def arm64(data):
    return len(data) >= 20 and data[:7] == b"\x7fELF\x02\x01\x01" and data[18:20] == b"\xb7\x00"


def canonical(version, assets, updater_sha, public_sha):
    need(version_ok(version), "candidate version must be newer than 1.2.30")
    need(arm64(assets[FILES[0]]), "candidate binary must be ARM64 little-endian ELF64")
    for name in FILES[1:]:
        need(assets[name].startswith(b"#!/bin/sh\n"), "support script header invalid")
    need(HEX.fullmatch(updater_sha) and sha(assets["update.sh"]) == updater_sha,
         "candidate updater differs from independently reviewed exact signed-inbox helper")
    need(HEX.fullmatch(public_sha) and assets["update.sh"].count(("TRUST_KEY_SHA="+public_sha+"\n").encode()) == 1
         and b"monitor-signed-inbox-v1" in assets["update.sh"], "candidate updater is not pinned to independently authenticated signer/protocol")
    lines = ["monitor-pro-bridge-c4-v2", f"version={version}", "arch=aarch64-3.10",
             "channel=stable", "layout=standalone"]
    lines.extend(f"{d}  previous:{n}" for d, n in zip(OLD_DIGESTS, FILES))
    lines.extend(f"{sha(assets[n])}  {n}" for n in FILES)
    return ("\n".join(lines) + "\n").encode("ascii")


def prepare(args):
    cargo = tomllib.loads(git_bytes(args.repo, args.commit, "cudy-monitor/Cargo.toml").decode())
    need(cargo["package"]["version"] == args.version, "candidate Cargo version differs from release target")
    binary = read(args.binary)
    need(HEX.fullmatch(args.binary_sha256) and sha(binary) == args.binary_sha256, "candidate build ledger digest mismatch")
    assets = {FILES[0]: binary}
    assets.update({n: git_bytes(args.repo, args.commit, "cudy-monitor/scripts/" + n) for n in FILES[1:]})
    manifest = canonical(args.version, assets, args.updater_sha256, args.public_key_sha256)
    args.output.mkdir(mode=0o700, parents=False, exist_ok=False)
    for name, data in (*assets.items(), ("manifest.txt", manifest)):
        (args.output / name).write_bytes(data)
    print("prepared unsigned exact manifest; offline maintainer signature required")
    print("candidate source commit", args.commit)
    print("manifest SHA256", sha(manifest))


def verify(args):
    assets = {n: read(args.bundle / n) for n in FILES}
    manifest, signature = read(args.bundle / "manifest.txt", 4096), read(args.bundle / "manifest.sig", 16384)
    lines = manifest.decode("ascii").splitlines()
    need(len(lines) == 13 and lines[1].startswith("version=") and manifest == canonical(lines[1][8:], assets, args.updater_sha256, args.public_key_sha256),
         "signed manifest does not match canonical old/new identities")
    need(set(p.name for p in args.bundle.iterdir()) == set(FILES) | {"manifest.txt", "manifest.sig"},
         "unexpected bundle files")
    pubkey = read(args.public_key, 16384)
    need(HEX.fullmatch(args.public_key_sha256) and sha(pubkey) == args.public_key_sha256,
         "independently trusted public-key fingerprint mismatch")
    need(pubkey.startswith(b"-----BEGIN PUBLIC KEY-----\n"), "expected public key, not private key")
    template = read(args.bridge_template, 512 * 1024)
    need(HEX.fullmatch(args.bridge_template_sha256) and sha(template) == args.bridge_template_sha256,
         "independently reviewed bridge template mismatch")
    anchor = b"TRUST_KEY_SHA=unprovisioned\n"
    need(template.count(anchor) == 1 and template.startswith(b"#!/bin/sh\n"), "bridge template contract mismatch")
    need(b"SYSTEM_ROOT=''\n" in template, "bridge template root not production default")
    # Verify exact in-memory bytes, never execute a binary or support script.
    with tempfile.TemporaryDirectory() as work:
        root = pathlib.Path(work)
        for n, data in (("public.pem", pubkey), ("manifest.txt", manifest), ("manifest.sig", signature)):
            (root / n).write_bytes(data)
        proc = subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(root / "public.pem"), "-signature",
                               str(root / "manifest.sig"), str(root / "manifest.txt")],
                              capture_output=True, timeout=10)
        need(proc.returncode == 0, "manifest signature verification failed")
    launcher = template.replace(anchor, ("TRUST_KEY_SHA=" + args.public_key_sha256 + "\n").encode())
    args.output.mkdir(mode=0o700, parents=False, exist_ok=False)
    outbundle = args.output / "bundle"
    outbundle.mkdir(mode=0o700)
    for name, data in (*assets.items(), ("manifest.txt", manifest), ("manifest.sig", signature)):
        (outbundle / name).write_bytes(data)
    (args.output / "bridge-release.pem").write_bytes(pubkey)
    (args.output / "bridge.sh").write_bytes(launcher)
    (args.output / "bridge.sh").chmod(0o700)
    bootstrap_template = read(pathlib.Path(__file__).resolve().parents[1] / "cudy-monitor/scripts/bootstrap-c4-standalone.sh", 512 * 1024)
    for pin, value in ((b"BRIDGE_SHA=unprovisioned\n", ("BRIDGE_SHA=" + sha(launcher) + "\n").encode()),
                       (b"PUBLIC_KEY_SHA=unprovisioned\n", ("PUBLIC_KEY_SHA=" + args.public_key_sha256 + "\n").encode())):
        need(bootstrap_template.count(pin) == 1, "bootstrap template contract invalid")
        bootstrap_template = bootstrap_template.replace(pin, value)
    (args.output / "bootstrap.sh").write_bytes(bootstrap_template)
    (args.output / "bootstrap.sh").chmod(0o700)
    checksums = []
    for path in sorted(args.output.rglob("*")):
        if path.is_file():
            checksums.append(f"{sha(read(path))}  {path.relative_to(args.output)}")
    (args.output / "bootstrap-checksums.txt").write_text("\n".join(checksums) + "\n", encoding="ascii")
    print("verified offline bootstrap artifact; NOT hardware/release approval")
    print("public key SHA256", sha(pubkey))
    print("bridge launcher SHA256", sha(launcher))
    print("bootstrap entrypoint SHA256", sha(bootstrap_template))
    print("checksums SHA256", sha(read(args.output / "bootstrap-checksums.txt")))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    p = sub.add_parser("prepare")
    p.add_argument("--repo", type=pathlib.Path, required=True)
    p.add_argument("--commit", required=True)
    p.add_argument("--version", required=True)
    p.add_argument("--binary", type=pathlib.Path, required=True)
    p.add_argument("--binary-sha256", required=True, help="independently verified build ledger digest")
    p.add_argument("--updater-sha256", required=True, help="independently reviewed exact updater digest")
    p.add_argument("--public-key-sha256", required=True, help="independently authenticated signing root fingerprint")
    p.add_argument("--output", type=pathlib.Path, required=True)
    v = sub.add_parser("verify")
    v.add_argument("--bundle", type=pathlib.Path, required=True)
    v.add_argument("--public-key", type=pathlib.Path, required=True)
    v.add_argument("--public-key-sha256", required=True, help="independently authenticated maintainer fingerprint")
    v.add_argument("--updater-sha256", required=True, help="independently reviewed exact updater digest")
    v.add_argument("--bridge-template", type=pathlib.Path, required=True)
    v.add_argument("--bridge-template-sha256", required=True, help="independently reviewed template digest")
    v.add_argument("--output", type=pathlib.Path, required=True)
    args = parser.parse_args()
    try:
        {"prepare": prepare, "verify": verify}[args.action](args)
    except (OSError, ValueError, UnicodeError, KeyError, subprocess.SubprocessError) as exc:
        # Never emit subprocess stdout/stderr, paths or private key content.
        print("ERROR: offline bootstrap refused:", str(exc) if isinstance(exc, ValueError) else type(exc).__name__, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
