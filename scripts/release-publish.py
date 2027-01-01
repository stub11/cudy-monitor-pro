#!/usr/bin/env python3
"""Controlled GitHub release publisher for Cudy Monitor Pro.

Safety rules enforced here, not in prose:
- only ``refs/heads/main`` and only the current ``main`` head commit;
- only when every required workflow run for that exact SHA succeeded and no
  check on the commit is failing or still running;
- version comes from ``cudy-monitor/Cargo.toml``;
- this legacy publisher hard-blocks 1.3.0+ until an independently reviewed
  signed-artifact and physical approval validator replaces the gate;
- release notes must exist in the reviewed ``RELEASE_NOTES_RU`` dictionary;
- an existing tag or release is never overwritten or edited;
- assets are taken from the successful runs of that same SHA and validated by
  name, size, format and SHA-256;
- ``SHA-256`` of every uploaded file goes to ``release-digests.txt``.

Usage:
    python3 scripts/release-publish.py plan --channel testing
    python3 scripts/release-publish.py publish --channel testing --assets-dir dist

``plan`` prints a JSON plan (and writes GitHub Actions outputs when
``GITHUB_OUTPUT`` is set); ``publish`` downloads nothing and only uses files
already placed under ``--assets-dir``. ``--dry-run`` validates everything and
creates nothing.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from telegram_release_publisher import RELEASE_NOTES_RU  # noqa: E402  (reviewed notes)

VERSION_RE = re.compile(r"^\d+\.\d+\.\d+$")
SHA_RE = re.compile(r"^[a-f0-9]{40}$")
CHANNELS = ("testing", "stable")
TIMEOUT = 30

# Each entry: workflow file -> artifacts that must exist in its successful run.
REQUIRED_BUILDS = {
    "cudy-monitor-arm64.yml": {
        "required": True,
        "artifacts": ("cudy-monitor-entware-ipk", "cudy-monitor-pro-aarch64-musl"),
    },
    "openwrt-25.12-apk.yml": {
        "required": True,
        "artifacts": ("cudy-monitor-openwrt-25.12.6-mediatek-filogic-apk-v3",),
    },
    "openwrt-mipsel-mt7621-qa.yml": {
        "required": False,
        "artifact_prefix": "cudy-openwrt-mipsel-",
    },
}
PASSING_CONCLUSIONS = {"success", "neutral", "skipped"}
AARCH64_MACHINE = 183  # EM_AARCH64 in the ELF header
MIN_ASSET_BYTES = 1000


class ReleaseError(RuntimeError):
    """A safety gate refused the release."""


class GitHub:
    """Minimal GitHub REST client; every call is a single explicit request."""

    def __init__(self, repo: str, token: str, opener=urllib.request.urlopen):
        if "/" not in repo:
            raise ReleaseError("repository must look like owner/name")
        self.repo = repo
        self.token = token
        self.opener = opener

    def _headers(self, extra=None):
        headers = {
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "Cudy-Monitor-Release-Publish",
        }
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        if extra:
            headers.update(extra)
        return headers

    def api(self, method: str, path: str, payload=None):
        """Return ``(status, data)``; 404 is a normal answer, not an error."""
        url = path if path.startswith("https://") else \
            f"https://api.github.com/repos/{self.repo}/{path.lstrip('/')}"
        data = None
        headers = self._headers()
        if payload is not None:
            data = json.dumps(payload).encode("utf-8")
            headers["Content-Type"] = "application/json"
        request = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with self.opener(request, timeout=TIMEOUT) as response:
                body = response.read(4 * 1024 * 1024)
                return response.status, (json.loads(body) if body else None)
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return 404, None
            if error.code in (401, 403):
                raise ReleaseError(
                    f"GitHub refused the request (HTTP {error.code}); check token permissions"
                ) from None
            raise ReleaseError(f"GitHub request failed (HTTP {error.code})") from None
        except (urllib.error.URLError, TimeoutError, ValueError):
            raise ReleaseError("GitHub connection failed; nothing was published") from None

    def upload_asset(self, upload_url: str, name: str, data: bytes, content_type: str):
        url = upload_url.replace("{?name,label}", "") + "?" + urllib.parse.urlencode({"name": name})
        request = urllib.request.Request(
            url, data=data, method="POST",
            headers=self._headers({"Content-Type": content_type, "Content-Length": str(len(data))}),
        )
        try:
            with self.opener(request, timeout=120) as response:
                body = response.read(1024 * 1024)
                return response.status, (json.loads(body) if body else None)
        except urllib.error.HTTPError as error:
            raise ReleaseError(f"Asset upload rejected (HTTP {error.code})") from None
        except (urllib.error.URLError, TimeoutError):
            raise ReleaseError("Asset upload connection failed") from None


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def load_version(root: Path = ROOT) -> str:
    text = (root / "cudy-monitor/Cargo.toml").read_text(encoding="utf-8")
    match = re.search(r'^version\s*=\s*"([^"]+)"$', text, re.MULTILINE)
    if not match:
        raise ReleaseError("Cargo.toml has no package version")
    version = match.group(1).strip()
    if not VERSION_RE.fullmatch(version):
        raise ReleaseError(f"unexpected package version: {version}")
    return version


def require_legacy_publishable(version: str) -> None:
    """The current publisher emits unsigned legacy artifacts only.

    No flag, channel, reviewed notes or dry-run can unlock the new protocol.
    Remove/replace this gate only with independently verified signed-artifact
    and physical approval validation for the exact release tree.
    """
    if not isinstance(version, str) or len(version)>64 or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ReleaseError("invalid release version")
    if tuple(int(part) for part in version.split(".")) >= (1, 3, 0):
        raise ReleaseError("1.3.0+ release blocked: signed artifact and physical platform approval validator required; local candidate only")


def require_plan_matches_source(plan: dict, root: Path = ROOT) -> None:
    version = load_version(root)
    require_legacy_publishable(version)
    if plan.get("version") != version:
        raise ReleaseError("release plan version differs from reviewed source")


def reviewed_notes(version: str) -> list[str]:
    points = RELEASE_NOTES_RU.get(version)
    if not points or not all(isinstance(item, str) and item.strip() for item in points):
        raise ReleaseError(
            f"no reviewed release notes for {version}; add them to RELEASE_NOTES_RU first"
        )
    return [item.strip() for item in points]


def tags_for(version: str) -> dict[str, str]:
    return {
        "entware": f"cudy-monitor-v{version}",
        "openwrt": f"cudy-monitor-openwrt-v{version}",
    }


def render_body(version: str, channel: str, points: list[str]) -> str:
    lines = [f"Что нового в {version}:", ""]
    lines.extend(f"• {item}" for item in points)
    lines.append("")
    if channel == "testing":
        lines.append("Канал: testing (pre-release). Тестовая сборка: не устанавливайте её на основной роутер.")
    else:
        lines.append("Канал: stable. Проверка перед стабильным релизом — docs/OPENWRT-OTA-CHANNELS-RU.md.")
    lines.append("SHA-256 каждого файла: release-digests.txt.")
    lines.append("Установка и обновление: https://github.com/stub11/cudy-monitor-pro#readme")
    return "\n".join(lines) + "\n"


def digest_text(files: dict[str, bytes]) -> str:
    return "".join(f"{sha256_bytes(files[name])}  {name}\n" for name in sorted(files))


def _select_run(runs: list[dict], workflow_file: str) -> dict | None:
    path = f".github/workflows/{workflow_file}"
    matching = [run for run in runs if run.get("path") == path]
    if not matching:
        return None
    matching.sort(key=lambda run: (run.get("run_number") or 0, run.get("id") or 0))
    return matching[-1]


def _artifact_names(gh: GitHub, run_id: int) -> list[str]:
    status, data = gh.api("GET", f"actions/runs/{run_id}/artifacts?per_page=100")
    if status != 200 or not isinstance(data, dict):
        raise ReleaseError(f"cannot list artifacts of run {run_id}")
    return [item.get("name", "") for item in data.get("artifacts", [])
            if item.get("name") and not item.get("expired")]


def check_commit_checks(gh: GitHub, sha: str, ignore_run_id: str = "") -> int:
    """Every check on the commit must be finished and none may have failed.

    The publishing run itself is still in progress on the same commit, so its
    own check is excluded instead of blocking the gate forever.
    """
    status, data = gh.api("GET", f"commits/{sha}/check-runs?per_page=100")
    if status != 200 or not isinstance(data, dict):
        raise ReleaseError("cannot read check runs for the release commit")
    runs = data.get("check_runs", [])
    if not runs:
        raise ReleaseError("no checks found for the release commit; CI must run first")
    own = f"/actions/runs/{ignore_run_id}" if ignore_run_id else ""
    counted = 0
    for run in runs:
        if own and own in (run.get("details_url") or ""):
            continue
        counted += 1
        if run.get("status") != "completed":
            raise ReleaseError(f"CI is still running: {run.get('name')}")
        conclusion = (run.get("conclusion") or "").lower()
        if conclusion not in PASSING_CONCLUSIONS:
            raise ReleaseError(f"CI check failed: {run.get('name')} ({conclusion})")
    if not counted:
        raise ReleaseError("no external checks found for the release commit")
    return counted


def plan_release(gh: GitHub, *, sha: str, ref: str, channel: str, root: Path = ROOT) -> dict:
    if channel not in CHANNELS:
        raise ReleaseError(f"unknown channel: {channel}")
    if ref != "refs/heads/main":
        raise ReleaseError(f"releases are published only from main, not {ref}")
    if not SHA_RE.fullmatch(sha or ""):
        raise ReleaseError("release commit SHA is missing")

    version = load_version(root)
    require_legacy_publishable(version)

    status, head = gh.api("GET", "git/ref/heads/main")
    if status != 200 or not isinstance(head, dict):
        raise ReleaseError("cannot read the current main head")
    head_sha = (head.get("object") or {}).get("sha", "")
    if head_sha != sha:
        raise ReleaseError("release commit is not the current main head; rerun on the latest commit")

    points = reviewed_notes(version)
    tags = tags_for(version)
    for tag in tags.values():
        status, _ = gh.api("GET", f"releases/tags/{tag}")
        if status == 200:
            raise ReleaseError(f"release {tag} already exists; it is immutable and is not overwritten")
        status, _ = gh.api("GET", f"git/ref/tags/{tag}")
        if status == 200:
            raise ReleaseError(f"tag {tag} already exists; it is never moved")

    checks = check_commit_checks(gh, sha, os.environ.get("GITHUB_RUN_ID", ""))

    status, data = gh.api("GET", f"actions/runs?head_sha={sha}&per_page=100")
    if status != 200 or not isinstance(data, dict):
        raise ReleaseError("cannot list workflow runs for the release commit")
    runs = data.get("workflow_runs", [])
    selected: dict[str, dict] = {}
    for workflow_file, rule in REQUIRED_BUILDS.items():
        run = _select_run(runs, workflow_file)
        if run is None:
            if rule.get("required"):
                raise ReleaseError(f"no build run for {workflow_file} on this commit")
            continue
        if run.get("status") != "completed" or (run.get("conclusion") or "") != "success":
            if rule.get("required"):
                raise ReleaseError(
                    f"{workflow_file} did not succeed for this commit "
                    f"({run.get('status')}/{run.get('conclusion')})"
                )
            continue
        names = _artifact_names(gh, int(run["id"]))
        if "artifacts" in rule:
            missing = [name for name in rule["artifacts"] if name not in names]
            if missing:
                raise ReleaseError(f"{workflow_file} is missing artifacts: {', '.join(missing)}")
            selected[workflow_file] = {"run_id": int(run["id"]), "artifacts": list(rule["artifacts"])}
        else:
            prefix = rule["artifact_prefix"]
            found = [name for name in names if name.startswith(prefix)]
            if found:
                selected[workflow_file] = {"run_id": int(run["id"]), "artifacts": found}

    return {
        "version": version,
        "sha": sha,
        "channel": channel,
        "prerelease": channel == "testing",
        "tags": tags,
        "notes": points,
        "checks": checks,
        "builds": selected,
        "mipsel": selected.get("openwrt-mipsel-mt7621-qa.yml", {}).get("artifacts", []),
    }


def _read_file(path: Path) -> bytes:
    data = path.read_bytes()
    if len(data) < MIN_ASSET_BYTES:
        raise ReleaseError(f"asset is too small to be real: {path.name}")
    return data


def _collect_entware(assets_dir: Path, version: str) -> dict[str, bytes]:
    binary = assets_dir / "cudy-monitor-pro-aarch64-musl" / "cudy-monitor-pro"
    if not binary.is_file():
        raise ReleaseError("aarch64 binary is missing from the downloaded artifacts")
    data = _read_file(binary)
    if data[:4] != b"\x7fELF":
        raise ReleaseError("aarch64 binary is not an ELF file")
    machine = int.from_bytes(data[18:20], "little")
    if machine != AARCH64_MACHINE:
        raise ReleaseError("binary is not an AArch64 build")
    ipks = sorted((assets_dir / "cudy-monitor-entware-ipk").glob("*.ipk"))
    expected_ipk = f"cudy-monitor-pro_{version}-1_aarch64-3.10.ipk"
    if [item.name for item in ipks] != [expected_ipk]:
        raise ReleaseError(f"unexpected Entware IPK set: {[item.name for item in ipks]}")
    files = {
        "cudy-monitor-pro-aarch64": data,
        expected_ipk: _read_file(ipks[0]),
    }
    # The Entware installer reads version and checksum from this manifest.
    files["latest.txt"] = (f"{version}\n{sha256_bytes(data)}\n").encode("utf-8")
    return files


def _collect_openwrt(assets_dir: Path, version: str, *, include_mipsel: bool) -> dict[str, bytes]:
    roots = [path for path in assets_dir.glob("cudy-monitor-openwrt-*") if path.is_dir()]
    apks = sorted(path for root in roots for path in root.rglob("*.apk"))
    expected = f"cudy-monitor-pro-{version}-r1.apk"
    if [item.name for item in apks] != [expected]:
        raise ReleaseError(f"unexpected OpenWrt APK set: {[item.name for item in apks]}")
    files = {expected: _read_file(apks[0])}
    sums = next((root / "SHA256SUMS" for root in roots if (root / "SHA256SUMS").is_file()), None)
    if sums is not None:
        files["SHA256SUMS"] = sums.read_bytes()
    if include_mipsel:
        qa_root = assets_dir / "mipsel-qa"
        if qa_root.is_dir():
            for item in sorted(qa_root.rglob("*")):
                if item.is_file() and item.suffix in {".apk", ".txt"}:
                    files[f"mipsel-{item.name}"] = _read_file(item)
    return files


def publish_release(gh: GitHub, *, plan: dict, assets_dir: Path, dry_run: bool = False, root: Path = ROOT) -> list[dict]:
    require_plan_matches_source(plan, root)
    version = plan.get("version")
    require_legacy_publishable(version)
    channel = plan.get("channel")
    tags = plan.get("tags")
    if channel not in CHANNELS or tags != tags_for(version) or plan.get("prerelease") is not (channel == "testing"):
        raise ReleaseError("release plan channel or versioned tags are inconsistent")
    body = render_body(version, channel, plan["notes"])
    prerelease = bool(plan["prerelease"])

    entware = _collect_entware(assets_dir, version)
    openwrt = _collect_openwrt(assets_dir, version, include_mipsel=channel == "testing")
    entware["release-digests.txt"] = digest_text(entware).encode("utf-8")
    openwrt["release-digests.txt"] = digest_text(openwrt).encode("utf-8")

    created: list[dict] = []
    for kind, tag, files, title in (
        ("entware", tags["entware"], entware, f"Cudy Monitor Pro {version}"),
        ("openwrt", tags["openwrt"], openwrt, f"Cudy Monitor Pro {version} — OpenWrt 25.12 APK"),
    ):
        # Re-check immediately before creating: another run may have won the race.
        status, _ = gh.api("GET", f"releases/tags/{tag}")
        if status == 200:
            raise ReleaseError(f"release {tag} appeared during publishing; refusing to overwrite")
        if dry_run:
            created.append({"tag": tag, "dry_run": True, "files": sorted(files)})
            continue
        status, release = gh.api("POST", "releases", {
            "tag_name": tag,
            "target_commitish": plan["sha"],
            "name": title,
            "body": body,
            "draft": False,
            "prerelease": prerelease,
            # Only the Entware release may become "latest": the installer reads
            # releases/latest/download/latest.txt, and the OpenWrt release does
            # not carry that manifest. Letting GitHub pick the newest release
            # silently broke Entware OTA once (1.2.28).
            "make_latest": "true" if kind == "entware" else "false",
        })
        if status not in (201, 200) or not isinstance(release, dict):
            raise ReleaseError(f"cannot create release {tag}")
        for name in sorted(files):
            content_type = "application/octet-stream"
            if name.endswith(".ipk"):
                content_type = "application/vnd.debian.binary-package"
            elif name.endswith(".apk"):
                content_type = "application/vnd.android.package-archive"
            elif name.endswith(".txt"):
                content_type = "text/plain; charset=utf-8"
            status, _ = gh.upload_asset(release["upload_url"], name, files[name], content_type)
            if status not in (201, 200):
                raise ReleaseError(f"asset {name} was not accepted by GitHub")
        created.append({"tag": tag, "id": release.get("id"), "files": sorted(files),
                        "prerelease": prerelease})
    return created


def write_outputs(plan: dict, path: str | None) -> None:
    """Expose the plan to the workflow as step outputs."""
    if not path:
        return
    builds = plan["builds"]
    arm = builds.get("cudy-monitor-arm64.yml", {})
    openwrt = builds.get("openwrt-25.12-apk.yml", {})
    mipsel = builds.get("openwrt-mipsel-mt7621-qa.yml", {})
    arm_artifacts = arm.get("artifacts", [])
    openwrt_artifacts = openwrt.get("artifacts", [])
    mipsel_artifacts = mipsel.get("artifacts", [])
    lines = [
        f"version={plan['version']}",
        f"prerelease={'true' if plan['prerelease'] else 'false'}",
        f"channel={plan['channel']}",
        f"tags={','.join(plan['tags'].values())}",
        f"arm64_run={arm.get('run_id', '')}",
        f"ipk_artifact={arm_artifacts[0] if arm_artifacts else ''}",
        f"binary_artifact={arm_artifacts[1] if len(arm_artifacts) > 1 else ''}",
        f"openwrt_run={openwrt.get('run_id', '')}",
        f"openwrt_artifact={openwrt_artifacts[0] if openwrt_artifacts else ''}",
        f"mipsel_run={mipsel.get('run_id', '')}",
        f"mipsel_artifact={mipsel_artifacts[0] if mipsel_artifacts else ''}",
    ]
    with open(path, "a", encoding="utf-8") as handle:
        handle.write("\n".join(lines) + "\n")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description="Publish a gated Cudy Monitor Pro release")
    parser.add_argument("command", choices=("plan", "publish"))
    parser.add_argument("--channel", choices=CHANNELS, default="testing")
    parser.add_argument("--assets-dir", default="dist")
    parser.add_argument("--sha", default=os.environ.get("GITHUB_SHA", ""))
    parser.add_argument("--ref", default=os.environ.get("GITHUB_REF", ""))
    parser.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""))
    parser.add_argument("--token", default=os.environ.get("GITHUB_TOKEN", ""))
    parser.add_argument("--plan-file", default="release-plan.json")
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args(argv)

    if not args.repo or "/" not in args.repo:
        print("ERROR: GITHUB_REPOSITORY is required", file=sys.stderr)
        return 2
    gh = GitHub(args.repo, args.token)
    try:
        if args.command == "plan":
            plan = plan_release(gh, sha=args.sha, ref=args.ref, channel=args.channel)
            Path(args.plan_file).write_text(
                json.dumps(plan, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
            write_outputs(plan, os.environ.get("GITHUB_OUTPUT"))
            print(json.dumps({k: plan[k] for k in ("version", "sha", "channel", "prerelease", "tags")},
                             ensure_ascii=False))
            print(f"Plan OK: {plan['version']} ({plan['channel']}), checks={plan['checks']}, "
                  f"builds={sorted(plan['builds'])}")
            return 0
        plan = json.loads(Path(args.plan_file).read_text(encoding="utf-8"))
        require_plan_matches_source(plan)
        created = publish_release(gh, plan=plan, assets_dir=Path(args.assets_dir),
                                 dry_run=args.dry_run)
        for item in created:
            print(("Would create " if args.dry_run else "Created ") +
                  f"{item['tag']}: {', '.join(item['files'])}")
        return 0
    except ReleaseError as error:
        print(f"RELEASE BLOCKED: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
