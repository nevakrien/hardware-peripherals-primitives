# hardware-peripherals-primitives
Unsafe `no_std` primitives documenting common peripheral I/O patterns.

## Transfer buffers

`DeviceWrite` and `DeviceRead` each access one explicit buffer; `Extra` is
metadata, such as an offset, and cannot designate more buffers. For an operation
with both input and output, `DeviceTransfer` takes separate `tx` and `rx` slices.

`buffer_pool::BufferPool` provides a fixed number of initialized slots from
`&'static` storage, without allocation. `try_acquire` grants an exclusive CPU
lease. Submitting a lease consumes it and keeps its slot locked, even if the
pending handle is dropped or forgotten. A rejected submission frees its slots.
To reclaim a successful submission's leases, poll its ticket with
`Pending::poll`, or use `Pending::assume_complete` when you have separate
completion evidence (such as a matching interrupt report).

To return slots directly from an interrupt handler, record each `Buffer::as_ptr`
address before submission and call `Pending::detach` on success. Serialize that
handoff with the handler. When the handler confirms the matching operation has
finished and any writes are visible, it can call `BufferPool::release_ptr` for
each slot. An address alone cannot distinguish an old completion from a new
submission that reused the same slot.

The pool enforces buffer ownership, not hardware safety. Submission and
completion checks are still unsafe: callers must ensure hardware setup,
serialization, mapping, and cache coherency. The pool passes CPU addresses
unchanged; use a driver that accepts those addresses or translates them.

## Peripheral setup

Register-level setup lives with the peripheral: the 16550 and PL011 UARTs
provide `init_raw`, the PL031 provides `init_alarm_raw` (without changing the
running clock), and `Pic8259`, `Pit8254`, and `GicV2` expose their own setup
operations. The caller supplies board-specific addresses, clocks, and interrupt
routes. Installing a CPU interrupt table is separate from routing a device IRQ.

The x86 example uses firmware-configured VGA text mode, PS/2, and legacy IDE;
these primitives don't perform full bring-up for those devices.
`I8042::drain_output_raw` can discard stale PS/2 bytes before use, and
`PrimaryMaster::init_polled_raw` selects the ATA drive and disables its IRQ
without resetting the controller.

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

### Play with the Arm kernel

```sh
./examples/aarch64/run.sh --interactive
```

At the `>` prompt, type uppercase `Z` to complete the UART check. After `PASS`,
press `t` to run the masked-alarm demo again, `?` for help, or `q` to quit. No
Enter key is needed. If the guest hangs while you're experimenting, press
Ctrl+C to stop QEMU.

Try changing `ALARM_DELAY_SECONDS` in
[`examples/aarch64/src/main.rs`](examples/aarch64/src/main.rs) and rerun the
command to rebuild and boot your changes. Use a delay of at least two seconds
so the whole-second RTC does not reach the match before it is programmed.
