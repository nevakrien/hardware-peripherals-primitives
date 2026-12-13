#!/bin/sh
set -eu
cd "$(dirname "$0")"

cargo build --release --target-dir target
mkdir -p target/iso/boot/grub
cp target/x86_64-unknown-none/release/x86_64-smoke target/iso/boot/kernel
cat > target/iso/boot/grub/grub.cfg <<'EOF'
set timeout=0
set gfxpayload=text
menuentry "x86_64 smoke test" {
    multiboot /boot/kernel
}
EOF
grub-mkrescue -d /usr/lib/grub/i386-pc -o target/smoke.iso target/iso

python3 - <<'PY'
with open('target/ide.raw', 'wb') as disk:
    disk.truncate(1024 * 1024)
    disk.seek(512)
    disk.write(bytes(range(256)) * 2)
PY
status=0
timeout 20s qemu-system-x86_64 -cdrom target/smoke.iso -display none \
    -serial null -monitor none -no-reboot -boot d \
    -drive file=target/ide.raw,format=raw,if=ide,index=0,snapshot=on \
    -device isa-debug-exit,iobase=0xf4,iosize=4 || status=$?

# isa-debug-exit returns (guest code << 1) | 1.
case "$status" in
    33) echo "PASS: pending timer IRQ, UART loopback/IRQ mask, VGA, PS/2 echo, ATA read, buffer pool panic lock"; exit 0 ;;
    35) echo "FAIL: UART loopback" >&2 ;;
    37) echo "FAIL: VGA read/write" >&2 ;;
    39) echo "FAIL: kernel panicked" >&2 ;;
    41) echo "FAIL: PS/2 echo" >&2 ;;
    43) echo "FAIL: ATA read" >&2 ;;
    45) echo "FAIL: buffer pool abort check" >&2 ;;
    124) echo "FAIL: QEMU timed out" >&2 ;;
    *) echo "FAIL: unexpected QEMU exit status $status" >&2 ;;
esac
exit 1
