"""Preview downloads, or publish a verified draft from a tag push."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from assets import checksum, downloads
from version import TAG


def gh(*args):
    return subprocess.check_output(["gh", *args], encoding="utf-8").strip()


def prepare(tag, dist, preview):
    if not TAG.fullmatch(tag):
        raise SystemExit(f"Invalid version tag: {tag}")
    version = tag[1:]
    columns = {arch: downloads(version, arch) for arch in ("x64", "arm64")}
    files = sorted(dist / name for column in columns.values() for name in column.values())
    manifest = dist / "SHA256SUMS"
    if set(dist.iterdir()) != {*files, manifest}:
        raise SystemExit("Expected eight downloads and SHA256SUMS")
    if manifest.read_text("ascii").splitlines() != [checksum(path) for path in files]:
        raise SystemExit("Release checksum mismatch")

    repo = "https://github.com/" + os.environ["GITHUB_REPOSITORY"]
    base = f"{repo}/releases/download/{tag}"
    rows = ["| 平台 | x64 | ARM64 |", "| --- | --- | --- |"]
    for platform in columns["x64"]:
        cells = [platform]
        for arch, column in columns.items():
            name = column[platform]
            cells.append(name if preview else f"[{arch}]({base}/{name})")
        rows.append("| " + " | ".join(cells) + " |")
    if preview:
        return [*files, manifest], "\n".join(rows)
    rows.extend([
        "",
        "Windows 解压后运行 obudsmgr.exe。Linux 可用 uname -m 确认架构，"
        "x86_64 选 x64，aarch64 选 ARM64。使用 AppImage 前请先赋予执行权限。",
        "",
        f"[安装指南]({repo}/blob/{tag}/docs/development.md#自动构建与打包) · "
        f"[SHA-256 校验清单]({base}/SHA256SUMS) · "
        f"[构建记录]({repo}/actions/runs/{os.environ['GITHUB_RUN_ID']})",
    ])
    return [*files, manifest], "\n".join(rows)


def publish(tag, paths, notes):
    if os.environ["GITHUB_EVENT_NAME"] != "push" or os.environ["GITHUB_REF"] != f"refs/tags/{tag}":
        raise SystemExit("Publishing requires a push of this tag")
    repo = os.environ["GITHUB_REPOSITORY"]
    sha = os.environ["GITHUB_SHA"]
    marker = f"<!-- OBudsMgr Actions run {os.environ['GITHUB_RUN_ID']} at {sha} -->"
    prerelease = "-" in tag
    flags = ["--repo", repo, f"--prerelease={str(prerelease).lower()}"]
    if prerelease:
        flags.append("--latest=false")

    def check_tag():
        if gh("api", f"repos/{repo}/commits/refs/tags/{tag}", "--jq", ".sha") != sha:
            raise SystemExit("The remote tag no longer matches this build")

    def lookup():
        # The public by-tag endpoint does not include incomplete drafts.
        result = gh("api", f"repos/{repo}/releases?per_page=100", "--paginate",
                    "--jq", f'.[] | select(.tag_name == "{tag}")')
        return json.loads(result) if result else None

    check_tag()
    release = lookup()
    if release and not release["draft"]:
        print("Already published, leaving it untouched:", release["html_url"])
        return
    if not release:
        gh("release", "create", tag, *flags, "--draft", "--verify-tag", "--target", sha,
           "--title", f"OBudsMgr {tag}", "--generate-notes", "--notes", f"{notes}\n\n{marker}")
        release = lookup()
        # The release list can lag behind creation, including generated notes.
        # Retry reads only. Never create a second draft or skip the owner check.
        for delay in (1, 2, 4, 8, 16):
            if release and (not release["draft"] or marker in (release["body"] or "")):
                break
            print(f"Waiting {delay}s for the draft of {tag} to appear in GitHub's release list")
            time.sleep(delay)
            release = lookup()
        if not release:
            raise SystemExit("Draft created but not visible yet. Re-run the failed release job.")
    if (not release or not release["draft"] or marker not in (release["body"] or "")
            or release["prerelease"] != prerelease):
        raise SystemExit("Cannot resume a draft from a different run or commit")

    # Retry only missing or incomplete uploads in this run's own draft.
    def uploaded(data):
        return {asset["name"]: asset["digest"] for asset in data["assets"]
                if asset["state"] == "uploaded"}

    expected = {path.name: "sha256:" + checksum(path).split()[0] for path in paths}
    existing = uploaded(release)
    pending = [str(p) for p in paths if existing.get(p.name) != expected[p.name]]
    if pending:
        gh("release", "upload", tag, *pending, "--repo", repo, "--clobber")
    draft = json.loads(gh("api", f"repos/{repo}/releases/{release['id']}"))
    if not draft["draft"] or len(draft["assets"]) != len(paths) or uploaded(draft) != expected:
        raise SystemExit("Uploaded files did not match the verified downloads")
    check_tag()
    print(gh("release", "edit", tag, *flags, "--draft=false"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--preview", action="store_true")
    parser.add_argument("tag")
    parser.add_argument("dist", type=Path)
    args = parser.parse_args()
    files, notes = prepare(args.tag, args.dist, args.preview)
    if args.preview:
        print(f"## {args.tag} · {'Pre-release' if '-' in args.tag else 'Release'} 预览\n")
        print(notes)
    else:
        publish(args.tag, files, notes)
