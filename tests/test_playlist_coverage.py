"""Exercise the Actions publication decision against an isolated Git baseline."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).resolve().parents[1] / ".github/scripts/playlist_coverage.py"


class PlaylistCoverageTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.playlists = self.root / "playlists"
        self.playlists.mkdir()
        self.output = self.root / "output"
        self.summary = self.root / "summary"
        self.history = self.playlists / "coverage.json"
        self.report = self.playlists / "REPORT.md"
        self.history.write_text('{"last_three_scheduled": []}')
        self.report.write_text("Last publication")
        self.candidate(24625, 1408)
        subprocess.run(["git", "init", "-q"], cwd=self.root, check=True)
        subprocess.run(["git", "add", "playlists"], cwd=self.root, check=True)
        base = subprocess.check_output(["git", "write-tree"], cwd=self.root, text=True).strip()
        self.env = dict(os.environ, GITHUB_SHA=base, GITHUB_EVENT_NAME="schedule",
                        GITHUB_RUN_ID="42", GITHUB_REPOSITORY="test/iptv",
                        GITHUB_OUTPUT=str(self.output), GITHUB_STEP_SUMMARY=str(self.summary))

    def candidate(self, total, news):
        entries = (f"#EXTINF:-1,Station {i}\nhttps://example.test/{i}\n" for i in range(total))
        (self.playlists / "all.m3u").write_text("#EXTM3U\n" + "".join(entries))
        (self.playlists / "index.json").write_text(json.dumps({
            "total_channels": total, "categories": {"News": {"count": news}},
            "guide": {"programs": 1}, "sources": {},
            "metrics": {"import_ms": 1, "verify_ms": 1, "checked": total,
                        "candidates": total, "cached_feeds": 0},
        }))
        (self.playlists / "health.json").write_text('{"elapsed_seconds": 1}')

    def step(self, *args, check=True):
        self.output.write_text("")
        return subprocess.run([sys.executable, SCRIPT, *args], cwd=self.root, env=self.env,
                              text=True, capture_output=True, check=check)

    def test_persistent_drop_warns_and_keeps_publication_history(self):
        for total, news in [(12514, 1408), (24625, 985)]:
            with self.subTest(total=total, news=news):
                self.candidate(total, news)
                self.step("--check-retry")
                self.assertEqual(self.output.read_text().strip(), "retry=true")
                result = self.step()
                self.assertEqual(self.output.read_text().strip(), "publish=false")
                self.assertIn("::warning::", result.stdout)
                self.assertIn("publication skipped", self.summary.read_text())
                self.assertEqual(json.loads(self.history.read_text()), {"last_three_scheduled": []})
                self.assertEqual(self.report.read_text(), "Last publication")

    def test_recovery_at_minimum_counts_records_only_the_accepted_build(self):
        self.candidate(12514, 700)
        self.step("--check-retry")
        self.candidate(19700, 986)
        self.step("--check-retry")
        self.assertEqual(self.output.read_text().strip(), "retry=false")
        self.step()
        self.assertEqual(self.output.read_text().strip(), "publish=true")
        history = json.loads(self.history.read_text())
        self.assertEqual(history["latest"]["previous"], 24625)
        self.assertEqual(history["latest"]["published"], 19700)
        self.assertEqual(history["last_three_scheduled"], [history["latest"]])

    def test_inconsistent_index_still_fails(self):
        (self.playlists / "all.m3u").write_text("#EXTM3U\n")
        result = self.step(check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("all.m3u and index.json disagree", result.stderr)
        self.assertNotIn("publish=true", self.output.read_text())


if __name__ == "__main__":
    unittest.main()
