"""Compare the published stream URLs before and after this playlist refresh."""

import json
import os
import subprocess
from pathlib import Path


def urls(text):
    return {
        line.strip()
        for line in text.splitlines()
        if line.strip().lower().startswith(("http://", "https://"))
    }


def news_count(index):
    return index["categories"].get("News", {}).get("count", 0)


def main():
    base = os.environ["GITHUB_SHA"]
    run_id = os.environ["GITHUB_RUN_ID"]
    event = os.environ["GITHUB_EVENT_NAME"]
    playlist_path = Path("playlists/all.m3u")
    index_path = Path("playlists/index.json")
    history_path = Path("playlists/coverage.json")

    def before(path):
        return subprocess.check_output(["git", "show", f"{base}:{path}"], encoding="utf-8")

    previous = urls(before(playlist_path))
    current = urls(playlist_path.read_text(encoding="utf-8"))
    index = json.loads(index_path.read_text(encoding="utf-8"))
    if len(current) != index["total_channels"]:
        raise ValueError("all.m3u and index.json disagree on the number of published URLs")
    if len(current) < max(50, len(previous) // 2):
        raise ValueError(f"Only {len(current)} of {len(previous)} previous total streams. Keeping the last publication.")

    row = {
        "run_id": run_id,
        "event": event,
        "compared_to": base,
        "previous": len(previous),
        "published": len(current),
        "retained": len(previous & current),
        "added": len(current - previous),
        "removed": len(previous - current),
        "previous_news": news_count(json.loads(before(index_path))),
        "news": news_count(index),
    }
    scheduled = []
    if history_path.exists():
        scheduled = json.loads(history_path.read_text(encoding="utf-8"))["last_three_scheduled"]
    if event == "schedule":
        scheduled = [r for r in scheduled if r["run_id"] != run_id]
        scheduled = (scheduled + [row])[-3:]
    history = {"latest": row, "last_three_scheduled": scheduled}
    history_path.write_text(json.dumps(history, indent=2) + "\n", encoding="utf-8")

    repo = os.environ["GITHUB_REPOSITORY"]
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        print("\n## Verified playlist coverage\n", file=summary)
        print("Each run is compared with the playlist at its starting commit, after mirror grouping.\n", file=summary)
        print("| Run | Published | Retained | Added | Removed | News (previous → current) |", file=summary)
        print("| --- | ---: | ---: | ---: | ---: | ---: |", file=summary)
        for r in scheduled if event == "schedule" else [*scheduled, row]:
            link = f"https://github.com/{repo}/actions/runs/{r['run_id']}"
            print(
                f"| [{r['event']} {r['run_id']}]({link}) | {r['published']} | {r['retained']} "
                f"| {r['added']} | {r['removed']} | {r['previous_news']} → {r['news']} |",
                file=summary,
            )


if __name__ == "__main__":
    main()
