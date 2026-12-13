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

## External IRQs

Both 64-bit kernels implement the same Rust trait and register the handler with
`table.set_irq::<Timer>(id)` before calling `table.load_raw()`.

```rust
use hardware_peripherals_primitives::interrupts::IrqHandler;

struct Timer;
impl IrqHandler for Timer {
    #[inline(always)]
    unsafe fn handle() {
        // Service the device and acknowledge the interrupt as appropriate.
    }
}
```

On x86_64, `IrqTable::new(code_selector)` builds an IDT indexed by CPU vector.
The handler sends the PIC end-of-interrupt. On AArch64, `IrqTable::new(gic)`
uses a shared EL1h table indexed by GICv2 interrupt ID. The dispatcher sends
the end-of-interrupt after the handler clears the source. Both entry stubs
require kernel-only integer code with no interrupt nesting.

## Bare-metal QEMU examples

Install Python 3, GNU `timeout`, and QEMU system emulators for both architectures.
The [x86 kernel](examples/x86_64/README.md) also requires GRUB and xorriso.

```sh
rustup target add x86_64-unknown-none aarch64-unknown-none-softfloat
cargo test
./examples/x86_64/run.sh
./examples/aarch64/run.sh
```

Both kernels verify pending timer delivery after CPU unmasking. The Arm `virt`
kernel uses the PL031 alarm and GICv2, and exchanges bytes with the host through
PL011. The x86 kernel uses PIT channel 0 and the master PIC.
