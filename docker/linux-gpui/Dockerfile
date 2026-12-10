# Linux release of the native (GPUI) app: a .deb and an AppImage, built on
# Ubuntu 22.04 so the binary links against the oldest glibc we support (2.35).
#
#   docker/linux-gpui/build.sh     # → dist/linux/*.deb, *.AppImage
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential pkg-config curl ca-certificates git file cmake clang \
      libssl-dev libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
      libvulkan-dev libx11-dev libx11-xcb-dev libxcb1-dev libxcb-xkb-dev \
      libfontconfig-dev libfreetype-dev libzstd-dev \
      xvfb xauth mesa-vulkan-drivers libvulkan1 \
    && rm -rf /var/lib/apt/lists/*

ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.100.1

# linuxdeploy (for the AppImage) is itself an AppImage; there's no FUSE in a
# container, so let it extract itself instead of mounting.
ENV APPIMAGE_EXTRACT_AND_RUN=1 CARGO_TARGET_DIR=/cache/target

COPY docker/linux-gpui/package.sh /package.sh
ENTRYPOINT ["/package.sh"]
