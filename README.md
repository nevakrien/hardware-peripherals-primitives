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

## CPU graphics

`scanout::CpuScanout` presents CPU-written pixel RAM, without involving GPU
rendering. `FixedFramebuffer` works on Arm and x86 with the same implementation:
boot/platform code supplies an already-configured, mapped 32-bit linear
framebuffer, its dimensions, pixel format, and stride (in words). Present copies
packed source rows into it synchronously and may tear. It has no flip or IRQ
support, and deinit stops copying, not the hardware's scanout of that aperture.

The ISA supplies none of the display configuration. A page-flip backend needs
controller-specific setup, device mappings, and retirement reporting. A queued
source must stay reserved until matching retirement or successful deinit; neither
vblank nor a reported access fault releases it.

`scanout::mailbox::Mailbox<D, N>` adds latest-frame-wins buffering without
allocation. After unsafe setup, `present` takes a drawing closure, and
`try_acquire` hands out independent `FrameGuard`s through `&self`. A guard
returns its slot on drop unless submitted. IRQ handling retires hardware-held
slots; call `flush` after draining events to send the newest pending frame.
Use explicit `shutdown` before reclaiming the backing memory.

The optional raw checkout API uses CPU pointer equality, not generation IDs.
`frame_status` is a snapshot of a slot, not a submission receipt. An OS must
track who owns each current checkout and take away userspace access before
submitting or canceling it; pointer equality alone cannot reject stale requests
after reuse.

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

## Virtual memory and syscalls

`virtual_memory` supports x86-64, 32-bit x86 with PAE, AArch64, and
Armv7-A-compatible CPUs with LPAE. All backends use 4 KiB leaf pages and
untagged address spaces (PCID off, or ASID zero). Legacy non-PAE x86 paging
and ARM32 short descriptors are not supported. Virtual addresses use `usize`;
physical addresses and leaf entries stay 64-bit even on the 32-bit targets.

`current_root` and `switch_root` let a kernel switch between process and
kernel-only roots. The switch changes CR3 on x86 or TTBR0 on Arm; it does
**not** change privilege level. Roots must be page-aligned and, on x86 PAE,
below 4 GiB. The running kernel must remain mapped across the switch. Arm
kernels using TTBR1 can switch to an empty lower table while no process is active.

To change a process's permissions, locate its existing 4 KiB leaf entry and
call `set_permissions`. This edits the page table, not the TLB. Then use
`invalidate_page_local` on each CPU using the mapping, or ensure its stale
translations will be flushed before it can use the mapping again.
`flush_local` guarantees a flush of non-global translations only. Page-table
allocation, walks, synchronization, and cross-core shootdowns are kernel work.

`virtual_memory::range_offsets` checks that an address and length fit inside
a caller-supplied region and returns offsets into its backing storage. It
does not check mappings or permissions.

`syscall::Syscall` provides the same six-word calling interface on both 64-bit targets,
using the native Linux register conventions but leaving syscall numbers and
return values to the kernel. On x86-64, `configure_entry_raw` points `SYSCALL`
at a caller-supplied assembly entry stub. On AArch64, `is_svc0` helps recognize
the call in a kernel's lower-EL AArch64 synchronous vector. These are not
drop-in handlers: the kernel owns register saving, dispatch, and a validated
return to userspace. The existing IRQ examples are kernel-only and do not
install syscall handlers.

`user::Context` holds the architecture's integer user register state.
`user::restore_raw` restores it and enters ring 3 or AArch64 EL0, whether for
first launch or after a trap. The kernel validates the context and provides
the mappings, permissions, and trap setup; the restore does not load a
program or manage TLS or FP/SIMD state. `user::function_entry_stack` computes
the stack pointer for direct entry into a native ABI function, not an ELF
process startup stack.

## Bare-metal QEMU examples

### CPU graphics and userspace `cat`

The [CPU kernel example](examples/cpu-kernel/README.md) boots the same kernel
source on x86-64 and AArch64, loads `cat` from a read-only FAT16 disk, and
displays its output in a CPU-rendered framebuffer. Run it with:

```sh
./examples/cpu-kernel/run.sh x86_64
./examples/cpu-kernel/run.sh aarch64
```

`qemu_bootstrap::start!(kernel)` gives both QEMU targets the same Rust kernel
entry point. The opt-in `single-task-runtime` feature provides
`single_task::entry!(Kernel)` and `single_task::enter_raw` to run one
fixed-layout userspace program on that bootstrap. These helpers are separate
from the general `syscall` and `virtual_memory` primitives. The example owns
the hardware-to-`BlockRead` adapter, syscall numbers, file-descriptor policy,
and console layout.

### Peripheral smoke tests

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
PL011. The x86 kernel uses PIT channel 0 and the master PIC. Both kernels
check a round trip between two page-table roots and the local TLB operations.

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
