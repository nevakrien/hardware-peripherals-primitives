# hardware-peripherals-primitives
Unsafe `no_std` primitives documenting common peripheral I/O patterns.

## Interrupt masks

`interrupts` controls the current CPU. A set bit in the `usize` mask means
enabled. Save and restore on the same core so nested critical sections work:

```rust
use hardware_peripherals_primitives::interrupts;

unsafe {
    let saved = interrupts::disable_all();
    // Access state shared with a local interrupt handler.
    interrupts::set(saved);
}
```

`enabled()` reads the mask. `enable_all()` enables `ALL` (`IF` on x86,
`IRQ | FIQ` on AArch64). Peripheral configuration and controller routing are
separate. Pending interrupts may run as soon as the CPU permits delivery;
restoring the mask does not wait for all pending handlers to finish.

## Bare-metal QEMU examples

Install Python 3, GNU `timeout`, and QEMU system emulators for both architectures.
The [x86 kernel](examples/x86_64/README.md) also requires GRUB and xorriso.

```sh
rustup target add x86_64-unknown-none aarch64-unknown-none-softfloat
cargo test
./examples/x86_64/run.sh
./examples/aarch64/run.sh
```

The Arm `virt` kernel exchanges bytes with the host through PL011 and tests a
PL031 alarm while masked, unmasked and acknowledged. The x86 kernel verifies
that a pending timer interrupt reaches its handler after restoring the CPU mask.
