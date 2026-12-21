"""Produce one small, channel-matched guide instead of parsing XMLTV on every phone."""

import calendar
import gzip
import hashlib
import json
import re
import time
import urllib.request
import xml.etree.ElementTree as ET
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from functools import lru_cache
from pathlib import Path


@lru_cache(maxsize=32768)
def stamp(value):
    parts = value.split()
    if not parts or len(parts[0]) not in (12, 14):
        return 0
    try:
        fmt = "%Y%m%d%H%M%S" if len(parts[0]) == 14 else "%Y%m%d%H%M"
        dt = datetime.strptime(parts[0], fmt)
        offset = parts[1] if len(parts) > 1 else "+0000"
        if offset in ("UTC", "GMT", "Z"):
            offset = "+0000"
        if not re.fullmatch(r"[+-]\d{4}", offset):
            return 0
        seconds = (int(offset[1:3]) * 60 + int(offset[3:])) * 60
        return calendar.timegm(dt.timetuple()) - (seconds if offset[0] == "+" else -seconds)
    except ValueError:
        return 0


def name_key(text):
    text = text.replace("+", " plus ")
    text = re.sub(r"\s*(\[[^]]*]|\([^)]*\)|\b(?:hd|sd|uhd|fhd|4k)\b)", "", text.casefold())
    return "".join(c for c in text if c.isalnum())


def xmltv(stream, now):
    names, events = {}, defaultdict(list)
    parser = ET.iterparse(stream, events=("start", "end"))
    _, root = next(parser)
    if root.tag != "tv":
        raise ValueError("Expected XMLTV")
    until = now + 7 * 86400
    for event, el in parser:
        if event != "end" or el.tag not in ("programme", "channel"):
            continue
        if el.tag == "channel":
            names[el.get("id")] = el.findtext("display-name") or ""
        else:
            start = stamp(el.get("start", ""))
            stop = stamp(el.get("stop", ""))
            title = " ".join((el.findtext("title") or "").split())[:220]
            if title and start and start < stop and stop > now and start < until:
                events[el.get("channel")].append((start, stop, title))
        root.clear()
    if not events:
        raise ValueError("No upcoming programs")
    return names, events


def download(url):
    try:
        with urllib.request.urlopen(url, timeout=35) as r:
            limit = 48 * 1024**2
            data = r.read(limit + 1)
            if len(data) > limit:
                raise ValueError("Guide too large")
            return data
    except (OSError, ValueError) as error:
        print(f"::warning::Guide unavailable: {url} ({error})")


def timeline(items):
    # Some providers interleave several regional schedules under a single
    # XMLTV ID. Prefer a continuous sequence of real slots over overlapping
    # listings and multi-day filler. Earliest finish keeps the most full slots.
    result = []
    for event in sorted(set(items), key=lambda item: (item[1], item[0], item[2])):
        start, stop, _ = event
        if stop - start > 86400 or (result and start < result[-1][1]):
            continue
        result.append(event)
    return result


def match(stations, sources):
    ids, names = {}, defaultdict(set)
    for labels, events in sources:
        for tvg, items in events.items():
            if not tvg:
                continue
            key = tvg.casefold()
            listings = timeline(items)
            if not listings:
                continue
            if key not in ids or len(listings) > len(ids[key]):
                ids[key] = listings
            alias = name_key(labels.get(tvg, ""))
            if len(alias) >= 4:
                names[alias].add(key)
    for station in stations:
        key = station["tvg"].casefold()
        if key not in ids:
            key = key.split("@")[0]
        if key not in ids:
            options = set()
            for label in [station["name"], *station.get("aliases", [])]:
                options.update(names.get(name_key(label), ()))
            country = station["country"].lower()
            if country:
                options = {x for x in options if "." not in x or x.endswith("." + country)}
            if len(options) != 1:
                continue
            key = next(iter(options))
        yield station["id"], ids[key]


def main():
    import io
    root = Path("playlists")
    index = root / "index.json"
    data = json.loads(index.read_bytes())
    sources, good = [], []
    urls = json.loads(Path("config.json").read_bytes())["epg_urls"]
    with ThreadPoolExecutor(4) as pool:
        for url, raw in zip(urls, pool.map(download, urls)):
            if not raw:
                continue
            try:
                with gzip.GzipFile(fileobj=io.BytesIO(raw)) as xml:
                    sources.append(xmltv(xml, int(time.time())))
                good.append(url)
            except (ET.ParseError, OSError, EOFError, ValueError) as error:
                print(f"::warning::Invalid or expired XMLTV: {url} ({error})")
    with gzip.open(root / "channels.json.gz") as stations:
        rows = list(match(json.load(stations), sources))
    if not rows:
        raise ValueError("No usable program listings; retaining previous publication")
    # Newline-delimited so the client can import one station at a time.
    bundle = root / "guide.jsonl.gz"
    with gzip.GzipFile(bundle, "wb", compresslevel=5, mtime=0) as out:
        for row in rows:
            out.write(json.dumps(row, separators=(",", ":"), ensure_ascii=False).encode() + b"\n")
    data["guide"] = dict(
        sources=good, channels=len(rows), programs=sum(len(v) for _, v in rows),
        sha256=hashlib.sha256(bundle.read_bytes()).hexdigest(), bytes=bundle.stat().st_size,
    )
    index.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print("Guide:", data["guide"])


if __name__ == "__main__":
    main()
