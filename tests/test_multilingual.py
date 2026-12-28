"""Test direct audio groups, separate broadcasts and the published route map."""

import gzip
import hashlib
import io
import json
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / ".github/scripts"))
import multilingual as m
from validate_playlists import validate_collections


MASTER = """#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="main",NAME="English, stereo",LANGUAGE="en-GB",URI="english.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="main",NAME="Telugu",LANGUAGE="eng",URI="second.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="main",NAME="Hindi",LANGUAGE="hin",URI="hindi.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="main",NAME="Commentary",LANGUAGE="und",URI="comment.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="other",NAME="తెలుగు",LANGUAGE="te-IN",URI="te.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=23456,AUDIO="main"
v.m3u8
"""
URL = "https://cdn.example/live/master.m3u8"


class Languages(unittest.TestCase):
    def test_native_multilingual_routes_and_https_separation(self):
        streams = [dict(url=url, audio=labels, height=height, source="iptv-org Global Master")
                   for (url, labels), height in zip(m.NATIVE_AUDIO.items(), (1080, 576))]
        row = dict(id="discovery", name="Discovery Channel India", country="IN",
                   tvg="DiscoveryChannel.in@HD", streams=streams)
        tested = {row["id"]: [0, 1]}
        special = {"telugu_tested": {"routes": tested}, "all": {"url": "https://example.org/all.m3u"}}
        data = {"stations": {}, "special": special}
        masters = {}
        for stream, codes in zip(streams, ["eng hin tam tel", "hin eng ben tel"]):
            masters[stream["url"]] = "#EXTM3U\n" + "".join(
                f'#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac",LANGUAGE="{tag}",URI="tracks-a{i}/mono.m3u8"\n'
                for i, tag in enumerate(codes.split(), 1)) + (
                '#EXT-X-STREAM-INF:BANDWIDTH=2900000,AUDIO="aac"\ntracks-v1a1/mono.m3u8\n')

        def manifest(url, **kwargs):
            self.assertTrue(kwargs["native"])
            return url, masters[url]

        with patch.object(m, "manifest", side_effect=manifest), patch.object(m, "sample", return_value=True) as sample:
            collections = m.select([row], set())
            m.add_native([row], special, collections)
            self.assertEqual(sample.call_count, 5)
            for group in ("documentaries", "multilingual"):
                self.assertEqual(collections[group + "_tested"], [])
                self.assertEqual(collections[group + "_native"], [(row, 0, streams[0]["audio"])])
            sample.side_effect = lambda url, *a, **kw: "/DISCOVERY_HD/tracks-a4/" not in url
            self.assertEqual(m.native_audio([row], tested), [(row, 1, streams[1]["audio"])])
            self.assertEqual(m.native_audio([row], {"discovery": [0]}), [])
            sample.side_effect = None
            hd = streams[0]["url"]
            original = masters[hd]
            for bad in [original.replace('LANGUAGE="tel"', 'NAME="Telugu"'),
                        original.replace("tracks-a4", "http://other.example/tracks-a4"),
                        original.replace("tracks-a4", "tracks-a2")]:
                masters[hd] = bad
                self.assertEqual(m.native_audio([row], {"discovery": [0]}), [])

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "special").mkdir()
            (root / "all.m3u").write_text("#EXTM3U\n")
            m.write(root, data, [row], collections, None)
            validate_collections(root, data, [row])
            tested["discovery"] = [1]
            with self.assertRaisesRegex(ValueError, "invalid direct stream"):
                validate_collections(root, data, [row])
            tested["discovery"] = [0, 1]
            streams[0]["url"] += "?redirect=1"
            with self.assertRaisesRegex(ValueError, "invalid direct stream"):
                validate_collections(root, data, [row])

    def test_http_sample_rejects_external_segments_and_unlisted_masters(self):
        url = next(iter(m.NATIVE_AUDIO))
        with patch.object(m, "build_opener") as opener:
            for bad in (url+"?token=test", url.replace("index", "other"), url.replace(":8096", ":8000")):
                self.assertIsNone(m.manifest(bad, native=True))
            for segment in ("../chunk.ts", "http://other.test/1.ts", "file:///1.ts"):
                with patch.object(m, "manifest", return_value=(url, "#EXTM3U\n#EXTINF:4,\n"+segment)):
                    self.assertFalse(m.sample(url, "a", native=True))
            opener.assert_not_called()

    def test_labels_belong_to_one_video_group(self):
        variants = list(m.variants(URL, MASTER))
        self.assertEqual(variants, [("https://cdn.example/live/v.m3u8", {
            "English": "https://cdn.example/live/english.m3u8",
            "Hindi": "https://cdn.example/live/hindi.m3u8",
        })])
        for change in (MASTER.replace("hin", "eng"), MASTER.replace("hindi.m3u8", "english.m3u8"),
                       MASTER.replace('AUDIO="main"', 'AUDIO="other"')):
            self.assertEqual(list(m.variants(URL, change)), [])

    def test_decode_under_the_selected_label(self):
        master = MASTER.replace('GROUP-ID="other"', 'GROUP-ID="main"')
        with patch.object(m, "sample", side_effect=lambda u, k: not u.endswith("/te.m3u8")):
            self.assertEqual(m.verify_audio((URL, master), time.monotonic()+2), ["Hindi", "English"])
        with patch.object(m, "sample", side_effect=lambda u, k: k == "a"):
            self.assertFalse(m.verify_audio((URL, master), time.monotonic()+2))
        with patch.object(m, "sample", side_effect=lambda u, k: k == "v" or u.endswith("/english.m3u8")):
            self.assertFalse(m.verify_audio((URL, master), time.monotonic()+2))

    def test_single_audio_group_is_a_documentary_not_a_language_switch(self):
        master = (URL, MASTER.replace('AUDIO="main"', 'AUDIO="other"'))
        with patch.object(m, "sample", return_value=True) as decode:
            self.assertEqual(m.verify_audio(master, time.monotonic()+2), [])
            self.assertEqual(m.documentary_audio(master, time.monotonic()+2), ["Telugu"])
        self.assertEqual([call.args for call in decode.call_args_list],
                         [("https://cdn.example/live/v.m3u8", "v"), ("https://cdn.example/live/te.m3u8", "a")])
        with patch.object(m, "sample", side_effect=[True, False]):
            self.assertEqual(m.documentary_audio(master, time.monotonic()+2), [])

    def test_public_masters(self):
        self.assertTrue(m.public(URL))
        for url in ["https://localhost/live", "https://127.0.0.1/live", "https://user@cdn.example/file",
                    "https://jmp2.uk/redirect", URL+"?hdnts=exp=1", URL+"?token=secret", URL+"\nother",
                    "http://cdn.example/live", URL+"?%74oken=secret", "https://test.local./live",
                    URL+"?X-Amz-Signature=secret"]:
            self.assertFalse(m.public(url))

    def test_manifest_requires_clear_live_hls(self):
        for content in [b"<!doctype html>", b"#EXTM3U\n#EXT-X-SESSION-KEY:METHOD=SAMPLE-AES",
                        b"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128", b"#EXTM3U\n#EXT-X-ENDLIST",
                        b"#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD", b"#EXTM3U\n" + b"x" * 262144]:
            with patch.object(m, "build_opener") as opener:
                response = io.BytesIO(content)
                response.url = URL
                opener.return_value.open.return_value = response
                self.assertIsNone(m.manifest(URL))
        with patch.object(m, "build_opener") as opener:
            clear = "#EXTM3U\r\n#EXT-X-KEY:METHOD=NONE\r\n#EXTINF:6,\r\nvideo.ts\r\n"
            response = io.BytesIO(clear.encode())
            response.url = URL
            opener.return_value.open.return_value = response
            self.assertEqual(m.manifest(URL), (URL, clear))

    def test_silence_and_frozen_frames(self):
        def check(kind, output):
            with patch.object(m, "manifest", return_value=(URL, "#EXTM3U\n#EXTINF:4,\nchunk.ts")), \
                    patch.object(m.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, output)):
                return m.sample(URL, kind)

        self.assertFalse(check("a", b"\0\0" * 48000))
        self.assertFalse(check("a", b"\0\0\x40\0" * 12))
        self.assertTrue(check("a", b"\0\0\x40\0" * 24000))
        frozen = b"".join(f"0, {i}, {i}, 1, 100, 0xabcd\n".encode() for i in range(12))
        self.assertFalse(check("v", frozen))
        self.assertTrue(check("v", frozen.replace(b"abcd", b"1234", 1)))

    def test_muxed_rendition_and_separate_tracks(self):
        master = MASTER + "#EXT-X-STREAM-INF:BANDWIDTH=8877\nhd.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2000\nsd.m3u8\n"
        url = "https://cdn.example/live/sd.m3u8"
        with patch.object(m, "manifest", return_value=(url, "#EXTM3U\n#EXTINF:4,\nchunk.ts")) as manifest, \
                patch.object(m.telugu, "check", return_value=True) as decode:
            self.assertTrue(m.verify_program((URL, master)))
            manifest.assert_called_once_with(url)
            decode.assert_called_once_with({"url": url}, https_only=True)

    def test_edition_is_not_a_dub(self):
        svbc = {"tvg": "SVBC.in@SD", "name": "SVBC"}
        self.assertEqual(m.edition(svbc, "https://player.mslivestream.net/telugu/master.m3u8"), ("SVBC", "Telugu"))
        self.assertIsNone(m.edition(svbc, URL))

    def test_edition_on_later_mirror_precedes_directory_scan(self):
        feed = "https://live.france24.com/hls/F24_FR_HI_HLS/master_2300.m3u8"
        french = dict(id="fr", name="France 24 French", tvg="France24.fr@French", language="French",
                      country="FR", streams=[{"url": URL + str(i)} for i in range(4)] + [{"url": feed}])
        other = dict(id="a", name="Example", tvg="Other", language="English", country="GB",
                     streams=[{"url": URL}])
        with patch.object(m, "ThreadPoolExecutor") as pool:
            pool.return_value.__enter__.return_value.map.side_effect = map
            with patch.object(m, "manifest", return_value=None) as fetch:
                m.select([other, french], {URL})
        self.assertEqual([call.args[0] for call in fetch.call_args_list], [feed, URL])

    def test_documentaries_prefer_switchable_audio(self):
        row = dict(id="a", tvg="DiscoveryChannelLatinAmerica.us", name="Discovery Channel Latin America",
                   language="Spanish", country="US", streams=[{"url": URL}, {"url": URL.replace("master", "other")}])
        with patch.object(m, "manifest", side_effect=lambda url: (url, MASTER)), \
                patch.object(m, "verify_audio", side_effect=lambda master, _: [] if master[0] == URL
                             else ["English", "Spanish"]), patch.object(m, "verify_program", return_value=True):
            result = m.select([row], set())
        self.assertEqual(result["documentaries_tested"], [(row, 1, ["English", "Spanish"])])
        self.assertEqual(result["multilingual_tested"], result["documentaries_tested"])

    def test_history_editions_use_the_language_probed_on_each_rendition(self):
        root = "https://cdn.amagi.tv/"
        row = dict(id="history", tvg="HistoryTV18.in@HD", name="History TV18 HD",
                   language="English", country="IN",
                   streams=[{"url": root + "one.m3u8"}, {"url": root + "two.m3u8"}])

        def manifest(url):
            if url.endswith("-low.m3u8"):
                return url, "#EXTM3U\n#EXTINF:6,\nchunk.ts\n"
            return url, f"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2000\n{url[:-5]}-low.m3u8\n"

        feeds = {root + "one-low.m3u8": "English", root + "two-low.m3u8": "Hindi"}
        with patch.object(m, "manifest", side_effect=manifest), \
                patch.object(m, "history_language", side_effect=feeds.get):
            result = m.select([row], set())
        self.assertEqual(result["multilingual_tested"], [])
        self.assertEqual(result["editions_tested"], [(row, 0, ["English"]), (row, 1, ["Hindi"])])
        self.assertEqual([s["audio"] for s in row["streams"]], [["English"], ["Hindi"]])

    def test_route_specific_export(self):
        station = {"id": "a", "name": "News", "streams": [
            {"url": URL+"?english", "audio": ["English"]},
            {"url": URL+"?hindi", "audio": ["Hindi"]},
            {"url": URL, "audio": ["Hindi", "English"]},
        ]}
        data = {"stations": {}, "special": {"all": {"url": "https://example.org/all.m3u"}}}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "special").mkdir()
            (root / "all.m3u").write_text("#EXTM3U\n")
            m.write(root, data, [station], {
                "multilingual_tested": [(station, 2, ["Hindi", "English"])],
                "editions_tested": [(station, 0, ["English"]), (station, 1, ["Hindi"])],
                "documentaries_tested": [],
            }, None)
            bundle = (root / "channels.json.gz").read_bytes()
            self.assertEqual(data["stations"]["sha256"], hashlib.sha256(bundle).hexdigest())
            validate_collections(root, data, json.loads(gzip.decompress(bundle)))
            path = root / "special/editions_tested.m3u"
            m3u = path.read_text()
            path.write_text(m3u.replace('tvg-language="English"', 'tvg-language="Telugu"'))
            with self.assertRaisesRegex(ValueError, "M3U language mismatch"):
                validate_collections(root, data, [station])
            path.write_text(m3u)
            data["special"]["multilingual_tested"]["routes"]["a"] = [1]
            with self.assertRaisesRegex(ValueError, "switchable"):
                validate_collections(root, data, [station])

    def test_native_feeds_require_exact_route_decoded_picture_and_label(self):
        stream = dict(url="http://maxotts.maxdigitaltv.com/x-media/C59/master.m3u8",
                      source="Max Digital TV Nepal", height=0)
        row = dict(id="sony", name="SONY BBC EARTH HD", streams=[stream])
        for url in (stream["url"] + "?token=abc", stream["url"].replace("/C59/", "/C99/")):
            self.assertFalse(m.native_feed(row, dict(stream, url=url)))
        probe = {"streams": [{"codec_type": "video", "height": 1080}, {"codec_type": "audio", "tags": {}}]}
        with patch.object(m.subprocess, "run") as run, patch.object(m.telugu, "check") as decode:
            run.return_value.stdout = json.dumps(probe)
            self.assertEqual(m.native_documentaries([row], []), [])
            decode.assert_not_called()
            probe["streams"][1]["tags"]["language"] = "eng"
            run.return_value.stdout = json.dumps(probe)
            decode.return_value = None
            self.assertEqual(m.native_documentaries([row], []), [])
            decode.return_value = (1, set())
            result = m.native_documentaries([row], [])
        self.assertEqual(result, [(row, 0, ["English"])])
        self.assertEqual(stream["height"], 1080)
        self.assertEqual(stream["audio"], ["English"])
        self.assertEqual(row["language"], "English")
        data = {"stations": {}, "special": {"all": {"url": "https://example.org/all.m3u"}}}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "special").mkdir()
            (root / "all.m3u").write_text("#EXTM3U\n")
            m.write(root, data, [row], {key:result if key=="documentaries_native" else []
                                       for key in m.COLLECTIONS}, None)
            validate_collections(root, data, [row])
            stream["url"] = "http://example.org/master.m3u8"
            with self.assertRaisesRegex(ValueError, "invalid direct stream"):
                validate_collections(root, data, [row])


if __name__ == "__main__":
    unittest.main()
