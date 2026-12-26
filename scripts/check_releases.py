"""Checks the release workflow did what it says on main, through GitHub's API
(the `gh` CLI, signed in, or anonymous `curl`-free access through `gh api`):

- every "Version x.y.z" commit the workflow made has release vx.y.z, with
  Orbglass-x.y.z-windows-x64.zip;
- every push to main that changed more than docs is followed by such a
  commit, or is released as it is (a version with no tag yet). Pushes made
  while a release was running share the next one;
- such a commit has something to release: pushes that changed only docs
  (`*.md`, `docs/`, `.github/release-notes/`) make none.

    python scripts/check_releases.py [--since 623ecf7]

Exits non-zero, saying what is wrong, if any of it doesn't hold.
"""
import argparse
import json
import re
import subprocess
import sys

REPO = "chesrowe/Poe2-price-checker"
BOT = "github-actions[bot]"
# The commit that added the workflow: releases are made from here on.
FIRST = "623ecf7"
VERSION = re.compile(r"^Version (\d+\.\d+\.\d+)$")


def api(path):
    done = subprocess.run(["gh", "api", path], capture_output=True, text=True)
    if done.returncode != 0:
        sys.exit(f"gh api {path}: {done.stderr.strip()}")
    return json.loads(done.stdout)


def pages(path):
    """Every page of a list. GitHub gives 100 at most at a time: with only the
    first, each release older than the newest hundred was called missing."""
    out, page = [], 1
    while batch := api(f"{path}?per_page=100&page={page}"):
        out += batch
        page += 1
    return out


def docs_only(files):
    return all(f.endswith(".md") or f.startswith("docs/") or f.startswith(".github/release-notes/")
               or f == ".github/workflows/release-notes.yml" for f in files)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--since", default=FIRST, help="the first commit to check (default: the workflow's)")
    a = ap.parse_args()

    commits = []
    for page in range(1, 20):
        batch = api(f"repos/{REPO}/commits?sha=main&per_page=100&page={page}")
        commits += batch
        if any(c["sha"].startswith(a.since) for c in batch) or len(batch) < 100:
            break
    start = next((i for i, c in enumerate(commits) if c["sha"].startswith(a.since)), None)
    if start is None:
        sys.exit(f"{a.since} isn't on main")
    commits = list(reversed(commits[: start + 1]))  # oldest first
    releases = {r["tag_name"]: r for r in pages(f"repos/{REPO}/releases")}
    # A push whose version had no tag yet is released as it is, unbumped.
    tagged = {t["commit"]["sha"]: t["name"] for t in pages(f"repos/{REPO}/tags")
              if t["name"] in releases}

    bad = []

    def say(ok, sha, text):
        print(f"{'ok ' if ok else 'BAD'} {sha} {text}")
        if not ok:
            bad.append(sha)

    waiting = []  # pushes no release has yet
    for c in commits:
        sha, title = c["sha"][:7], c["commit"]["message"].splitlines()[0]
        author = (c.get("author") or {}).get("login") or c["commit"]["author"]["name"]
        version = VERSION.match(title)
        if version:
            tag = f"v{version.group(1)}"
            zip_name = f"-{version.group(1)}-windows-x64.zip"  # poe2-pricer before the rename, Orbglass since
            r = releases.get(tag)
            assets = [x["name"] for x in r["assets"]] if r else []
            ok = r is not None and any(a.endswith(zip_name) for a in assets)
            of = ", ".join(sha for sha, _ in waiting)
            say(ok, sha, f"{title}: release {tag} {'with' if ok else 'without'} {zip_name}, for {of or 'nothing'}")
            # The first commit looked at has what it releases before it.
            if not waiting and c is not commits[0]:
                say(False, sha, f"{title}: released with only docs changed")
            waiting = []
            continue
        if author == BOT or "[bot]" in author:
            continue
        files = [f["filename"] for f in api(f"repos/{REPO}/commits/{c['sha']}").get("files", [])]
        if docs_only(files):
            say(True, sha, f"{title[:60]}: docs only")
        elif own := tagged.get(c["sha"]):
            say(True, sha, f"{title[:60]}: released as it is ({own})")
            waiting = []
        else:
            waiting.append((sha, title[:60]))
    for sha, title in waiting:
        # Only what the newest push brought may still be on its way.
        newest = sha == waiting[-1][0]
        say(newest, sha, f"{title}: " + ("its release may still be running" if newest else "no release"))
    print(f"\n{len(bad)} wrong" if bad else "\nall as the workflow says")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
