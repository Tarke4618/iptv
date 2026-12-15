"""Compare the published stream URLs before and after this playlist refresh."""

import json
import statistics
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


def report(index, row, history):
    sources = index["sources"]
    metrics = index["metrics"]
    row.update(
        elapsed=json.loads(Path("playlists/health.json").read_bytes())["elapsed_seconds"],
        productive=sum(s["alive"] > 0 for s in sources.values()),
        programs=index["guide"]["programs"],
        **metrics,
    )
    elapsed = [r["elapsed"] for r in history[-7:]]
    if len(elapsed) >= 3 and row["elapsed"] > 1.25 * statistics.median(elapsed):
        print("::warning::Playlist generation is over 25% slower than the recent median.")
    history = ([r for r in history if r["run_id"] != row["run_id"]] + [row])[-30:]
    lines = [
        "# Playlist performance", "", "Times are in seconds. Checks include unsuccessful probes. "
        "A feed is productive if it supplied at least one verified URL.", "",
        "| Run | Total | Import | Verification | Checked | Cached feeds | Productive | Main URLs | News | Listings |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
    ]
    for r in reversed(history):
        link = f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{r['run_id']}"
        lines.append(f"| [{r['run_id']}]({link}) | {r['elapsed']} | {r['import_ms']/1000:.1f} "
                     f"| {r['verify_ms']/1000:.1f} | {r['checked']}/{r['candidates']} "
                     f"| {r['cached_feeds']} | {r['productive']} | {r['published']} | {r['news']} | {r['programs']} |")
    lines += ["", "## Feed diagnostics", "",
              "Feeds with no verified streams are retried each refresh. Zero imports may indicate an unavailable feed. "
              "Shared coverage means all verified URLs also appeared elsewhere.", ""]
    for title, group in (
        ("Zero imports", [s for s in sources.values() if not s["imported"]]),
        ("No verified streams", [s for s in sources.values() if s["imported"] and not s["alive"]]),
        ("Shared coverage", [s for s in sources.values() if s["alive"] and not s["exclusive_verified"]]),
    ):
        lines += [f"<details><summary>{title} ({len(group)})</summary>", ""]
        lines.extend(f"- [{s['source']}]({s['url']}) · {s['alive']}/{s['imported']}" for s in group)
        lines += ["", "</details>", ""]
    Path("playlists/REPORT.md").write_text("\n".join(lines), encoding="utf-8")
    return history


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
    if len(current) < max(50, len(previous) * 0.80):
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
    if row["news"] < row["previous_news"] * 0.70:
        raise ValueError("Unexpected loss of news coverage. Keeping the last publication.")
    scheduled, history = [], []
    if history_path.exists():
        last = json.loads(history_path.read_text(encoding="utf-8"))
        scheduled = last["last_three_scheduled"]
        history = last.get("performance", [])
    performance = report(index, row, history)
    if event == "schedule":
        scheduled = [r for r in scheduled if r["run_id"] != run_id]
        scheduled = (scheduled + [row])[-3:]
    history = {"latest": row, "last_three_scheduled": scheduled, "performance": performance}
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
