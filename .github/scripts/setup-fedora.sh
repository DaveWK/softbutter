#!/usr/bin/env bash
# Provision the ephemeral GitHub Actions WSL distribution.
set -euo pipefail
toolchain=${1:?expected stable or nightly}
dnf install -y gcc pkgconf-pkg-config rustup wayland-devel libxkbcommon-x11 \
    libX11 libXcursor libXi libXrandr libxcb xorg-x11-server-Xvfb xorg-x11-xauth weston
rustup-init -y --no-modify-path --profile minimal --default-toolchain "$toolchain"
if [[ $toolchain == stable ]]; then
    dnf install -y qemu-system-x86-core qemu-device-display-virtio-gpu-pci edk2-ovmf
    "$HOME/.cargo/bin/rustup" component add clippy
    "$HOME/.cargo/bin/rustup" target add x86_64-unknown-uefi
fi
