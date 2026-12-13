#!/bin/sh
set -eu
cd "$(dirname "$0")"
target=aarch64-unknown-none-softfloat
cargo rustc --release --target "$target" --target-dir target -- -C link-arg=-Tkernel.ld
python3 - timeout 10s qemu-system-aarch64 -machine virt,gic-version=2 -cpu cortex-a53 \
    -display none -monitor none -serial stdio -rtc base=2024-01-01T00:00:00 \
    -semihosting-config enable=on,target=native -kernel "target/$target/release/arm-smoke" <<'PY'
import subprocess, sys
with subprocess.Popen(sys.argv[1:], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as vm:
    if vm.stdout.read(1) != b'>':
        sys.exit('No UART prompt')
    output, _ = vm.communicate(b'Z')
    if vm.returncode or output != b'PASS: PL011 PL031\n':
        sys.exit(f'QEMU exit {vm.returncode}, serial: {output!r}')
    print(output.decode(), end='')
PY
