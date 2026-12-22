"""Exercise the Telugu playback gate with real media on loopback."""

import functools
import http.server
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".github/scripts"))
import telugu


class TeluguTest(unittest.TestCase):
    def test_worldwide_documentary_search_requires_real_audio_tags(self):
        rows = [dict(id=str(i), name=name, tvg="", country="US", category="Other", language="English",
                     streams=[dict(url=f"https://broadcast.example/{i}", height=720, source="guide")])
                for i, name in enumerate(["Sony BBC Earth HD", "History TV 18", "Discovery Channel",
                                          "Nat Geo Wild", "Regional channel", "Other TV"])]
        rows[0]["language"] = "Telugu"
        rows[0]["name"] += " Telugu"
        rows[4]["aliases"] = ["National Geographic"]
        with patch.object(telugu, "check", return_value=None) as check:
            self.assertEqual(telugu.select(rows), [])
        self.assertEqual({call.args[0]["url"] for call in check.call_args_list},
                         {row["streams"][0]["url"] for row in rows[:-1]})
        self.assertTrue(all(call.kwargs["require_track"] for call in check.call_args_list))

    def test_legacy_news_matches_and_station_spellings(self):
        def title(name, source="EKTV India", tvg="925"):
            return telugu.title(dict(name=name, category="", tvg=tvg, streams=[dict(source=source)]))

        self.assertEqual(title("T News"), "T News")
        self.assertFalse(title("925 DAT NEWS", "Ashoka Digital India"))
        self.assertFalse(title("Gujarat First News"))
        self.assertFalse(title("etv", "TDTChannels Television", "Xarxa_ETV.TV"))
        self.assertEqual(title("ETV Telugu HD"), "ETV Telugu HD")
        self.assertEqual(title("ABN Andhra Jyothi"), title("ABN Andhra Jyoti"))
        self.assertEqual(title("Mahaa Bhakthi"), title("Mahaa Bhakti"))

    def test_expiration(self):
        now = int(time.time())
        url = "https://cdn.example/stream.m3u8?"
        self.assertFalse(telugu.usable(url + f"Expires={now - 1}"))
        self.assertFalse(telugu.usable(url + f"hdnts=exp%3D{now + 60}%7Eacl%3D*"))
        self.assertTrue(telugu.usable(url + f"hdnea=st={now}~exp={now + 86400}"))
        self.assertTrue(telugu.usable(url + "exp=60"))

    def test_distinct_audio_languages_must_belong_to_the_video_group(self):
        streams = [{"index": 0, "codec_type": "video"}]
        for tags in [{"language": "eng"}, {"language": "eng", "title": "Telugu"},
                     {"language": "te-IN"}, {"language": "und", "comment": "తెలుగు"},
                     {"comment": "Stereo"}]:
            streams.append({"index": len(streams), "codec_type": "audio", "tags": tags})
        group = {"program_id": 1, "streams": streams[:3]}
        probe = {"programs": [group], "streams": streams}
        self.assertIsNone(telugu.telugu_program(probe))
        group["streams"] = [streams[0], *streams[3:]]
        self.assertEqual(telugu.telugu_program(probe)[2], {"Telugu"})
        group["streams"].append(streams[1])
        self.assertEqual(telugu.telugu_program(probe)[2], {"English", "Telugu"})

    @unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "Needs FFmpeg")
    def test_live_backup_beats_silent_frozen_and_audio_only_streams(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        for name, picture, sound in [
            ("silent", "testsrc2", "anullsrc"),
            ("frozen", "color", "sine"),
            ("radio", None, "sine"),
            ("live", "testsrc2", "sine"),
        ]:
            video = ["-f", "lavfi", "-i", f"{picture}=size=160x90:rate=12"] if picture else []
            subprocess.run([
                "ffmpeg", "-v", "error", "-nostdin", *video, "-f", "lavfi", "-i", sound,
                "-t", "5", "-c:v", "mpeg2video", "-threads", "1", "-c:a", "aac",
                "-hls_time", "1", "-hls_list_size", "0", f"{name}.m3u8",
            ], cwd=root, check=True)

        class Handler(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                if self.headers.get("Referer") != "https://tv.example/":
                    self.send_error(403)
                else:
                    super().do_GET()

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Handler, directory=str(root)))
        self.addCleanup(server.server_close)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        base = f"http://127.0.0.1:{server.server_port}"
        streams = [
            dict(url=f"{base}/{name}.m3u8", source="test", height=90, headers={"Referer": "https://tv.example/"})
            for name in ("silent", "frozen", "radio", "live")
        ]
        row = dict(id="a", name="10 TV", language="Telugu", country="IN", category="News",
                   logo="", tvg="10tv.in", streams=streams)
        selected = telugu.select([row, dict(row, id="b", name="SVBC 3"), dict(row, id="c", language="Tamil")])
        self.assertEqual(selected, [(row, [3])])
        content = telugu.playlist("#EXTM3U", selected)
        self.assertIn("#EXTVLCOPT:http-referrer=https://tv.example/\n", content)
        self.assertEqual(content.splitlines()[-1], f"{base}/live.m3u8")

        # Same video, different audio. The English default cannot stand in
        # for a silent or missing Telugu track, even on a Telugu directory.
        for name, first, second, code in [
            ("silent-te", "sine", "anullsrc", "tel"),
            ("no-te", "sine", "sine", "hin"),
            ("second-te", "anullsrc", "sine", "tel"),
        ]:
            subprocess.run([
                "ffmpeg", "-v", "error", "-nostdin", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=12",
                "-f", "lavfi", "-i", first, "-f", "lavfi", "-i", second,
                "-map", "0:v", "-map", "1:a", "-map", "2:a",
                "-metadata:s:a:0", "language=eng", "-metadata:s:a:1", f"language={code}",
                "-t", "5", "-c:v", "mpeg2video", "-threads", "1", "-c:a", "aac",
                "-hls_time", "1", "-hls_list_size", "0", f"{name}.m3u8",
            ], cwd=root, check=True)
        routes = [dict(streams[0], url=f"{base}/{name}.m3u8") for name in ("silent-te", "no-te", "second-te")]
        station = dict(row, id="d", name="History TV18 HD", language="English", streams=routes)
        selected = telugu.select([station, dict(row, name="Discovery", streams=[routes[1]]),
                                  dict(row, id="e", name="Nature Telugu", streams=[dict(routes[1], probe_telugu=True)])])
        self.assertEqual(selected, [(station, [2])])
        self.assertEqual(routes[2]["audio"], ["English", "Telugu"])
        self.assertIn("#EXTVLCOPT:audio-language=tel,te,Telugu\n", telugu.playlist("#EXTM3U", selected))


if __name__ == "__main__":
    unittest.main()
