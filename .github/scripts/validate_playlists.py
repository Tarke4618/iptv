"""Check the files a player will receive before publishing a refresh."""

import argparse
import gzip
import hashlib
import json
import os
import re
from pathlib import Path
from urllib.parse import urlsplit


PUBLIC_ROOT = "https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/"
GROUPS = ("languages", "countries", "categories", "special", "geoblocked", "searches")


def read_playlist(path, expected):
    with path.open(encoding="utf-8") as file:
        if not file.readline().startswith("#EXTM3U"):
            raise ValueError(f"{path}: missing header")
        streams = set()
        pending = False
        for number, line in enumerate(file, 2):
            line = line.strip()
            if not line:
                continue
            if line.startswith("#EXTINF:") and not pending:
                pending = True
            elif line.startswith("#") and not line.startswith(("#EXTM3U", "#EXTINF:")):
                continue
            elif pending and line.lower().startswith(("http://", "https://")) and line not in streams:
                streams.add(line)
                pending = False
            else:
                raise ValueError(f"{path}:{number}: duplicate URL, invalid entry or missing stream")
        if pending or len(streams) != expected:
            raise ValueError(f"{path}: expected {expected} complete streams, found {len(streams)}")
    return streams


def validate(root, prune):
    data = json.loads((root / "index.json").read_text(encoding="utf-8"))
    if data["verified"] is not True or not data["languages"] or not data["sources"]:
        raise ValueError("Refusing to publish an unverified or incomplete index")
    main = read_playlist(root / "all.m3u", data["total_channels"])
    backups = read_playlist(root / "special/with_backups.m3u", data["special"]["with_backups"]["count"])
    if not main or not main <= backups:
        raise ValueError("Backup playlist must contain every published stream")
    if "stations" in data:
        def check(digest, path):
            raw = (root / path).read_bytes()
            if len(raw) != digest["bytes"] or hashlib.sha256(raw).hexdigest() != digest["sha256"]:
                raise ValueError(f"Corrupt bundle: {path}")
        check(data["stations"], "channels.json.gz")
        with gzip.open(root / "channels.json.gz") as f:
            rows = json.load(f)
        ids = {row["id"] for row in rows if row["streams"]}
        urls = [s["url"] for row in rows for s in row["streams"] if 1 <= s["successes"] <= s["checks"] <= 50]
        if (len(ids) != data["stations"]["count"] or len(ids) != len(rows)
                or len(urls) != len(backups) or set(urls) != backups):
            raise ValueError("App catalog disagrees with verified playlists")
        redirects = [old for row in rows for old in row.get("previous", [])]
        if len(redirects) != len(set(redirects)) or ids.intersection(redirects):
            raise ValueError("Ambiguous station ID redirect")
        if tested := data["special"].get("telugu_tested"):
            stations = {r["id"]: r for r in rows}
            chosen, multi = set(), set()
            for station, indices in tested["routes"].items():
                row = stations.get(station, {})
                routes = row.get("streams", [])
                if (not indices or len(set(indices)) != len(indices)
                        or any(type(i) is not int or not 0 <= i < len(routes) for i in indices)):
                    raise ValueError("Invalid Telugu playback route")
                for i in indices:
                    audio = set(routes[i].get("audio", []))
                    if (row["language"] != "Telugu" or routes[i].get("probe_telugu") or len(audio) > 1) and "Telugu" not in audio:
                        raise ValueError("Missing Telugu audio on a multilingual station")
                for i in indices:
                    if len(set(routes[i].get("audio", []))) > 1:
                        multi.add(routes[i]["url"])
                        break
                chosen.add(routes[indices[0]]["url"])
            if not chosen or chosen != read_playlist(root / tested["path"], tested["count"]):
                raise ValueError("Telugu playback choices disagree with the M3U")
            audio_list = data["special"]["telugu_multi_audio"]
            if multi != read_playlist(root / audio_list["path"], audio_list["count"]):
                raise ValueError("Telugu multi-audio choices disagree with the tested tracks")
        if "with_backups" in data["stations"]:
            spares = [row for row in rows if len(row["streams"]) > 1]
            diverse = sum(len({urlsplit(s["url"]).hostname for s in r["streams"]}) > 1 for r in spares)
            if len(spares) != data["stations"]["with_backups"] or diverse != data["stations"]["multiple_hosts"]:
                raise ValueError("Backup coverage disagrees with station bundle")
        if "guide" in data:
            guide = data["guide"]
            check(guide, "guide.jsonl.gz")
            seen = set()
            programs = 0
            with gzip.open(root / "guide.jsonl.gz") as f:
                for line in f:
                    key, items = json.loads(line)
                    if key not in ids or key in seen or not all(a < b and t for a, b, t in items):
                        raise ValueError("Invalid channel or program in TV guide")
                    if not items or any(a[1] > b[0] for a, b in zip(items, items[1:])):
                        raise ValueError("Empty or overlapping TV guide listings")
                    seen.add(key)
                    programs += len(items)
            if programs != guide["programs"] or len(seen) != guide["channels"]:
                raise ValueError("TV guide counts disagree")
    files = set()
    languages = set()
    for group in GROUPS:
        for key, row in data[group].items():
            path = row["path"]
            folder = Path(path).parent.as_posix()
            if path in files or row["url"] != PUBLIC_ROOT + path:
                raise ValueError(f"{path}: duplicate file or incorrect URL")
            if folder != group and not (group == "special" and key == "all" and path == "all.m3u"):
                raise ValueError(f"Unexpected {group} path: {path}")
            files.add(path)
            streams = read_playlist(root / path, row["count"])
            if group != "geoblocked" and not streams <= backups:
                raise ValueError(f"{path}: found streams that were not verified")
            if group == "languages":
                if languages & streams:
                    raise ValueError(f"{path}: stream assigned to multiple language groups")
                languages.update(streams)
                backup = path.removesuffix(".m3u") + "_backups.m3u"
                if row["backups_url"] != PUBLIC_ROOT + backup or backup in files:
                    raise ValueError(f"{backup}: invalid backup URL")
                files.add(backup)
                if not streams <= read_playlist(root / backup, row["backups_count"]) <= backups:
                    raise ValueError(f"{backup}: inconsistent backup set")
    if languages != main:
        raise ValueError("Language groups do not cover the main playlist")
    for label, code in data.get("country_aliases", {}).items():
        slug = re.sub(r"[^a-zA-Z0-9_-]+", "_", label).lower()
        path = f"countries/{slug}.m3u"
        target = data["countries"][code]["path"]
        if path in files or (root / path).read_bytes() != (root / target).read_bytes():
            raise ValueError(f"Inconsistent country alias: {path}")
        files.add(path)
    # Only CI owns these generated directories. Local CLI runs keep user files intact.
    if prune:
        for group in GROUPS:
            for path in (root / group).glob("*.m3u"):
                if path.relative_to(root).as_posix() not in files:
                    path.unlink()
    print(f"Validated {len(files)} playlists, {len(main)} main URLs, {len(backups - main)} additional mirrors")
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as out:
            print(f"## IPTV Aggregator {data['version']}\n", file=out)
            print(f"{len(main):,} verified streams · {len(backups - main):,} extra mirrors · {len(files):,} playlists\n", file=out)
            print("| Language | Streams | With backups |\n| --- | ---: | ---: |", file=out)
            for lang, row in data["languages"].items():
                print(f"| {lang} | {row['count']} | {row['backups_count']} |", file=out)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--prune", action="store_true", help="Remove obsolete generated M3Us after validation")
    validate(Path("playlists"), parser.parse_args().prune)
