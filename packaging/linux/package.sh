#!/usr/bin/env bash
# Run from the workspace root, after a native release build and fetch-tools.sh.
set -euo pipefail
export LC_ALL=C
export VERSION=${1:?expected the Cargo version}
export ARCH=${2:?expected amd64 or arm64}

case "$ARCH" in
    amd64) machine=x86_64; elf='Advanced Micro Devices X86-64' ;;
    arm64) machine=aarch64; elf=AArch64 ;;
    *) echo "Unsupported architecture: $ARCH" >&2; exit 1 ;;
esac
[[ $(uname -m) == "$machine" ]] || { echo "Run on a native $machine host" >&2; exit 1; }

tools=target/package-tools
bin=target/release/obudsmgr
pkg=packaging/linux
out="$PWD/dist"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$out"
header=$(readelf -h "$bin")
grep -Fq "$elf" <<<"$header"
desktop-file-validate "$pkg/obudsmgr.desktop"

deb="$out/obudsmgr_${VERSION}-1_${ARCH}.deb"
rpm="$out/obudsmgr-${VERSION}-1.${machine}.rpm"
image="$out/OBudsMgr-${VERSION}-${machine}.AppImage"
"$tools/nfpm" package --config "$pkg/nfpm.yaml" --packager deb --target "$deb"
"$tools/nfpm" package --config "$pkg/nfpm.yaml" --packager rpm --target "$rpm"
[[ $(dpkg-deb -f "$deb" Architecture) == "$ARCH" ]]
[[ $(rpm -qp --qf '%{ARCH}' "$rpm") == "$machine" ]]

# Use the DEB payload as the AppDir so the launcher, icon and binary stay in sync.
app="$tmp/AppDir"
dpkg-deb -x "$deb" "$app"
cmp "$bin" "$app/usr/bin/obudsmgr"
[[ -x "$app/usr/bin/obudsmgr" ]]
rpm -qpl "$rpm" > "$tmp/rpm-files"
for path in /usr/bin/obudsmgr /usr/share/applications/obudsmgr.desktop \
            /usr/share/icons/hicolor/scalable/apps/obudsmgr.svg /usr/share/doc/obudsmgr/copyright; do
    [[ -s "$app$path" ]]
    grep -Fxq "$path" "$tmp/rpm-files"
done

install -m755 "$pkg/AppRun" "$app/AppRun"
ln -s usr/share/applications/obudsmgr.desktop "$app/obudsmgr.desktop"
install -m644 "$tools/obudsmgr.png" "$app/obudsmgr.png"
ln -s obudsmgr.png "$app/.DirIcon"
# Bundle OpenSSL 3. Keep the host's glibc, font configuration and graphics drivers.
mkdir -p "$app/usr/lib"
for library in libssl.so.3 libcrypto.so.3; do
    install -m644 "/usr/lib/$machine-linux-gnu/$library" "$app/usr/lib/$library"
done
install -m644 /usr/share/doc/libssl3/copyright "$app/usr/share/doc/obudsmgr/openssl-copyright"

# Type 2 AppImage = unmodified architecture-specific runtime + SquashFS.
mksquashfs "$app" "$tmp/root.sqfs" -noappend -all-root -comp zstd -no-progress
cat "$tools/runtime" "$tmp/root.sqfs" > "$image"
chmod 755 "$image"
# Use the actual runtime to verify the offset and payload without a FUSE mount.
(cd "$tmp" && "$image" --appimage-extract > /dev/null)
cmp "$bin" "$tmp/squashfs-root/usr/bin/obudsmgr"
[[ -x "$tmp/squashfs-root/AppRun" && -s "$tmp/squashfs-root/.DirIcon" ]]
(cd "$out" && sha256sum "${deb##*/}" "${rpm##*/}" "${image##*/}" > SHA256SUMS)
