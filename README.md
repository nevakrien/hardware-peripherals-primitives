# hardware-peripherals-primitives
Unsafe `no_std` primitives documenting common peripheral I/O patterns.

## Interrupt masks

`InterruptControl` uses a `usize` per bank. A set bit means enabled. The setter
replaces the enabled set; use the saved mask to restore a previous configuration.
For example, with exclusive access to an initialized PC UART and a ready handler:

```rust
use hardware_peripherals_primitives::{InterruptControl, x86::Uart16550};

let uart = Uart16550::COM1;
unsafe {
    let saved = uart.enabled_interrupts_raw();
    uart.set_interrupts_raw(Uart16550::RX | Uart16550::LINE_STATUS);
    // Service the UART.
    uart.set_interrupts_raw(saved);
}
```

`enable_all_raw()` and `disable_all_raw()` apply to the selected bank. For
`x86::CpuInterrupts` this controls IF; for AArch64 `arm::CpuInterrupts` it
controls IRQ and FIQ on the current core. CPU masks, controller routing and
peripheral enables are independent. Disabling a source does not drain pending work.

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
PL031 alarm while masked, unmasked and acknowledged. Both kernels test CPU
mask changes with upstream delivery disabled and poll device interrupt status.
They do not install interrupt handlers.
