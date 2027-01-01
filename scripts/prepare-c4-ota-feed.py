#!/usr/bin/env python3
"""Offline signed successor manifest tool; no signing, publication or downloads."""
import argparse
import importlib.util
import pathlib
import subprocess
import sys
import tempfile
import tomllib
sys.dont_write_bytecode = True

spec = importlib.util.spec_from_file_location("bootstrap", pathlib.Path(__file__).with_name("prepare-c4-legacy-bootstrap.py"))
bootstrap = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bootstrap)
FILES, need, read, sha = bootstrap.FILES, bootstrap.need, bootstrap.read, bootstrap.sha
HEX, VERSION = bootstrap.HEX, bootstrap.VERSION


def key_bytes(args):
    key = read(args.public_key, 16384)
    need(HEX.fullmatch(args.public_key_sha256) and sha(key) == args.public_key_sha256
         and key.startswith(b"-----BEGIN PUBLIC KEY-----\n"), "independently trusted public-key fingerprint mismatch")
    return key


def signed_bundle(path, key):
    need(set(p.name for p in path.iterdir()) == set(FILES) | {"manifest.txt", "manifest.sig"}, "unexpected signed bundle files")
    assets = {n: read(path / n) for n in FILES}
    manifest, signature = read(path / "manifest.txt", 4096), read(path / "manifest.sig", 16384)
    with tempfile.TemporaryDirectory() as work:
        root = pathlib.Path(work)
        for n, data in (("public.pem", key), ("manifest.txt", manifest), ("manifest.sig", signature)):
            (root / n).write_bytes(data)
        proc = subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(root / "public.pem"), "-signature",
                               str(root / "manifest.sig"), str(root / "manifest.txt")], capture_output=True, timeout=10)
        need(proc.returncode == 0, "manifest signature verification failed")
    lines = manifest.decode("ascii").splitlines()
    need(manifest.endswith(b"\n"), "noncanonical manifest")
    if len(lines) == 13 and lines[0] == "monitor-pro-bridge-c4-v2":
        old, vline, metadata, offset = "1.2.30", lines[1], lines[2:5], 5
    elif len(lines) == 14 and lines[0] == "monitor-pro-standalone-ota-v3" and lines[1].startswith("current="):
        old, vline, metadata, offset = lines[1][8:], lines[2], lines[3:6], 6
    else:
        raise ValueError("unrecognized signed release manifest")
    need(VERSION.fullmatch(old) and vline.startswith("version=") and VERSION.fullmatch(vline[8:])
         and tuple(map(int, vline[8:].split("."))) > tuple(map(int, old.split(".")))
         and metadata == ["arch=aarch64-3.10", "channel=stable", "layout=standalone"], "invalid signed release version/layout")
    for idx, n in enumerate(FILES):
        line = lines[offset + idx]
        digest = line.split(" ", 1)[0]
        need(HEX.fullmatch(digest) and line == f"{digest}  previous:{n}", "invalid signed source identity")
        if old == "1.2.30":
            need(digest == bootstrap.OLD_DIGESTS[idx], "unexpected historical source digest")
        need(lines[offset + 4 + idx] == f"{sha(assets[n])}  {n}", "signed target asset digest mismatch")
    need(bootstrap.arm64(assets[FILES[0]]), "candidate binary must be ARM64 little-endian ELF64")
    need(assets["update.sh"].count(("TRUST_KEY_SHA="+sha(key)+"\n").encode()) == 1
         and b"monitor-signed-inbox-v1" in assets["update.sh"], "signed predecessor updater root/protocol mismatch")
    return vline[8:], manifest, assets


def source_assets(args):
    cargo = tomllib.loads(bootstrap.git_bytes(args.repo, args.commit, "cudy-monitor/Cargo.toml").decode())
    need(cargo["package"]["version"] == args.version, "candidate Cargo version differs from release target")
    binary = read(args.binary)
    need(HEX.fullmatch(args.binary_sha256) and sha(binary) == args.binary_sha256, "candidate build ledger digest mismatch")
    assets = {FILES[0]: binary}
    assets.update({n: bootstrap.git_bytes(args.repo, args.commit, "cudy-monitor/scripts/" + n) for n in FILES[1:]})
    return assets


def canonical_next(old, new, old_assets, new_assets, updater_sha, public_sha):
    need(VERSION.fullmatch(old) and VERSION.fullmatch(new) and
         tuple(map(int, new.split("."))) > tuple(map(int, old.split("."))) > (1, 2, 30), "successor version must be newer")
    # Reuse bootstrap's exact reviewed updater/key/protocol and ARM64 checks.
    bootstrap.canonical(new, new_assets, updater_sha, public_sha)
    lines = ["monitor-pro-standalone-ota-v3", f"current={old}", f"version={new}",
             "arch=aarch64-3.10", "channel=stable", "layout=standalone"]
    lines.extend(f"{sha(old_assets[n])}  previous:{n}" for n in FILES)
    lines.extend(f"{sha(new_assets[n])}  {n}" for n in FILES)
    return ("\n".join(lines) + "\n").encode("ascii")


def prepare(args):
    old, _, old_assets = signed_bundle(args.previous, key_bytes(args))
    new_assets = source_assets(args)
    manifest = canonical_next(old, args.version, old_assets, new_assets, args.updater_sha256, args.public_key_sha256)
    args.output.mkdir(mode=0o700, parents=False, exist_ok=False)
    for n, data in (*new_assets.items(), ("manifest.txt", manifest)):
        (args.output / n).write_bytes(data)
    print("prepared unsigned successor manifest; offline signature required")
    print("candidate source commit", args.commit)
    print("manifest SHA256", sha(manifest))


def verify(args):
    key = key_bytes(args)
    old, _, old_assets = signed_bundle(args.previous, key)
    new, manifest, new_assets = signed_bundle(args.candidate, key)
    need(manifest == canonical_next(old, new, old_assets, new_assets, args.updater_sha256, args.public_key_sha256),
         "signed successor source identity mismatch")
    print("verified successor artifact ONLY (no release/publish)")
    print("previous", old, "target", new)
    print("manifest SHA256", sha(manifest))
    print("proposed signed feed branch monitor-signed-ota-v1 path standalone/" + old + "/manifest.txt")
    print("proposed non-latest immutable asset tag monitor-pro-signed-v" + new)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    for action in ("prepare", "verify"):
        p = sub.add_parser(action)
        p.add_argument("--previous", type=pathlib.Path, required=True)
        p.add_argument("--public-key", type=pathlib.Path, required=True)
        p.add_argument("--public-key-sha256", required=True)
        p.add_argument("--updater-sha256", required=True)
        if action == "prepare":
            p.add_argument("--repo", type=pathlib.Path, required=True)
            p.add_argument("--commit", required=True)
            p.add_argument("--version", required=True)
            p.add_argument("--binary", type=pathlib.Path, required=True)
            p.add_argument("--binary-sha256", required=True)
            p.add_argument("--output", type=pathlib.Path, required=True)
        else:
            p.add_argument("--candidate", type=pathlib.Path, required=True)
    args = parser.parse_args()
    try:
        {"prepare": prepare, "verify": verify}[args.action](args)
    except (OSError, ValueError, UnicodeError, KeyError, subprocess.SubprocessError) as exc:
        print("ERROR: offline signed feed artifact refused:", str(exc) if isinstance(exc, ValueError) else type(exc).__name__, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
