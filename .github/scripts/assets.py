"""Verify the four extracted build artifacts and stage GitHub Release assets."""

import hashlib
from pathlib import Path
import shutil
import sys
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

from version import TAG


def downloads(version, arch):
    machine, deb_arch = {"x64": ("x86_64", "amd64"), "arm64": ("aarch64", "arm64")}[arch]
    return {
        "Windows ZIP": f"OBudsMgr-{version}-windows-{arch}.zip",
        "Linux AppImage": f"OBudsMgr-{version}-{machine}.AppImage",
        "Debian / Ubuntu": f"obudsmgr_{version}-1_{deb_arch}.deb",
        "Fedora / RPM": f"obudsmgr-{version}-1.{machine}.rpm",
    }


def checksum(path):
    with path.open("rb") as file:
        digest = hashlib.file_digest(file, "sha256").hexdigest()
    return f"{digest}  {path.name}"


def verify(folder, binaries):
    if folder.is_symlink() or not folder.is_dir():
        raise SystemExit(f"Missing artifact: {folder}")
    files = [*binaries, "LICENSE", "README.md", "source.tar.gz", "SHA256SUMS"]
    for name in files:
        path = folder / name
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise SystemExit(f"Missing or invalid file: {path}")

    # Only open known filenames, never paths supplied by a checksum manifest.
    expected = [checksum(folder / name) for name in binaries]
    actual = (folder / "SHA256SUMS").read_text(encoding="ascii").splitlines()
    if sorted(actual) != sorted(expected):
        raise SystemExit(f"Checksum or filename mismatch: {folder}")
    return files


def stage(version, artifacts, dist):
    if not TAG.fullmatch(f"v{version}"):
        raise SystemExit(f"Invalid version: {version}")
    windows = {}
    linux = []
    for arch in ("x64", "arm64"):
        packages = downloads(version, arch)
        win = artifacts / packages.pop("Windows ZIP").removesuffix(".zip")
        windows[win] = verify(win, ["obudsmgr.exe"])
        folder = artifacts / f"OBudsMgr-{version}-linux-{arch}"
        verify(folder, packages.values())
        linux.extend(folder / name for name in packages.values())

    dist.mkdir(parents=True, exist_ok=True)
    if any(dist.iterdir()):
        raise SystemExit(f"Output directory must be empty: {dist}")
    for folder, files in windows.items():
        with ZipFile(dist / f"{folder.name}.zip", "x") as archive:
            for name in files:
                # A fixed timestamp keeps hashes stable when retrying a release.
                archive.writestr(ZipInfo(name), (folder / name).read_bytes(), ZIP_DEFLATED)
    for path in linux:
        shutil.copyfile(path, dist / path.name)
    lines = [checksum(path) for path in sorted(dist.iterdir())]
    (dist / "SHA256SUMS").write_text("\n".join(lines) + "\n", encoding="ascii", newline="\n")


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit("Usage: assets.py VERSION ARTIFACTS_DIR OUTPUT_DIR")
    stage(sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]))
