"""Apply a release tag to a temporary checkout without resolving dependencies."""

import os
import re
import sys
import tomllib
from pathlib import Path


NUMBER = r"(?:0|[1-9][0-9]*)"
TAG = re.compile(rf"v{NUMBER}\.{NUMBER}\.{NUMBER}(?:-(?:alpha|beta|rc)\.{NUMBER})?")


def replace_version(table, version):
    # Preserve comments, whitespace, quotes and all other TOML fields.
    result, count = re.subn(
        r"""(?m)^([ \t]*version[ \t]*=[ \t]*["'])[^"'\r\n]+(?=["'])""",
        rf"\g<1>{version}",
        table,
    )
    if count != 1:
        raise SystemExit("Expected one version field in the selected TOML table")
    return result


def stamp(version):
    manifest, lock = Path("Cargo.toml"), Path("Cargo.lock")
    text = manifest.read_bytes().decode()
    workspace = tomllib.loads(text)["workspace"]
    members = set()
    for member in workspace["members"]:
        package = tomllib.loads((Path(member) / "Cargo.toml").read_text("utf-8"))["package"]
        if package.get("version") == {"workspace": True}:
            members.add(package["name"])

    sections = re.split(r"(?m)(?=^[ \t]*\[)", text)
    for i, section in enumerate(sections):
        if section.lstrip().startswith("[workspace.package]"):
            sections[i] = replace_version(section, version)
    updated = "".join(sections)
    stamped = tomllib.loads(updated)["workspace"]["package"]["version"]
    if stamped != version or "obudsmgr" not in members:
        raise SystemExit("Cannot set the OBudsMgr workspace version")

    # Only local packages inheriting the workspace version change in Cargo.lock.
    blocks = re.split(r"(?m)(?=^[ \t]*\[\[package\]\])", lock.read_bytes().decode())
    for i, block in enumerate(blocks[1:], 1):
        package = tomllib.loads(block)["package"][0]
        if "source" not in package and package["name"] in members:
            blocks[i] = replace_version(block, version)
            members.remove(package["name"])
    if members:
        raise SystemExit(f"Missing workspace packages in Cargo.lock: {sorted(members)}")
    manifest.write_bytes(updated.encode())
    lock.write_bytes("".join(blocks).encode())


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit('Usage: version.py TAG (pass "" for a non-tag build)')
    tag = sys.argv[1]
    if not tag:
        with open("Cargo.toml", "rb") as file:
            tag = "v" + tomllib.load(file)["workspace"]["package"]["version"]
    if not TAG.fullmatch(tag):
        raise SystemExit("Expected vX.Y.Z, vX.Y.Z-alpha.N, vX.Y.Z-beta.N or vX.Y.Z-rc.N")
    version = tag[1:]
    if sys.argv[1]:
        stamp(version)
    result = f"version={version}\nprerelease={str('-' in version).lower()}"
    print(result)
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a", encoding="utf-8", newline="\n") as file:
            print(result, file=file)
