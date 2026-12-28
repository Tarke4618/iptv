"""Verify direct HLS language choices against the exact published station bundle."""

import argparse
import array
import gzip
import hashlib
import json
import re
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from http.client import HTTPException
from pathlib import Path
from urllib.parse import urljoin, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

import telugu
from telugu import public


COLLECTIONS = {
    "multilingual_tested": "Multi-audio · Playback tested",
    "multilingual_native": "Multi-audio · Native players",
    "editions_tested": "Language editions · Playback tested",
    "documentaries_tested": "Documentaries · Playback tested",
    "documentaries_native": "Documentaries · Native players",
}
DOCUMENTARY = re.compile(
    r"^(?:(?:sony )?bbc earth|history tv18(?: hd)?|national geographic|nat geo predators|"
    r"discovery(?: (?:channel(?: india)?|science|turbo|world))?|animal planet|history(?: 2)? latin america|"
    r"wild ?earth|real wild|pbs nature|cgtn documentary|mythbusters|science is amazing)"
    r"(?: latin america)?(?: hd)?$", re.I)
ATTR = re.compile(r'(?:^|,)\s*([\w-]+)=("[^"]*"|[^,]*)')


def language(tag):
    if telugu.TELUGU.match(tag):
        return "Telugu"
    return telugu.AUDIO_LANGUAGES.get(re.split(r"[-_ (]", tag.strip().casefold())[0])


class PublicRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not public(newurl):
            return None
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def manifest(url, *, native=False):
    allowed = (url in NATIVE_AUDIO or NATIVE_RENDITION.fullmatch(url)) if native else public(url)
    if not allowed:
        return None
    request = Request(url, headers={"User-Agent": "Mozilla/5.0"})
    with build_opener(NoRedirect if native else PublicRedirect).open(request, timeout=6) as response:
        raw = response.read(256 * 1024 + 1)
        if len(raw) > 256 * 1024 or (response.url != url if native else not public(response.url)):
            return None
        text = raw.decode("utf-8-sig")
        # A METHOD=NONE tag explicitly marks the following segments as clear.
        if not text.startswith("#EXTM3U") or re.search(
                r"#EXT-X-(?:SESSION-KEY:|KEY:(?!METHOD=NONE\s*$)|ENDLIST|PLAYLIST-TYPE:VOD)", text, re.M):
            return None
        return response.url, text


def variants(base, text, multi_only=True, *, require_language=False):
    """A language is switchable only inside the video variant's own AUDIO group."""
    groups, videos = {}, []
    lines = [s.strip() for s in text.splitlines() if s.strip()]
    for i, line in enumerate(lines):
        key, _, value = line.partition(":")
        if key not in ("#EXT-X-MEDIA", "#EXT-X-STREAM-INF"):
            continue
        attrs = {k: v.strip('"') for k, v in ATTR.findall(value)}
        if key == "#EXT-X-MEDIA" and attrs.get("TYPE") == "AUDIO" and attrs.get("GROUP-ID"):
            group = groups.setdefault(attrs["GROUP-ID"], {})
            label = language(telugu.track_label({"language": attrs.get("LANGUAGE", ""),
                                                 "title": "" if require_language else attrs.get("NAME", "")})[1])
            if label and attrs.get("URI"):
                uri = urljoin(base, attrs["URI"])
                if uri not in group.values():
                    group.setdefault(label, uri)
        elif key == "#EXT-X-STREAM-INF" and i + 1 < len(lines) and not lines[i+1].startswith("#"):
            videos.append((int(attrs.get("BANDWIDTH", 0)), urljoin(base, lines[i+1]), attrs.get("AUDIO")))
    for _, url, group in sorted(videos, key=lambda v: v[0]):
        tracks = groups.get(group, {})
        if len(tracks) > 1 or not multi_only and (not group or tracks):
            yield url, tracks


def sample(url, kind, *, native=False):
    # Open the rendition directly. Opening a 30-language master for each
    # language makes FFmpeg fetch all 30 renditions on every attempt.
    try:
        media = manifest(url, native=True) if native else manifest(url)
        if not media or "#EXTINF:" not in media[1]:
            return False
        content = None
        source = ["-protocol_whitelist", "https,tls,tcp", "-rw_timeout", "5000000",
                  "-tls_verify", "1", "-user_agent", "Mozilla/5.0"]
        fmt, path = "hls", media[0]
        if native:
            # Fetch a bounded, same-directory TS segment ourselves. An HTTP
            # playlist must not direct FFmpeg to another host or a local file.
            segments = [s.strip() for s in media[1].splitlines() if s.strip() and not s.startswith("#")]
            if not segments or not all(re.fullmatch(r"(?:\d+/)*[\d-]+\.ts", s) for s in segments):
                return False
            request = Request(urljoin(url, segments[-1]), headers={"User-Agent": "Mozilla/5.0"})
            with build_opener(NoRedirect).open(request, timeout=8) as response:
                content = response.read(8 * 1024 * 1024 + 1)
            if not content or len(content) > 8 * 1024 * 1024:
                return False
            source, fmt, path = ["-protocol_whitelist", "pipe"], "mpegts", "pipe:0"
        options = (["-vf", "scale=64:36", "-fps_mode", "passthrough", "-f", "framecrc"]
                   if kind == "v" else ["-ac", "1", "-ar", "16000", "-f", "s16le"])
        result = subprocess.run([
            "ffmpeg", "-nostdin", "-v", "error", *source,
            "-analyzeduration", "1600000", "-probesize", "800000", "-threads", "1",
            "-f", fmt, "-i", path, "-map", f"0:{kind}:0", "-t", "4",
            "-threads", "1", "-filter_threads", "1", *options, "-",
        ], timeout=22, capture_output=True, input=content)
        if result.returncode:
            return False
        if kind == "v":
            frames = [line.split(b",") for line in result.stdout.splitlines()
                      if line.startswith(b"0,") and line.count(b",") >= 5]
            return len({f[2] for f in frames}) >= 10 and len({f[5] for f in frames}) > 1
        pcm = array.array("h", result.stdout)
        return len(pcm) >= 48000 and max(pcm) - min(pcm) > 32
    except (OSError, HTTPException, ValueError, subprocess.TimeoutExpired):
        return False


def verify_audio(master, deadline):
    for attempt, (video, tracks) in enumerate(variants(*master)):
        if attempt >= 2 or time.monotonic() >= deadline:
            break
        if not sample(video, "v"):
            continue
        checked = []
        # Give the most requested tracks a turn even on very large masters.
        for label in sorted(tracks, key=lambda name: (name != "Telugu", name != "Hindi", name != "English")):
            if time.monotonic() >= deadline or len(checked) >= 12:
                break
            if sample(tracks[label], "a"):
                checked.append(label)
        return checked if len(checked) >= 2 else []
    return []


def documentary_audio(master, deadline):
    # Some HD channels have a single external audio rendition. Opening every
    # video quality at once can take longer than the live window.
    for video, tracks in variants(*master, multi_only=False):
        if len(tracks) == 1 and time.monotonic() < deadline:
            label, audio = next(iter(tracks.items()))
            return [label] if sample(video, "v") and sample(audio, "a") else []
    return []


def program_url(master):
    # FAST masters can take longer to open than a live segment lasts. Decode
    # one complete muxed rendition when present and keep the adaptive URL.
    for url, tracks in variants(*master, multi_only=False):
        if not tracks:
            media = manifest(url)
            if not media or "#EXTINF:" not in media[1]:
                return None
            return media[0]
    return master[0]


def verify_program(master):
    url = program_url(master)
    return url and telugu.check({"url": url}, https_only=True)


def edition(row, url):
    # These networks publish distinct regional programmes. Never infer an
    # alternative audio track from a station name, country or directory.
    tvg = row["tvg"].split("@")[0].lower()
    host = urlsplit(url).hostname
    if host == "player.mslivestream.net" and tvg in {"svbc.in", "svbc2.in", "svbc3.in", "svbc4.in"}:
        return "SVBC", {"svbc.in": "Telugu", "svbc2.in": "Tamil", "svbc3.in": "Kannada", "svbc4.in": "Hindi"}[tvg]
    if host.endswith(".amagi.tv") and tvg.startswith("tv9") and tvg.endswith(".in"):
        label = {"tv9telugu": "Telugu", "tv9bangla": "Bengali", "tv9gujarati": "Gujarati",
                 "tv9marathi": "Marathi", "tv9kannada": "Kannada", "tv9bharatvarsh": "Hindi"}.get(tvg[:-3])
        if label:
            return "TV9", label
    if host == "live.france24.com" and tvg == "france24.fr" and "/master_2300.m3u8" in url:
        for code, label in (("EN", "English"), ("FR", "French"), ("AR", "Arabic"), ("ES", "Spanish")):
            if f"/F24_{code}_HI_HLS/" in url and row["tvg"].endswith("@" + label):
                return "France 24", label
    if tvg == "dw.de" and host.endswith(".akamaized.net") and url.endswith("/master.m3u8"):
        for number, label in (("102", "English"), ("103", "Arabic"), ("104", "Spanish"), ("110", "Russian")):
            if host == f"dwamdstream{number}.akamaized.net":
                return "DW", label
    return None


def history_language(url):
    # The directory has listed the Hindi edition as Telugu. Use only the
    # language on the actual audio stream, and map that same tag for decoding.
    options = ["-protocol_whitelist", "https,tls,tcp", "-rw_timeout", "5000000",
               "-tls_verify", "1", "-threads", "1", "-f", "hls", "-i", url]
    probe = subprocess.run(["ffprobe", "-v", "error", *options, "-select_streams", "a",
                            "-show_entries", "stream_tags=language", "-of", "json"],
                           timeout=16, capture_output=True)
    if probe.returncode:
        return None
    tags = {s.get("tags", {}).get("language") for s in json.loads(probe.stdout).get("streams", [])}
    if len(tags) != 1:
        return None
    tag = tags.pop()
    if not tag or not re.fullmatch(r"[a-zA-Z]{2,3}(?:-[a-zA-Z]{2})?", tag) or not language(tag):
        return None
    result = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", *options, "-map", "0:v:0",
                             "-map", f"0:p:0:a:m:language:{tag}", "-t", "4", "-threads", "1",
                             "-filter_threads", "1", "-vf", "scale=64:36", "-f", "framecrc", "-"],
                            timeout=24, capture_output=True)
    if not result.returncode and telugu.decoded(result.stdout):
        return language(tag)
    return None


def edition_order(row, label):
    # Prefer a single channel with several selectable feeds, so both editions
    # can be opened from one details panel even when numbered copies exist.
    return (row["name"].casefold() == "history tv18 hd", row["language"] == label,
            not re.match(r"^\d+ ", row["name"]))


def doc_order(entry):
    row, _, labels = entry
    return ("Telugu" in labels, len(labels) >= 2, row["language"] == "English", not re.match(r"^\d+ ", row["name"]),
            len(row["streams"]))


# These existing catalog entries serve clear HTTP and do not permit browser
# CORS. Keep them out of the HTTPS subscription. Only add them to the native
# version after both a decoder check and an unambiguous in-band audio tag.
NATIVE_FEEDS = {
    "SONY BBC EARTH HD": ("C59", "Sony BBC Earth HD"),
    "DISCOVERY SCIENCE": ("C90", "Discovery Science"),
    "DISCOVERY TURBO": ("C89", "Discovery Turbo"),
    "DISCOVERY WORLD HD": ("C91", "Discovery World HD"),
}

# Only consider these public directory routes after the Telugu checker
# has decoded that same route with its explicitly tagged Telugu track.
NATIVE_AUDIO = {
    "http://45.251.32.131:8096/DISCOVERY_HD/index.m3u8": ["English", "Hindi", "Tamil", "Telugu"],
    "http://45.251.32.131:8096/DISCOVERY_CHANNEL/index.m3u8": ["Bengali", "English", "Hindi", "Telugu"],
}
NATIVE_RENDITION = re.compile(
    r"http://45\.251\.32\.131:8096/DISCOVERY_(?:HD|CHANNEL)/tracks-(?:a[1-4]|v1a1)/mono\.m3u8")


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def native_audio_feed(row, stream):
    return (row.get("tvg", "").split("@")[0] == "DiscoveryChannel.in" and row.get("country") == "IN"
            and stream.get("source") == "iptv-org Global Master" and not stream.get("headers")
            and stream["url"] in NATIVE_AUDIO and stream.get("audio") == NATIVE_AUDIO[stream["url"]])


def native_audio(rows, tested):
    entries = []
    for row in rows:
        for i in tested.get(row["id"], []):
            stream = row["streams"][i]
            if not native_audio_feed(row, stream):
                continue
            url = stream["url"]
            try:
                master = manifest(url, native=True)
                if not master:
                    continue
                groups = list(variants(*master, require_language=True))
                if len(groups) != 1:
                    continue
                video, tracks = groups[0]
                if sorted(tracks) != stream["audio"] or not all(
                        u.startswith(url.rsplit("/", 1)[0] + "/") and NATIVE_RENDITION.fullmatch(u)
                        for u in [video, *tracks.values()]):
                    continue
                if sample(video, "v", native=True) and all(sample(u, "a", native=True) for u in tracks.values()):
                    entries.append((row, i, stream["audio"]))
                    print(row["name"], stream["height"], stream["audio"], flush=True)
                    break
            except (ValueError, OSError, HTTPException):
                continue
    return entries


def add_native(rows, special, collections):
    extra = native_audio(rows, special.get("telugu_tested", {}).get("routes", {}))
    for key, secure in (("multilingual", collections["multilingual_tested"]),
                        ("documentaries", native_documentaries(rows, collections["documentaries_tested"]))):
        included = {r["id"] for r, _, _ in secure}
        collections[key + "_native"] = [e for e in extra if e[0]["id"] not in included] + secure


def native_feed(row, stream):
    name = row["name"].upper()
    if name not in NATIVE_FEEDS or stream.get("headers"):
        return False
    channel, _ = NATIVE_FEEDS[name]
    return (stream.get("source") == "Max Digital TV Nepal"
            and stream["url"] == f"http://maxotts.maxdigitaltv.com/x-media/{channel}/master.m3u8")


def native_documentaries(rows, secure):
    entries = []
    included = {row["id"] for row, _, _ in secure}
    for row in rows:
        if row["id"] in included or row["name"].upper() not in NATIVE_FEEDS:
            continue
        for i, stream in enumerate(row["streams"]):
            if not native_feed(row, stream):
                continue
            try:
                probe = subprocess.run([
                    "ffprobe", "-v", "error", "-protocol_whitelist", "http,tcp",
                    "-rw_timeout", "5000000", "-f", "hls", "-i", stream["url"],
                    "-show_entries", "stream=codec_type,height:stream_tags=language", "-of", "json"
                ], timeout=16, capture_output=True, check=True)
                tracks = json.loads(probe.stdout)["streams"]
                audio = [t for t in tracks if t["codec_type"] == "audio"]
                if len(audio) != 1 or not (label := language(audio[0].get("tags", {}).get("language", ""))):
                    continue
                if telugu.has_telugu(stream) and label != "Telugu":
                    continue
                if not telugu.check(dict(stream, audio=[label])):
                    continue
            except (ValueError, OSError, KeyError, subprocess.SubprocessError):
                continue
            stream["audio"] = [label]
            stream["height"] = max((t.get("height", 0) for t in tracks), default=0) or stream["height"]
            if len(row["streams"]) == 1:
                row["language"] = label
            entries.append((row, i, [label]))
            print(row["name"], stream["height"], label, flush=True)
            break
    return entries + secure


def select(rows, hints, budget=360):
    deadline = time.monotonic() + budget
    candidates = []
    for row in rows:
        title = re.sub(r"^\d+ ", "", row["name"])
        requested = telugu.requested(row)
        for i, stream in enumerate(row["streams"]):
            url = stream["url"]
            if not public(url) or set(stream.get("headers", {})) - {"User-Agent"}:
                continue
            family = edition(row, url)
            history = title.casefold().startswith("history tv18") and urlsplit(url).hostname.endswith(".amagi.tv")
            doc = DOCUMENTARY.fullmatch(title) and (not urlsplit(url).query or title == "Nat Geo Predators")
            labels = {language(t) for t in stream.get("audio", [])} - {None}
            direct = stream.get("source") == "Multilingual live broadcasts"
            hinted = direct or requested or len(labels) >= 2 or url in hints or telugu.regional(row) or stream.get("probe_telugu")
            if family or history or doc or hinted:
                priority = (0 if history or "Telugu" in labels or "sansad" in title.lower()
                            else 1 if direct or title in {"Rally TV", "Silk Way", "NHK World Premium"}
                            else 2 if requested or doc or family or len(labels) >= 2 else 3)
                # A network's only matching edition may be a fourth or later
                # mirror. Check those curated masters before the broad scan.
                if doc and i >= 3 and not (family or history):
                    priority += 1
                candidates.append((priority, i, row, family, history, bool(doc), hinted))

    def check(item):
        _, i, row, family, history, doc, hinted = item
        url = row["streams"][i]["url"]
        try:
            if time.monotonic() >= deadline or not (master := manifest(url)):
                return None
            if hinted or doc or history:
                if audio := verify_audio(master, deadline):
                    if not telugu.has_telugu(row["streams"][i]) or "Telugu" in audio:
                        return audio, None
            if history:
                media = program_url(master)
                if media and time.monotonic() < deadline and (label := history_language(media)):
                    return [label], ("History TV18", label)
                return None
            if doc and (single := documentary_audio(master, deadline)):
                if not telugu.has_telugu(row["streams"][i]) or "Telugu" in single:
                    return single, None
            if (family or doc) and time.monotonic() < deadline and verify_program(master):
                return [], family
        except (ValueError, OSError, HTTPException, subprocess.TimeoutExpired):
            return None
        return None

    multi, docs, editions = {}, {}, {}
    candidates.sort(key=lambda c: (c[0], c[2]["language"] != "English" if c[5] else False, c[1]))
    with ThreadPoolExecutor(5) as pool:
        for item, result in zip(candidates, pool.map(check, candidates)):
            if not result:
                continue
            _, i, row, _, _, doc, _ = item
            labels, family = result
            key = row["id"]
            stream = row["streams"][i]
            if labels:
                stream["audio"] = labels
            if len(labels) >= 2:
                multi.setdefault(key, (row, i, labels))
            if family:
                group = editions.setdefault(family[0], {})
                old = group.get(family[1])
                if not old or edition_order(row, family[1]) > edition_order(old[0], family[1]):
                    group[family[1]] = row, i, [family[1]]
            if doc:
                name = re.sub(r"^\d+ | hd$", "", row["name"].casefold()).replace(" ", "")
                old = docs.get(name)
                entry = row, i, labels
                if not old or doc_order(entry) > doc_order(old):
                    docs[name] = entry
            print(row["name"], i, labels or family or "video + audio", flush=True)
    return {
        "multilingual_tested": list(multi.values()),
        "editions_tested": [entry for group in editions.values() if len(group) > 1 for entry in group.values()],
        "documentaries_tested": list(docs.values()),
    }


def write(root, data, rows, collections, readme):
    with (root / "all.m3u").open(encoding="utf-8") as source:
        header = source.readline().rstrip()
    stamp = datetime.now(timezone.utc).isoformat(timespec="seconds")
    base = data["special"]["all"]["url"].removesuffix("all.m3u")
    listings = ""
    for key, entries in collections.items():
        path = f"special/{key}.m3u"
        lines, routes, names, titles = [header], {}, {}, {}
        for row, i, labels in entries:
            routes.setdefault(row["id"], []).append(i)
            names.setdefault(row["id"], []).extend(labels)
            name = re.sub(r"^\d+ ", "", row["name"]).replace('"', "'").replace("\n", " ").replace("\r", " ")
            if key == "documentaries_native" and native_feed(row, row["streams"][i]):
                name = NATIVE_FEEDS[row["name"].upper()][1]
            if name != row["name"]:
                titles[row["id"]] = name
            langs = f' tvg-language="{";".join(labels)}"' if labels else ""
            suffix = f" · {', '.join(labels)}" if labels else ""
            lines.append(f'#EXTINF:-1{langs} group-title="{COLLECTIONS[key]}",{name}{suffix}')
            lines.append(row["streams"][i]["url"])
        (root / path).write_text("\n".join(lines) + "\n", encoding="utf-8")
        data["special"][key] = dict(title=COLLECTIONS[key], count=len(entries), path=path, url=base + path,
                                    checked_at=stamp, routes=routes, languages=names, titles=titles)
        if entries:
            listings += f"| {COLLECTIONS[key]} | {len(entries)} | [M3U]({base}{path}) | — |\n"
        print(COLLECTIONS[key], len(entries))
    data["audio_codes"] = {lang: telugu.LANGUAGE_CODES[lang].split() for lang in sorted({
        tag for key in COLLECTIONS for tags in data["special"].get(key, {}).get("languages", {}).values()
        for tag in tags})}
    bundle = gzip.compress(json.dumps(rows, ensure_ascii=False, separators=(",", ":")).encode(), mtime=0)
    (root / "channels.json.gz").write_bytes(bundle)
    data["stations"].update(bytes=len(bundle), sha256=hashlib.sha256(bundle).hexdigest())
    (root / "index.json").write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    if readme:
        text = readme.read_text(encoding="utf-8")
        for title in (COLLECTIONS[key] for key in collections):
            text = re.sub(r"^\| " + re.escape(title) + r" \|.*\n", "", text, flags=re.M)
        readme.write_text(text.replace("\n\n## Source Statistics", f"\n{listings}\n## Source Statistics"), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path("playlists"))
    parser.add_argument("--readme", type=Path)
    args = parser.parse_args()
    index = args.root / "index.json"
    data = json.loads(index.read_bytes())
    bundle = (args.root / "channels.json.gz").read_bytes()
    if not data["verified"] or hashlib.sha256(bundle).hexdigest() != data["stations"]["sha256"]:
        raise ValueError("Need a matching, verified station catalog")
    rows = json.loads(gzip.decompress(bundle))
    hints = set((args.root / "special/multi_audio.m3u").read_text(encoding="utf-8").splitlines())
    result = select(rows, hints)
    add_native(rows, data["special"], result)
    if json.loads(index.read_bytes()) != data:
        raise ValueError("Library changed during testing; please retry")
    write(args.root, data, rows, result, args.readme)
