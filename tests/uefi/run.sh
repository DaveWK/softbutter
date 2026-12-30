#!/usr/bin/env bash
# Boot only the test application on a disposable, read-only FAT volume.
set -euo pipefail
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/../../target}"
firmware="${OVMF_BIOS:-/usr/share/edk2/ovmf/OVMF.stateless.fd}"
cargo build --release --target x86_64-unknown-uefi
esp=$(mktemp -d "$CARGO_TARGET_DIR/esp.XXXXXXXX")
mkdir -p "$esp/EFI/BOOT"
cp "$CARGO_TARGET_DIR/x86_64-unknown-uefi/release/softbutter-gop-test.efi" "$esp/EFI/BOOT/BOOTX64.EFI"

# The screen of the first display has a frame buffer, and that of the second one can only be drawn on
# with GOP's Blt function.
for display in VGA virtio-gpu-pci; do
    echo "Testing on $display"
    status=0
    timeout 60s qemu-system-x86_64 -machine q35 -accel tcg -m 256M -nic none \
        -display none -vga none -device "$display" -monitor none -serial none -no-reboot \
        -bios "$firmware" \
        -debugcon stdio -device isa-debug-exit,iobase=0xf4,iosize=0x04 \
        -drive "if=none,id=esp,format=raw,file=fat:ro:$esp,readonly=on" \
        -device qemu-xhci -device usb-storage,drive=esp || status=$?
    # isa-debug-exit returns (guest code << 1) | 1. A normal shutdown is a failure.
    if [[ $status != 33 ]]; then
        echo "UEFI graphics test failed on $display (QEMU status $status)" >&2
        exit 1
    fi
done
