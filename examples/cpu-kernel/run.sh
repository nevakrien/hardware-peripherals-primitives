#!/bin/sh
set -eu
cd "$(dirname "$0")"
arch=${1:-x86_64}
check=${2:-}
case "$arch" in
    x86_64) target=x86_64-unknown-none ;;
    aarch64) target=aarch64-unknown-none-softfloat ;;
    *) echo "Usage: $0 [x86_64|aarch64] [--check]" >&2; exit 2 ;;
esac
case "$check" in
    "") feature= ;;
    --check) feature=--features=check ;;
    *) echo "Expected --check or no second argument" >&2; exit 2 ;;
esac
export DEMO_ARCH="$arch"
export RUSTFLAGS="-C relocation-model=static"
cargo rustc --release --target "$target" --target-dir target --bin cat -- -C link-arg=-Tcat.ld
cargo rustc --release --target "$target" --target-dir target --bin cpu-kernel $feature -- -C link-arg="-Tkernel-$arch.ld"
out="target/$target/release"
python3 make_disk.py "$arch" "$out/cat" hello.txt "$out/disk.raw"

if [ "$arch" = x86_64 ]; then
    mkdir -p "$out/iso/boot/grub"
    cp "$out/cpu-kernel" "$out/iso/boot/kernel"
    cat > "$out/iso/boot/grub/grub.cfg" <<'EOF'
set timeout=0
set gfxpayload=text
menuentry "CPU kernel" {
    multiboot /boot/kernel
}
EOF
    grub-mkrescue -d "${GRUB_PC_DIR:-/usr/lib/grub/i386-pc}" -o "$out/kernel.iso" "$out/iso" >/dev/null
    set -- qemu-system-x86_64 -cpu qemu64 -m 128M -boot d -cdrom "$out/kernel.iso" \
        -vga none -device isa-debug-exit,iobase=0xf4,iosize=4 \
        -drive "file=$out/disk.raw,format=raw,if=ide,index=0,snapshot=on"
else
    set -- qemu-system-aarch64 -machine virt,gic-version=2 -cpu cortex-a53 -m 128M \
        -kernel "$out/cpu-kernel" -semihosting-config enable=on,target=native,userspace=off \
        -global virtio-mmio.force-legacy=false -device virtio-blk-device,drive=disk \
        -drive "file=$out/disk.raw,format=raw,if=none,id=disk,readonly=on"
fi
set -- "$@" -smp 1 -device ramfb -serial stdio -monitor none -no-reboot
if [ "$check" = --check ]; then
    python3 - "$arch" "$@" -display none <<'PY'
from pathlib import Path
import subprocess
import sys

vm = subprocess.run(sys.argv[2:], stdout=subprocess.PIPE, stdin=subprocess.DEVNULL, timeout=25)
sys.stdout.buffer.write(vm.stdout)
expected = Path("hello.txt").read_bytes() + b"PASS: cat exited 0\n"
if vm.returncode != (1 if sys.argv[1] == "x86_64" else 0) or vm.stdout != expected:
    sys.exit(f"Unexpected guest result (QEMU status {vm.returncode})")
PY
else
    exec "$@"
fi
