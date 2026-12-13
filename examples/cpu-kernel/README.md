# CPU-rendered kernel demo

Install Python 3 and QEMU with a graphical display backend. For x86-64, also
install GRUB's PC modules, `grub-mkrescue`, and `xorriso`. Then, from the repo root:

```sh
rustup target add x86_64-unknown-none aarch64-unknown-none-softfloat
./examples/cpu-kernel/run.sh x86_64
./examples/cpu-kernel/run.sh aarch64
```

The QEMU window shows `cat /hello.txt`, the text read from disk, and the exit
status. It stays open after `cat` exits. Edit [`hello.txt`](hello.txt) and rerun
to see your own text. Add `--check` after either architecture for a headless
run that checks the serial output against the file and verifies the exit
status. It does not verify framebuffer pixels; run without `--check` to
inspect the display.

Both builds use the same Rust kernel and `cat` source. The build tool extracts
`cat`'s fixed-address RX bytes into a small versioned image and puts it on a
FAT16 disk with `hello.txt`. The x86 kernel reads the disk via legacy ATA PIO;
Arm uses modern VirtIO-MMIO. The kernel loads the image into a user-executable
mapping, enters ring 3 or EL0, and uses its own `open`, `read`, `write`, and
`exit` ABI. `write` renders ASCII text into pixel RAM and copies it to QEMU's
RAM framebuffer.

`qemu_bootstrap::start!(kernel)` supplies the platform-specific boot entry and
calls the same Rust `kernel` function on both targets. With the
`single-task-runtime` feature, `single_task::entry!(Kernel)` emits the trap
wrappers and private CPU storage, and `single_task::enter_raw` sets up the
fixed mappings and enters the loaded program. The kernel owns the program
memory, handler state, and safe adapter from the raw disk drivers to FAT16's
`BlockRead` API.

This is a QEMU demo, not a general boot layer or a sandbox for adversarial
code. It runs one task on one core with interrupts masked and no FP/SIMD support.
