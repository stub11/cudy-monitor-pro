#!/usr/bin/env python3
"""Offline tests for the controlled release publisher. No GitHub requests."""
from __future__ import annotations

import contextlib
import importlib.util
import json
import os
import shutil
import tempfile
import uuid
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release-publish.py"
spec = importlib.util.spec_from_file_location("release_publish", SCRIPT)
rp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rp)

# Some sandboxes deny writes in the system temp directory, so an explicit
# workspace directory can be provided for local runs.
BASE = os.environ.get("RELEASE_PUBLISH_TEST_TMP") or tempfile.gettempdir()


@contextlib.contextmanager
def workdir():
    path = Path(BASE) / ("release-test-" + uuid.uuid4().hex)
    path.mkdir(parents=True)
    try:
        yield path
    finally:
        shutil.rmtree(path, ignore_errors=True)

SHA = "a" * 40
OTHER_SHA = "b" * 40
VERSION = "1.2.99"  # synthetic legacy version; 1.3.0+ explicitly blocked


class FakeGitHub(rp.GitHub):
    """Records calls and answers from a list of (method, path fragment) rules."""

    def __init__(self, rules, upload_status=201):
        super().__init__("stub11/cudy-monitor-pro", "test-token")
        self.rules = rules
        self.calls = []
        self.uploads = []
        self.upload_status = upload_status

    def api(self, method, path, payload=None):
        self.calls.append((method, path, payload))
        for rule_method, fragment, status, data in self.rules:
            if rule_method == method and fragment in path:
                return status, data
        return 404, None

    def upload_asset(self, upload_url, name, data, content_type):
        self.uploads.append((name, len(data), content_type))
        return self.upload_status, {"id": len(self.uploads)}


def base_rules(**overrides):
    """A green commit with successful builds for both required workflows."""
    rules = [
        ("GET", "git/ref/heads/main", 200, {"object": {"sha": SHA}}),
        ("GET", "commits/" + SHA + "/check-runs", 200, {"check_runs": [
            {"name": "test", "status": "completed", "conclusion": "success",
             "details_url": "https://api.github.com/repos/x/actions/runs/1/job/2"},
            {"name": "build", "status": "completed", "conclusion": "skipped",
             "details_url": "https://api.github.com/repos/x/actions/runs/3/job/4"},
        ]}),
        ("GET", f"actions/runs?head_sha={SHA}", 200, {"workflow_runs": [
            {"id": 11, "path": ".github/workflows/cudy-monitor-arm64.yml",
             "status": "completed", "conclusion": "success", "run_number": 5},
            {"id": 12, "path": ".github/workflows/openwrt-25.12-apk.yml",
             "status": "completed", "conclusion": "success", "run_number": 6},
        ]}),
        ("GET", "actions/runs/11/artifacts", 200, {"artifacts": [
            {"name": "cudy-monitor-entware-ipk", "expired": False},
            {"name": "cudy-monitor-pro-aarch64-musl", "expired": False},
        ]}),
        ("GET", "actions/runs/12/artifacts", 200, {"artifacts": [
            {"name": "cudy-monitor-openwrt-25.12.6-mediatek-filogic-apk-v3", "expired": False},
        ]}),
        ("POST", "releases", 201, {
            "id": 900, "upload_url": "https://uploads.github.com/repos/x/releases/900/assets{?name,label}",
        }),
    ]
    for method, fragment, status, data in overrides.get("extra", []):
        rules.insert(0, (method, fragment, status, data))
    return rules


def make_root(tmp: Path, version=VERSION):
    (tmp / "cudy-monitor").mkdir(parents=True, exist_ok=True)
    (tmp / "cudy-monitor" / "Cargo.toml").write_text(
        f'[package]\nname = "cudy-monitor-pro"\nversion = "{version}"\nedition = "2021"\n',
        encoding="utf-8")
    return tmp


def add_reviewed_notes(version=VERSION):
    rp.RELEASE_NOTES_RU[version] = ["Проверенная заметка один.", "Проверенная заметка два."]


def elf_aarch64(size=4000):
    data = bytearray(b"\x7fELF" + b"\x00" * (size - 4))
    data[18:20] = (183).to_bytes(2, "little")
    return bytes(data)


def build_assets(root: Path, version=VERSION, *, with_mipsel=False):
    dist = root / "dist"
    (dist / "cudy-monitor-pro-aarch64-musl").mkdir(parents=True)
    (dist / "cudy-monitor-pro-aarch64-musl" / "cudy-monitor-pro").write_bytes(elf_aarch64())
    (dist / "cudy-monitor-entware-ipk").mkdir(parents=True)
    (dist / "cudy-monitor-entware-ipk" / f"cudy-monitor-pro_{version}-1_aarch64-3.10.ipk").write_bytes(
        b"ipk-data" * 500)
    apk_dir = dist / "cudy-monitor-openwrt-apk"
    apk_dir.mkdir(parents=True)
    (apk_dir / f"cudy-monitor-pro-{version}-r1.apk").write_bytes(b"apk-data" * 500)
    (apk_dir / "SHA256SUMS").write_bytes(b"deadbeef  apk\n")
    if with_mipsel:
        (dist / "mipsel-qa").mkdir(parents=True)
        (dist / "mipsel-qa" / f"cudy-monitor-pro-{version}-r1.apk").write_bytes(b"mipsel" * 500)
        (dist / "mipsel-qa" / "BUILD-INFO.txt").write_bytes(b"not_a_stable_release=true\n" * 40)
    return dist


class VersionAndNotesTests(unittest.TestCase):
    def test_version_is_read_from_cargo_toml(self):
        with workdir() as name:
            root = make_root(Path(name), "1.2.34")
            self.assertEqual(rp.load_version(root), "1.2.34")

    def test_malformed_version_is_refused(self):
        with workdir() as name:
            root = make_root(Path(name), "1.2")
            with self.assertRaises(rp.ReleaseError):
                rp.load_version(root)

    def test_release_without_reviewed_notes_is_refused(self):
        with self.assertRaises(rp.ReleaseError):
            rp.reviewed_notes("0.0.1")

    def test_body_uses_only_reviewed_notes_and_names_the_channel(self):
        add_reviewed_notes()
        body = rp.render_body(VERSION, "testing", rp.reviewed_notes(VERSION))
        self.assertIn("Проверенная заметка один.", body)
        self.assertIn("pre-release", body)
        self.assertIn("release-digests.txt", body)
        self.assertNotIn("CHANGELOG", body)
        stable = rp.render_body(VERSION, "stable", rp.reviewed_notes(VERSION))
        self.assertIn("stable", stable)
        self.assertNotIn("pre-release", stable)

    def test_candidate_hard_block_even_with_notes_and_green_checks(self):
        for version in ("1.3.0", "1.3.1", "2.0.0", "9.9.9", "1.03.0"):
            with self.subTest(version=version), workdir() as name:
                root = make_root(Path(name), version)
                add_reviewed_notes(version)  # cannot override the gate
                for channel in ("stable", "testing"):
                    gh = FakeGitHub(base_rules())
                    with self.assertRaisesRegex(rp.ReleaseError, "signed artifact and physical"):
                        rp.plan_release(gh, root=root, sha=SHA, ref="refs/heads/main", channel=channel)
                    self.assertEqual(gh.calls, [])
                    plan = {"version": version, "channel": channel, "tags": rp.tags_for(version),
                            "prerelease": channel == "testing", "sha": SHA, "notes": rp.reviewed_notes(version)}
                    for dry in (False, True):
                        with self.assertRaisesRegex(rp.ReleaseError, "signed artifact and physical"):
                            rp.publish_release(gh, plan=plan, assets_dir=root / "missing", dry_run=dry, root=root)
                    self.assertEqual(gh.calls, [])
                    self.assertEqual(gh.uploads, [])
                with self.assertRaisesRegex(rp.ReleaseError, "signed artifact and physical"):
                    rp.require_plan_matches_source({"version": VERSION}, root)

    def test_legacy_plan_cannot_publish_new_candidate_tags_or_mismatched_source(self):
        with workdir() as name:
            root = make_root(Path(name))
            add_reviewed_notes()
            gh = FakeGitHub(base_rules())
            plan = {"version": VERSION, "channel": "testing", "tags": rp.tags_for("1.3.0"),
                    "prerelease": True, "sha": SHA, "notes": rp.reviewed_notes(VERSION)}
            with self.assertRaisesRegex(rp.ReleaseError, "inconsistent"):
                rp.publish_release(gh, plan=plan, assets_dir=root / "missing", root=root)
            self.assertEqual(gh.calls, [])
            with self.assertRaisesRegex(rp.ReleaseError, "differs from reviewed source"):
                rp.require_plan_matches_source({"version": "1.2.98"}, root)

    def test_digest_file_is_sorted_sha256sum_output(self):
        text = rp.digest_text({"b.bin": b"two", "a.bin": b"one"})
        lines = text.strip().splitlines()
        self.assertEqual([line.split("  ")[1] for line in lines], ["a.bin", "b.bin"])
        self.assertEqual(lines[0].split("  ")[0], rp.sha256_bytes(b"one"))
        self.assertEqual(len(lines[0].split("  ")[0]), 64)


class PlanGateTests(unittest.TestCase):
    def plan(self, rules, **kwargs):
        gh = FakeGitHub(rules)
        options = {"sha": SHA, "ref": "refs/heads/main", "channel": "testing"}
        options.update(kwargs)
        with workdir() as name:
            root = make_root(Path(name))
            add_reviewed_notes()
            return rp.plan_release(gh, root=root, **options)

    def test_green_commit_produces_a_plan(self):
        plan = self.plan(base_rules())
        self.assertEqual(plan["version"], VERSION)
        self.assertTrue(plan["prerelease"])
        self.assertEqual(plan["tags"]["entware"], f"cudy-monitor-v{VERSION}")
        self.assertEqual(plan["tags"]["openwrt"], f"cudy-monitor-openwrt-v{VERSION}")
        self.assertEqual(plan["builds"]["cudy-monitor-arm64.yml"]["run_id"], 11)
        self.assertEqual(plan["mipsel"], [])

    def test_non_main_ref_is_refused(self):
        with self.assertRaises(rp.ReleaseError):
            self.plan(base_rules(), ref="refs/heads/codex/feature")

    def test_stale_commit_is_refused(self):
        rules = base_rules(extra=[("GET", "git/ref/heads/main", 200, {"object": {"sha": OTHER_SHA}})])
        with self.assertRaises(rp.ReleaseError) as error:
            self.plan(rules)
        self.assertIn("current main head", str(error.exception))

    def test_existing_release_is_never_overwritten(self):
        rules = base_rules(extra=[("GET", f"releases/tags/cudy-monitor-v{VERSION}", 200, {"id": 1})])
        with self.assertRaises(rp.ReleaseError) as error:
            self.plan(rules)
        self.assertIn("immutable", str(error.exception))

    def test_existing_tag_is_never_moved(self):
        rules = base_rules(extra=[("GET", f"git/ref/tags/cudy-monitor-openwrt-v{VERSION}", 200, {})])
        with self.assertRaises(rp.ReleaseError) as error:
            self.plan(rules)
        self.assertIn("never moved", str(error.exception))

    def test_failed_check_blocks_the_release(self):
        rules = base_rules(extra=[("GET", f"commits/{SHA}/check-runs", 200, {"check_runs": [
            {"name": "test", "status": "completed", "conclusion": "failure",
             "details_url": "https://api.github.com/repos/x/actions/runs/1/job/2"},
        ]})])
        with self.assertRaises(rp.ReleaseError) as error:
            self.plan(rules)
        self.assertIn("CI check failed", str(error.exception))

    def test_running_check_blocks_the_release(self):
        rules = base_rules(extra=[("GET", f"commits/{SHA}/check-runs", 200, {"check_runs": [
            {"name": "test", "status": "in_progress", "conclusion": None,
             "details_url": "https://api.github.com/repos/x/actions/runs/1/job/2"},
        ]})])
        with self.assertRaises(rp.ReleaseError) as error:
            self.plan(rules)
        self.assertIn("still running", str(error.exception))

    def test_own_publishing_run_does_not_block_the_gate(self):
        import os
        rules = base_rules(extra=[("GET", f"commits/{SHA}/check-runs", 200, {"check_runs": [
            {"name": "publish", "status": "in_progress", "conclusion": None,
             "details_url": "https://api.github.com/repos/x/actions/runs/777/job/1"},
            {"name": "test", "status": "completed", "conclusion": "success",
             "details_url": "https://api.github.com/repos/x/actions/runs/1/job/2"},
        ]})])
        previous = os.environ.get("GITHUB_RUN_ID")
        os.environ["GITHUB_RUN_ID"] = "777"
        try:
            plan = self.plan(rules)
            self.assertEqual(plan["checks"], 1)
        finally:
            if previous is None:
                os.environ.pop("GITHUB_RUN_ID", None)
            else:
                os.environ["GITHUB_RUN_ID"] = previous

    def test_missing_required_build_is_refused(self):
        rules = base_rules(extra=[("GET", f"actions/runs?head_sha={SHA}", 200, {"workflow_runs": [
            {"id": 12, "path": ".github/workflows/openwrt-25.12-apk.yml",
             "status": "completed", "conclusion": "success", "run_number": 6},
        ]})])
        with self.assertRaises(rp.ReleaseError) as error:
            self.plan(rules)
        self.assertIn("no build run", str(error.exception))

    def test_unsuccessful_build_is_refused(self):
        rules = base_rules(extra=[("GET", f"actions/runs?head_sha={SHA}", 200, {"workflow_runs": [
            {"id": 11, "path": ".github/workflows/cudy-monitor-arm64.yml",
             "status": "completed", "conclusion": "failure", "run_number": 5},
            {"id": 12, "path": ".github/workflows/openwrt-25.12-apk.yml",
             "status": "completed", "conclusion": "success", "run_number": 6},
        ]})])
        with self.assertRaises(rp.ReleaseError) as error:
            self.plan(rules)
        self.assertIn("did not succeed", str(error.exception))

    def test_missing_artifact_is_refused(self):
        rules = base_rules(extra=[("GET", "actions/runs/11/artifacts", 200, {"artifacts": [
            {"name": "cudy-monitor-entware-ipk", "expired": False},
        ]})])
        with self.assertRaises(rp.ReleaseError) as error:
            self.plan(rules)
        self.assertIn("missing artifacts", str(error.exception))

    def test_mipsel_build_is_optional_but_included_when_present(self):
        rules = base_rules(extra=[
            ("GET", f"actions/runs?head_sha={SHA}", 200, {"workflow_runs": [
                {"id": 11, "path": ".github/workflows/cudy-monitor-arm64.yml",
                 "status": "completed", "conclusion": "success", "run_number": 5},
                {"id": 12, "path": ".github/workflows/openwrt-25.12-apk.yml",
                 "status": "completed", "conclusion": "success", "run_number": 6},
                {"id": 13, "path": ".github/workflows/openwrt-mipsel-mt7621-qa.yml",
                 "status": "completed", "conclusion": "success", "run_number": 7},
            ]}),
            ("GET", "actions/runs/13/artifacts", 200, {"artifacts": [
                {"name": "cudy-openwrt-mipsel-24kc-mt7621-qa-9.9.9-not-released", "expired": False},
            ]}),
        ])
        plan = self.plan(rules)
        self.assertEqual(plan["mipsel"], ["cudy-openwrt-mipsel-24kc-mt7621-qa-9.9.9-not-released"])

    def test_plan_outputs_are_written_for_the_workflow(self):
        plan = self.plan(base_rules())
        with workdir() as name:
            output = Path(name) / "out.txt"
            rp.write_outputs(plan, str(output))
            text = output.read_text(encoding="utf-8")
        self.assertIn(f"version={VERSION}", text)
        self.assertIn("prerelease=true", text)
        self.assertIn("arm64_run=11", text)
        self.assertIn("ipk_artifact=cudy-monitor-entware-ipk", text)
        self.assertIn("binary_artifact=cudy-monitor-pro-aarch64-musl", text)
        self.assertIn("openwrt_run=12", text)


class TempRoot:
    """Tiny context manager so tests can keep their `with` blocks."""

    def __init__(self, root):
        self.root = root

    def __enter__(self):
        return self.root

    def __exit__(self, *exc):
        shutil.rmtree(self.root, ignore_errors=True)
        return False


class PublishTests(unittest.TestCase):
    def prepare(self, *, with_mipsel=False, channel="testing"):
        root = Path(BASE) / ("release-test-" + uuid.uuid4().hex)
        root.mkdir(parents=True)
        self.addCleanup(shutil.rmtree, root, True)
        make_root(root)
        add_reviewed_notes()
        dist = build_assets(root, with_mipsel=with_mipsel)
        plan = {
            "version": VERSION, "sha": SHA, "channel": channel,
            "prerelease": channel == "testing",
            "tags": rp.tags_for(VERSION), "notes": rp.reviewed_notes(VERSION),
            "checks": 2, "builds": {}, "mipsel": [],
        }
        return TempRoot(root), dist, plan

    def test_dry_run_creates_nothing(self):
        tmp, dist, plan = self.prepare()
        with tmp:
            gh = FakeGitHub(base_rules())
            created = rp.publish_release(gh, plan=plan, assets_dir=dist, dry_run=True, root=dist.parent)
            self.assertEqual([item["tag"] for item in created],
                             [f"cudy-monitor-v{VERSION}", f"cudy-monitor-openwrt-v{VERSION}"])
            self.assertFalse([call for call in gh.calls if call[0] == "POST"])
            self.assertEqual(gh.uploads, [])

    def test_publish_creates_two_gated_releases_with_digests(self):
        tmp, dist, plan = self.prepare()
        with tmp:
            gh = FakeGitHub(base_rules())
            created = rp.publish_release(gh, plan=plan, assets_dir=dist, root=dist.parent)
        self.assertEqual(len(created), 2)
        self.assertTrue(all(item["prerelease"] for item in created))
        uploads = {name: size for name, size, _ in gh.uploads}
        self.assertIn("cudy-monitor-pro-aarch64", uploads)
        self.assertIn(f"cudy-monitor-pro_{VERSION}-1_aarch64-3.10.ipk", uploads)
        self.assertIn("latest.txt", uploads)
        self.assertIn("release-digests.txt", uploads)
        self.assertIn(f"cudy-monitor-pro-{VERSION}-r1.apk", uploads)
        posts = [call for call in gh.calls if call[0] == "POST"]
        self.assertEqual([call[2]["tag_name"] for call in posts],
                         [f"cudy-monitor-v{VERSION}", f"cudy-monitor-openwrt-v{VERSION}"])
        self.assertEqual(posts[0][2]["target_commitish"], SHA)
        self.assertTrue(posts[0][2]["prerelease"])
        self.assertFalse(posts[0][2]["draft"])

    def test_stable_channel_publishes_non_prerelease(self):
        tmp, dist, plan = self.prepare(channel="stable")
        with tmp:
            gh = FakeGitHub(base_rules())
            created = rp.publish_release(gh, plan=plan, assets_dir=dist, root=dist.parent)
        self.assertFalse(created[0]["prerelease"])
        posts = [call for call in gh.calls if call[0] == "POST"]
        self.assertFalse(posts[0][2]["prerelease"])

    def test_release_appearing_mid_flight_is_not_overwritten(self):
        tmp, dist, plan = self.prepare()
        with tmp:
            gh = FakeGitHub(base_rules(extra=[
                ("GET", f"releases/tags/cudy-monitor-v{VERSION}", 200, {"id": 1}),
            ]))
            with self.assertRaises(rp.ReleaseError) as error:
                rp.publish_release(gh, plan=plan, assets_dir=dist, root=dist.parent)
        self.assertIn("refusing to overwrite", str(error.exception))
        self.assertEqual(gh.uploads, [])

    def test_latest_manifest_matches_the_installer_contract(self):
        tmp, dist, plan = self.prepare()
        with tmp:
            files = rp._collect_entware(dist, VERSION)
        lines = files["latest.txt"].decode("utf-8").splitlines()
        self.assertEqual(lines[0], VERSION)
        self.assertEqual(lines[1], rp.sha256_bytes(files["cudy-monitor-pro-aarch64"]))
        self.assertEqual(len(lines), 2)

    def test_non_elf_binary_is_refused(self):
        tmp, dist, plan = self.prepare()
        with tmp:
            (dist / "cudy-monitor-pro-aarch64-musl" / "cudy-monitor-pro").write_bytes(b"junk" * 1200)
            with self.assertRaises(rp.ReleaseError) as error:
                rp._collect_entware(dist, VERSION)
        self.assertIn("ELF", str(error.exception))

    def test_wrong_architecture_is_refused(self):
        tmp, dist, plan = self.prepare()
        with tmp:
            data = bytearray(elf_aarch64())
            data[18:20] = (62).to_bytes(2, "little")  # x86-64
            (dist / "cudy-monitor-pro-aarch64-musl" / "cudy-monitor-pro").write_bytes(bytes(data))
            with self.assertRaises(rp.ReleaseError) as error:
                rp._collect_entware(dist, VERSION)
        self.assertIn("AArch64", str(error.exception))

    def test_unexpected_ipk_name_is_refused(self):
        tmp, dist, plan = self.prepare()
        with tmp:
            (dist / "cudy-monitor-entware-ipk" / f"cudy-monitor-pro_{VERSION}-1_aarch64-3.10.ipk").unlink()
            (dist / "cudy-monitor-entware-ipk" / "random.ipk").write_bytes(b"x" * 2000)
            with self.assertRaises(rp.ReleaseError) as error:
                rp._collect_entware(dist, VERSION)
        self.assertIn("unexpected Entware IPK", str(error.exception))

    def test_mipsel_qa_asset_only_in_testing_channel(self):
        tmp, dist, plan = self.prepare(with_mipsel=True)
        with tmp:
            testing = rp._collect_openwrt(dist, VERSION, include_mipsel=True)
            stable = rp._collect_openwrt(dist, VERSION, include_mipsel=False)
        self.assertTrue(any(name.startswith("mipsel-") for name in testing))
        self.assertFalse(any(name.startswith("mipsel-") for name in stable))

    def test_only_the_entware_release_may_become_latest(self):
        tmp, dist, plan = self.prepare(channel="stable")
        with tmp:
            gh = FakeGitHub(base_rules())
            rp.publish_release(gh, plan=plan, assets_dir=dist, root=dist.parent)
        posts = [call[2] for call in gh.calls if call[0] == "POST"]
        by_tag = {item["tag_name"]: item for item in posts}
        assert by_tag[f"cudy-monitor-v{VERSION}"]["make_latest"] == "true"
        assert by_tag[f"cudy-monitor-openwrt-v{VERSION}"]["make_latest"] == "false", \
            "the OpenWrt release must not take the latest flag: Entware OTA reads releases/latest/download/latest.txt"

    def test_release_digests_cover_every_uploaded_file(self):
        tmp, dist, plan = self.prepare()
        with tmp:
            files = rp._collect_entware(dist, VERSION)
            files["release-digests.txt"] = rp.digest_text(files).encode("utf-8")
        digests = files["release-digests.txt"].decode("utf-8")
        for name in files:
            if name == "release-digests.txt":
                continue
            self.assertIn(f"  {name}\n", digests)
            self.assertIn(rp.sha256_bytes(files[name]), digests)


if __name__ == "__main__":
    unittest.main(verbosity=2)
