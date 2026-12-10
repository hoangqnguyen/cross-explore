#!/usr/bin/env bash
# Builds the Linux release of the native app into dist/linux/: a .deb
# (Ubuntu 22.04+ / Debian 12+) and an AppImage. The cargo target lives in the
# cx-gpui-cache docker volume; `docker volume rm cx-gpui-cache` starts clean.
set -euo pipefail
cd "$(dirname "$0")/../.."

docker build -f docker/linux-gpui/Dockerfile -t cx-gpui-release .
mkdir -p dist/linux
docker run --rm \
  -v "$PWD":/src:ro \
  -v cx-gpui-cache:/cache \
  -v "$PWD/dist/linux":/out \
  -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
  cx-gpui-release
ls -lh dist/linux
