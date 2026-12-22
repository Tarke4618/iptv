"""Choose build targets and the tag to publish. An empty tag means build only."""

import json
import os
import subprocess
from datetime import datetime, timezone


TARGETS = {
    "linux": ["x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl"],
    "windows": ["x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu"],
    "android": ["aarch64-linux-android"],
}

# Compare the files that go into the app and its packaging. A playlist refresh
# changes README.md, playlists/ and cache/ every twelve hours.
BUILD_INPUTS = (
    "src", "src-tauri", "dist", ".cargo", "build.rs", "Cargo.toml", "Cargo.lock",
    "config.json", ".github/scripts/android.sh", ".github/scripts/release_plan.py",
    ".github/scripts/sign_update.py", ".github/scripts/update.pub",
    ".github/workflows/release.yml",
)


def changed_since_release():
    previous = subprocess.check_output([
        "gh", "release", "list", "--limit", "1", "--exclude-drafts", "--exclude-pre-releases",
        "--json", "tagName", "--jq", '.[0].tagName // ""',
    ], text=True).strip()
    if not previous:
        return True
    # Fetch only the last published tree, even when a scheduled build failed
    # or several playlist updates intervened. Fail on fetch or diff errors.
    subprocess.run(["git", "fetch", "--no-tags", "--depth=1", "--filter=blob:none",
                    "origin", f"refs/tags/{previous}"], check=True)
    paths = subprocess.check_output(["git", "diff", "--no-renames", "--name-only",
                                     "FETCH_HEAD", "HEAD", "--", *BUILD_INPUTS])
    if not paths:
        print(f"::notice::App unchanged since {previous}. Skipping platform builds and publication.")
    return bool(paths)


def release_tag(event, ref, platform, publish, run_number):
    if event == "push" and ref.startswith("refs/tags/v"):
        return ref.removeprefix("refs/tags/")
    if ref != "refs/heads/main" or platform != "all":
        return ""
    if ((event == "workflow_dispatch" and publish)
            or (event == "schedule" and changed_since_release())):
        return f"v{datetime.now(timezone.utc):%Y%m%d-%H%M%S}-{run_number}"
    return ""


if __name__ == "__main__":
    platform = os.environ["PLATFORM"]
    selected = sum(TARGETS.values(), []) if platform == "all" else TARGETS[platform]
    tag = release_tag(os.environ["GITHUB_EVENT_NAME"], os.environ["GITHUB_REF"],
                      platform, os.environ.get("PUBLISH", "").lower() == "true", os.environ["GITHUB_RUN_NUMBER"])
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        print("targets=" + json.dumps(selected), file=output)
        print("tag=" + tag, file=output)
    print(f"Publish {tag} after all builds pass." if tag else "No GitHub release requested.")
