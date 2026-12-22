"""Decode a short sample of each Telugu route and export one playable URL per station."""

import argparse
import gzip
import hashlib
import json
import re
import subprocess
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from pathlib import Path
from threading import Lock
from urllib.parse import parse_qsl, quote, urlencode, urlsplit


# Probe regional editions even on legacy catalogs without HLS track metadata.
# These names are discovery hints only. For example, there are History TV18
# streams in Telugu directories that actually carry only English and Hindi.
REGIONAL = re.compile(
    r"\b(?:(?:sony\s*)?bbc\s*earth|history\s*(?:tv\s*(?:18)?|18)|discovery|nat(?:ional)?\s*geo(?:graphic)?|"
    r"animal\s*planet|sony\s*(?:pix|yay|ten)|cartoon\s*network|pogo|disney|nick(?:elodeon)?|"
    r"sonic|(?:super\s*)?hungama|epic\s*kids|bal\s*bharat|gubbare|dd\s*sports|star\s*sports|sansad\s*tv)\b",
    re.I,
)
TELUGU = re.compile(r"^(?:telugu|తెలుగు|tel|te)(?:$|[-_ (])", re.I)
FACTUAL = re.compile(r"docu|wild|science|earth|travel|explor|epic|factual|nature|outdoor|animal|adventure|history|infotainment|^TLC\b", re.I)
REQUESTED = re.compile(
    r"\b(?:(?:sony[\W_]*)?bbc[\W_]*earth|history[\W_]*(?:tv[\W_]*)?18|"
    r"discovery(?:[\W_]*(?:channel|science|turbo|world))?|nat(?:ional)?[\W_]*geo(?:graphic)?|ngc)"
    r"(?:hd|sd|telugu)?\b", re.I)
TEMPORARY = {"token", "auth", "sig", "key", "hdnts", "hdnea", "exp", "expires", "expiry",
             "signature", "policy", "cookie", "password", "x-amz-credential", "x-amz-signature", "x-amz-expires"}
# Never count a rendition label such as "Stereo" or "Audio 2" as a language.
LANGUAGE_CODES = {
        "Yoruba": "yo yor", "Hausa": "ha hau", "Swahili": "sw swa", "Twi": "tw twi",
        "Indonesian": "id ind",
        "Telugu": "te tel", "Russian": "ru rus", "Turkish": "tr tur", "Italian": "it ita",
        "Kazakh": "kk kaz", "Kyrgyz": "ky kir", "Uzbek": "uz uzb", "Ukrainian": "uk ukr",
        "Dutch": "nl nld dut", "Finnish": "fi fin", "Swedish": "sv swe", "Irish": "ga gle",
        "Danish": "da dan", "Catalan": "ca cat", "Polish": "pl pol", "Greek": "el ell gre",
        "Chinese": "zh zho chi cmn", "Korean": "ko kor", "Czech": "cs ces cze",
        "Hungarian": "hu hun", "Romanian": "ro ron rum", "Croatian": "hr hrv",
        "Bulgarian": "bg bul", "Lithuanian": "lt lit", "Maltese": "mt mlt",
        "Estonian": "et est", "Latvian": "lv lav", "Slovak": "sk slk slo", "Slovenian": "sl slv",
        "English": "en eng", "Hindi": "hi hin", "Tamil": "ta tam", "Kannada": "kn kan",
        "Malayalam": "ml mal", "Marathi": "mr mar", "Urdu": "ur urd", "Bengali": "bn ben bangla",
        "Gujarati": "gu guj", "Punjabi": "pa pan", "Odia": "or ori ory", "Assamese": "as asm",
        "Nepali": "ne nep", "Sinhala": "si sin", "Spanish": "es spa", "French": "fr fra fre",
        "German": "de deu ger", "Arabic": "ar ara", "Portuguese": "pt por", "Japanese": "ja jpn",
}
AUDIO_LANGUAGES = {
    alias: name for name, codes in LANGUAGE_CODES.items() for alias in [name.casefold(), *codes.split()]
}


def has_telugu(stream):
    return any(TELUGU.match(tag.strip()) for tag in stream.get("audio", []))


def regional(row):
    return (row["country"] in {"IN", "India", "NP", "BD", "LK", "BT", "PK"}
            and REGIONAL.search(row["name"]) is not None)


def requested(row):
    # Country in a directory can be that of the parent network or distributor.
    # Include aliases and guide IDs, but require track evidence for every dub.
    return any(REQUESTED.search(name) for name in (row["name"], row.get("tvg", ""), *row.get("aliases", [])))


def usable(url):
    link = urlsplit(url)
    if link.scheme not in ("http", "https") or not link.hostname or link.username is not None:
        return False
    # Some feeds retain a URL with a past expiry even when the CDN still
    # serves the entry manifest. Don't publish links due to expire this cycle.
    for key, value in parse_qsl(link.query):
        if key.lower() in ("hdnts", "hdnea"):
            value = next((v[4:] for v in value.split("~") if v.startswith("exp=")), "")
        elif key.lower() not in ("exp", "expires", "expiry"):
            continue
        if re.fullmatch(r"\d{10}", value) and int(value) <= time.time() + 12 * 3600:
            return False
    return True


def public(url):
    """Only stable HTTPS broadcasts for the international directory search."""
    if re.search(r"[\s\0]", url):
        return False
    try:
        link = urlsplit(url)
        host = (link.hostname or "").rstrip(".")
        return (usable(url) and link.scheme == "https" and host != "jmp2.uk" and not link.fragment
                and "." in host and not host.endswith((".local", ".localhost"))
                and host.split(".")[-1].isalpha()
                and not any(key.casefold() in TEMPORARY for key, _ in parse_qsl(link.query, keep_blank_values=True)))
    except ValueError:
        return False


def playback_headers(stream):
    headers = dict(stream.get("headers", {}))
    if "User-Agent" in headers:
        # A few older feeds included the VLC option itself in its value.
        headers["User-Agent"] = headers["User-Agent"].removeprefix("#EXTVLCOPT:http-user-agent=")
    return headers


def decoded(output):
    # framecrc reports packets *after* decoding. FFmpeg can exit successfully
    # with just audio, or with a single, frozen picture and a running clock.
    video, audio, pictures, sound = set(), set(), set(), set()
    for line in output.splitlines():
        if line.startswith((b"0,", b"1,")):
            stream, _, pts, _, _, checksum, *_ = line.split(b",")
            if stream == b"0":
                video.add(pts)
                pictures.add(checksum)
            else:
                audio.add(pts)
                sound.add(checksum)
    return len(video) >= 10 and len(audio) >= 10 and len(pictures) > 1 and len(sound) > 1


def telugu_tracks(options):
    result = subprocess.run([
        "ffprobe", "-v", "error", *options, "-show_entries",
        "program=program_id:program_stream=index,codec_type:stream=index,codec_type:stream_tags=language,title,comment",
        "-of", "json",
    ], timeout=12, capture_output=True)
    if result.returncode:
        return None
    return telugu_program(json.loads(result.stdout))


def telugu_program(probe):
    # Separate HLS variants may carry different audio groups. Only pair video
    # with its own audio and ignore renditions orphaned by the manifest.
    streams = probe.get("streams", [])
    audio = {s["index"]: track_label(s.get("tags", {})) for s in streams if s.get("codec_type") == "audio"}
    for program in probe.get("programs") or [{"streams": streams}]:
        group = program.get("streams", [])
        if not any(s.get("codec_type") == "video" for s in group):
            continue
        tags = [audio[s["index"]] for s in group if s["index"] in audio]
        match = next(((key, value) for key, value in tags if TELUGU.match(value.strip())), None)
        if not match:
            continue
        languages = {"Telugu"}
        for _, value in tags:
            if language := AUDIO_LANGUAGES.get(re.split(r"[-_ (]", value.strip().casefold())[0]):
                languages.add(language)
        # Rematch the tag at decode time: indices may move on a live stream.
        source = f'0:p:{program["program_id"]}' if "program_id" in program else "0"
        return f"{source}:v:0", f"{source}:a:m:{match[0]}:{match[1]}", languages
    return None


def track_label(tags):
    # FFmpeg exposes the HLS NAME as comment, and in-band TS languages
    # as an ISO code. An explicit language wins over a conflicting label.
    key = "language"
    if tags.get(key, "").lower() in {"", "und", "unknown"}:
        key = "title" if tags.get("title") else "comment"
    return key, tags.get(key, "")


def check(stream, require_track=False, *, https_only=False):
    url, headers = stream["url"], playback_headers(stream)
    if (not usable(url) or headers.keys() - {"User-Agent", "Referer", "Origin"}
            or any(re.search(r"[\r\n\0]", value) for value in (url, *headers.values()))):
        return None
    protocols = "https,tls,tcp" if https_only else "http,https,tcp,tls,crypto"
    options = ["-protocol_whitelist", protocols, "-rw_timeout", "5000000",
               "-user_agent", headers.get("User-Agent", "Mozilla/5.0")]
    if url.startswith("https:"):
        options += ["-tls_verify", "1"]
    if "Referer" in headers:
        options += ["-referer", headers["Referer"]]
    if "Origin" in headers:
        options += ["-headers", f"Origin: {headers['Origin']}\r\n"]
    options += ["-analyzeduration", "1600000", "-probesize", "800000", "-threads", "1", "-f", "hls", "-i", url]
    video, audio, languages = "0:v:0", "0:a:0", set()
    try:
        if require_track or has_telugu(stream) or len(set(stream.get("audio", []))) > 1:
            tracks = telugu_tracks(options)
            if not tracks:
                return None
            video, audio, languages = tracks
        start = time.monotonic()
        result = subprocess.run([
            "ffmpeg", "-nostdin", "-v", "error", *options, "-map", video, "-map", audio,
            "-t", "4", "-threads", "1", "-filter_threads", "1", "-vf", "scale=64:36",
            "-fps_mode", "passthrough", "-f", "framecrc", "-",
        ], timeout=16, capture_output=True)
    except subprocess.TimeoutExpired:
        return None
    if result.returncode == 0 and decoded(result.stdout):
        return time.monotonic() - start, languages
    # Only a failure connecting to the entry host is host-wide evidence.
    # A missing segment, HTTP denial or decode error affects this route only.
    host = urlsplit(url).hostname.encode()
    if b"Connection to tcp://" + host + b":" in result.stderr and b"Connection timed out" in result.stderr:
        raise ConnectionError
    return None


def title(row):
    name = row["name"]
    # Legacy bundles matched "T News" within "DAT News", "Gujarat First
    # News" and Brazilian entertainment listings.
    source = row["streams"][0]["source"]
    if source == "APSATTV LG Channels India":
        name = re.sub(r"^\d{3} ", "", name)
    elif source in {"YuppTV FAST", "Ashoka Digital India"} and row["tvg"].isdigit():
        name = name.removeprefix(row["tvg"] + " ")
    # TDTChannels' "etv" is the Catalan station, unrelated to ETV Telugu.
    if (row["category"].startswith("BR |") or source == "APSATTV: brlg.m3u"
            or row["tvg"] == "Xarxa_ETV.TV"
            or name.casefold() in {"dat news", "gujarat first news"}
            or name in {"SVBC 2", "SVBC 3", "SVBC 4"}):
        return ""
    return {
        "6TV": "6 TV Telugu",
        "ABN Andhra Jyothi": "ABN Andhra Jyoti",
        "ABN Andhrajyothy": "ABN Andhra Jyoti",
        "DD Sapthagiri": "DD Saptagiri",
        "Mahaa Bhakthi": "Mahaa Bhakti",
        "Mahaa Maxx": "Mahaa Max",
        "SVBC Sri Venkateswara Bhakti Channel": "SVBC",
        "TeluguOne TV": "Telugu One",
    }.get(name, name)


def select(rows, budget=720):
    deadline = time.monotonic() + budget
    candidates, documentaries = [], []
    for row in rows:
        if not title(row):
            continue
        target = requested(row)
        priority = row["language"] == "Telugu" or regional(row)
        factual = row["country"] in {"IN", "India", "NP", "BD", "LK"} and FACTUAL.search(
            f'{row["name"]} {row["category"]}')
        for i, stream in enumerate(row["streams"]):
            if (priority or has_telugu(stream) or stream.get("probe_telugu")
                    or target and not stream.get("headers") and public(stream["url"])):
                candidates.append((row, i, stream))
            elif factual:
                documentaries.append((row, i, stream))
    # Check stations before extra mirrors and give declared Telugu audio an
    # early turn even when a large library exhausts the verification window.
    candidates.sort(key=lambda item: (not has_telugu(item[2]), not requested(item[0]), item[1]))
    passed = {}
    observed = {}
    timeouts = Counter()
    lock = Lock()

    def probe(item):
        row, _, stream = item
        host = urlsplit(stream["url"]).hostname
        with lock:
            if timeouts[host] >= 3 or time.monotonic() >= deadline:
                return None
        dedicated = row["language"] == "Telugu" and not requested(row) and not stream.get("probe_telugu") and (
            not regional(row) or re.search(r"\bTelugu\b|తెలుగు", row["name"], re.I))
        try:
            result = check(stream, require_track=not dedicated,
                           https_only=requested(row) and public(stream["url"]))
        except ConnectionError:
            with lock:
                timeouts[host] += 1
            return None
        if result is not None:
            with lock:
                timeouts[host] = 0
        return result

    def batch(items, workers):
        with ThreadPoolExecutor(workers) as pool:
            for n, ((row, i, stream), result) in enumerate(zip(items, pool.map(probe, items)), 1):
                if n % 50 == 0 or n == len(items):
                    print(f"Checked {n}/{len(items)} Telugu candidates", flush=True)
                if result is not None:
                    elapsed, languages = result
                    if languages:
                        observed[row["id"], i] = sorted(languages)
                    # The sample time includes all four seconds of decoding
                    # and isn't a startup measurement. Prefer HD among quick starts.
                    rank = (not stream["url"].startswith("https:"), elapsed >= 7,
                            -min(720, stream["height"]), int(elapsed), -stream["height"], i)
                    passed.setdefault(row["id"], []).append(rank)

    batch(candidates, 4)
    # Live windows can open mid-keyframe or during a silent transition.
    # Give missing stations a second sample with less network contention.
    covered = {title(row).casefold() for row in rows if row["id"] in passed}
    batch([item for item in candidates if title(item[0]).casefold() not in covered
           and (item[0]["language"] == "Telugu" or has_telugu(item[2]))], 2)
    # Use remaining time for in-band audio on other factual channels. Don't
    # let this wider search displace retries for confirmed Telugu stations.
    batch(documentaries, 3)
    matches = sorted({title(row) for row in rows if requested(row) and row["id"] in passed})
    print("Requested documentary channels with decoded Telugu:", matches or "none", flush=True)
    if time.monotonic() >= deadline:
        print("Telugu time budget reached. Only completed decodes will be included.")
    chosen = {}
    for row in rows:
        routes = passed.get(row["id"])
        if not routes:
            continue
        for rank in routes:
            i = rank[-1]
            if tags := observed.get((row["id"], i)):
                row["streams"][i]["audio"] = tags
        name = title(row)
        key = name.casefold()
        old = chosen.get(key)
        if not old or (len(routes), row["name"] == name) > (len(old[1]), old[0]["name"] == name):
            chosen[key] = row, [rank[-1] for rank in sorted(routes)]
    print(f"Telugu: {sum(map(len, passed.values()))} routes decoded from {len(candidates)+len(documentaries)} candidates; "
          f"{len(chosen)} distinct channel names")
    return sorted(chosen.values(), key=lambda item: title(item[0]).casefold())


def playlist(header, selected):
    def clean(value):
        return value.replace('"', "'").replace("\n", " ").replace("\r", " ")

    lines = [header]
    for row, indices in selected:
        stream = row["streams"][indices[0]]
        name = clean(title(row))
        group = clean(row["category"] or "Telugu")
        lines.append(f'#EXTINF:-1 tvg-id="{clean(row["tvg"])}" tvg-name="{name}" '
                     f'tvg-logo="{clean(row["logo"])}" tvg-country="{clean(row["country"])}" '
                     f'tvg-language="Telugu" group-title="{group}",{name}')
        if has_telugu(stream):
            lines.append("#EXTVLCOPT:audio-language=tel,te,Telugu")
        headers = playback_headers(stream)
        for key, value in headers.items():
            option = "referrer" if key == "Referer" else key.lower()
            lines.append(f"#EXTVLCOPT:http-{option}={value}")
        if headers:
            for kind in ("manifest", "stream"):
                lines.append(f"#EXTKODIPROP:inputstream.adaptive.{kind}_headers={urlencode(headers, quote_via=quote)}")
        lines.append(stream["url"])
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path("playlists"))
    parser.add_argument("--readme", type=Path, help="Update the generated README after publishing")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--output", type=Path, default=Path("telugu.m3u"), help="Personal M3U export")
    mode.add_argument("--publish", action="store_true", help="Add the tested collection to the app index")
    args = parser.parse_args()
    index = args.root / "index.json"
    data = json.loads(index.read_bytes())
    bundle = (args.root / "channels.json.gz").read_bytes()
    if not data["verified"] or hashlib.sha256(bundle).hexdigest() != data["stations"]["sha256"]:
        raise ValueError("Need a matching, verified station catalog")
    rows = json.loads(gzip.decompress(bundle))
    prior_audio = [[s.get("audio") for s in row["streams"]] for row in rows]
    selected = select(rows)
    if not selected:
        raise ValueError("No Telugu channels decoded; keeping the previous playlist")
    with (args.root / "all.m3u").open(encoding="utf-8") as source:
        header = source.readline().rstrip()
    content = playlist(header, selected)
    path = "special/telugu_tested.m3u"
    destination = args.root / path if args.publish else args.output
    if json.loads(index.read_bytes()) != data:
        raise ValueError("Library changed during testing; please retry")
    destination.write_text(content, encoding="utf-8")
    if args.publish:
        # A muxed MPEG-TS stream can expose languages only after opening the
        # media. Keep these on the exact mirror, never on every station URL.
        if any(old != [s.get("audio") for s in row["streams"]] for old, row in zip(prior_audio, rows)):
            bundle = gzip.compress(json.dumps(rows, ensure_ascii=False, separators=(",", ":")).encode(), mtime=0)
            (args.root / "channels.json.gz").write_bytes(bundle)
            data["stations"].update(bytes=len(bundle), sha256=hashlib.sha256(bundle).hexdigest())
        multi = [(row, [i for i in indices if has_telugu(row["streams"][i]) and len(row["streams"][i]["audio"]) > 1])
                 for row, indices in selected]
        multi = [(row, indices) for row, indices in multi if indices]
        entry = data["special"]["telugu_multi_audio"]
        entry["count"] = len(multi)
        (args.root / "special/telugu_multi_audio.m3u").write_text(playlist(header, multi), encoding="utf-8")
        data["special"]["telugu_tested"] = dict(
            title="Telugu · Playback tested", path=path, count=len(selected),
            url=data["special"]["all"]["url"].removesuffix("all.m3u") + path,
            checked_at=datetime.now(timezone.utc).isoformat(timespec="seconds"),
            routes={row["id"]: indices for row, indices in selected},
            titles={row["id"]: title(row) for row, _ in selected if title(row) != row["name"]},
        )
        index.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        if args.readme:
            text = args.readme.read_text(encoding="utf-8")
            text = re.sub(r"^\| Telugu (?:Multi-Audio|· Playback tested) \|.*\n", "", text, flags=re.M)
            listings = "".join(f'| {item["title"]} | {item["count"]} | [M3U]({item["url"]}) | — |\n'
                               for item in [entry, data["special"]["telugu_tested"]] if item["count"])
            text = text.replace("\n\n## Source Statistics", f"\n{listings}\n## Source Statistics")
            note = (f'**Telugu:** [Playback-tested M3U]({data["special"]["telugu_tested"]["url"]})'
                    ' · [Audio selection and live channels](GUIDE.md#watch-in-telugu)')
            text = re.sub(r"^\*\*Telugu:\*\* .*\n\n", "", text, flags=re.M)
            args.readme.write_text(text.replace("## By Language", f"{note}\n\n## By Language"), encoding="utf-8")
        print(f"Playback-tested Telugu multi-audio: {len(multi)}")
    print(f"Saved {destination}")


if __name__ == "__main__":
    main()
