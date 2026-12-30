#!/usr/bin/env bash
# Fetch versioned binaries only after selecting the native Linux architecture.
set -euo pipefail
machine=$(uname -m)
case "$machine" in
    x86_64)
        nfpm_arch=x86_64
        nfpm_sha=494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15
        runtime_sha=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
        ;;
    aarch64)
        # nFPM publishes arm64 archives, the AppImage runtime uses aarch64.
        nfpm_arch=arm64
        nfpm_sha=c8fbda66464c76d0dff238ac6edbca5d818c14b333a10611f7dd9a492b7cefde
        runtime_sha=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
        ;;
    *) echo "Unsupported architecture: $machine" >&2; exit 1 ;;
esac

tools=target/package-tools
mkdir -p "$tools"
download() {
    printf 'Downloading %s\n' "$1"
    curl --fail --silent --show-error --location --retry 3 --max-time 180 "$1" -o "$2"
    printf '%s  %s\n' "$3" "$2" | sha256sum --check -
}

download "https://github.com/goreleaser/nfpm/releases/download/v2.49.2/nfpm_2.49.2_Linux_$nfpm_arch.tar.gz" \
    "$tools/nfpm.tar.gz" "$nfpm_sha"
tar -xzf "$tools/nfpm.tar.gz" -C "$tools" nfpm
download "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$machine" \
    "$tools/runtime" "$runtime_sha"
rsvg-convert -w 256 -h 256 -o "$tools/obudsmgr.png" apps/desktop/ui/art/icon.svg
