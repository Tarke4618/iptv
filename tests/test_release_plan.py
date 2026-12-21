"""Keep app releases independent of playlist automation and preview builds."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1] / ".github/scripts"
sys.path.insert(0, str(SCRIPTS))
import release_plan


class ReleasePlanTest(unittest.TestCase):
    def test_only_trusted_full_builds_publish(self):
        tag = release_plan.release_tag
        main = "refs/heads/main"
        self.assertEqual(tag("pull_request", main, "all", True, 41), "")
        self.assertEqual(tag("workflow_dispatch", "refs/heads/test", "all", True, 41), "")
        self.assertEqual(tag("workflow_dispatch", main, "all", False, 41), "")
        for target in release_plan.TARGETS:
            self.assertEqual(tag("workflow_dispatch", main, target, True, 41), "")
        self.assertRegex(tag("workflow_dispatch", main, "all", True, 41), r"^v\d{8}-\d{6}-41$")
        self.assertEqual(tag("push", "refs/tags/v7.0.0", "all", False, 42), "v7.0.0")
        self.assertEqual(tag("push", main, "all", False, 42), "")

    def test_scheduled_build_compares_published_inputs_only(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)

            def git(*args):
                return subprocess.check_output(["git", "-C", folder, *args], text=True).strip()

            git("init", "-q")
            git("remote", "add", "origin", folder)
            git("config", "uploadpack.allowFilter", "true")
            git("config", "user.name", "test")
            git("config", "user.email", "test@example.org")

            def commit(path):
                file = root / path
                file.parent.mkdir(exist_ok=True, parents=True)
                file.write_text("change")
                git("add", path)
                git("commit", "-qm", path)

            commit("Cargo.toml")
            git("tag", "v1")
            commit("playlists/index.json")
            commit("cache/health_cache.json")
            commit("README.md")
            check = subprocess.check_output

            def command(args, **kwargs):
                if args[:3] == ["gh", "release", "list"]:
                    return "v1\n"
                return check(args, **kwargs)

            previous = os.getcwd()
            try:
                os.chdir(folder)
                with patch.object(subprocess, "check_output", side_effect=command), patch("builtins.print"):
                    event = ("schedule", "refs/heads/main", "all", False)
                    self.assertEqual(release_plan.release_tag(*event, 42), "")
                    commit("dist/watch.js")
                    self.assertRegex(release_plan.release_tag(*event, 43), r"^v\d{8}-\d{6}-43$")
            finally:
                os.chdir(previous)

    def test_no_release_key_never_produces_a_preview_in_release_mode(self):
        with tempfile.TemporaryDirectory() as folder:
            result = subprocess.run(["bash", SCRIPTS / "android.sh", "sign"],
                                    env={"ANDROID_HOME": folder, "RUNNER_TEMP": folder},
                                    cwd=folder, text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Missing release keystore", result.stderr)
            self.assertEqual(list(Path(folder).iterdir()), [])


if __name__ == "__main__":
    unittest.main()
