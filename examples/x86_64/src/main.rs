#![no_std]
#![no_main]

mod runtime;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use hardware_peripherals_primitives::buffer_pool::BufferPool;
use hardware_peripherals_primitives::interrupts::{self, IrqHandler, IrqTable};
use hardware_peripherals_primitives::virtual_memory as vm;
use hardware_peripherals_primitives::x86::{
    Uart16550, VgaText, ata::PrimaryMaster, i8042::I8042, pic::Pic8259, pit::Pit8254,
};
use hardware_peripherals_primitives::{DeviceConsume, DeviceProduce, DeviceRead, DeviceWrite};
use runtime::exit;

static DELIVERED: AtomicBool = AtomicBool::new(false);
const PIC_BASE: u8 = 32;
const PIT_TICKS: u16 = 0x4000; // About 14 ms at the PC PIT input clock.

struct Timer;

impl IrqHandler for Timer {
    #[inline(always)]
    unsafe fn handle() {
        // Close the PIC route, then complete the one in-service IRQ.
        unsafe {
            Pic8259.enable_master_raw(0);
            Pic8259.end_master_raw();
        }
        DELIVERED.store(true, Ordering::Relaxed);
    }
}

fn pending_timer() {
    // Only IRQ0 can reach this single-core guest. Install a 64-bit interrupt
    // gate for vector 32, using the kernel code selector from boot.S.
    static mut TABLE: IrqTable = IrqTable::new(runtime::KERNEL_CODE_SELECTOR);
    unsafe {
        let table = &mut *(&raw mut TABLE);
        table.set_irq::<Timer>(u16::from(PIC_BASE)); // IRQ0 is the first PIC vector.
        table.load_raw();
        Pic8259.init_master_raw(PIC_BASE);
        interrupts::enable_all();
        let saved = interrupts::disable_all();
        assert_eq!(saved, interrupts::IF);

        // Open the PIC route while the CPU's IF is still clear. The PIT can
        // raise IRQ0 and the PIC can latch it, but the handler cannot run yet.
        Pic8259.enable_master_raw(Pic8259::TIMER);
        Pit8254.one_shot_raw(PIT_TICKS);
        while Pic8259.pending_master_raw() & Pic8259::TIMER == 0 {
            core::hint::spin_loop();
        }

        // Exiting the inner critical section must leave the outer one masked.
        let nested = interrupts::disable_all();
        interrupts::set(nested);
        assert_eq!(interrupts::enabled(), 0);
        assert!(!DELIVERED.load(Ordering::Relaxed));

        // Restoring IF lets the CPU take the already-pending IRQ. Wait for
        // the handler's flag instead of assuming it ran before set returned.
        interrupts::set(saved);
        while !DELIVERED.load(Ordering::Relaxed) {
            core::hint::spin_loop();
        }
        interrupts::disable_all();
    }
}

extern "C" fn kernel_main() -> ! {
    address_space_switch();
    pending_timer();
    if !uart_loopback() {
        exit(0x11);
    }
    if !vga_round_trip() {
        exit(0x12);
    }
    // Firmware initialized the controller and keyboard. Discard stale bytes
    // before sending the echo command, which is the test itself.
    unsafe {
        if I8042.drain_output_raw(256).is_err()
            || !(0..100_000).any(|_| I8042.produce_raw(0xee).is_ok())
            || !(0..100_000)
                .find_map(|_| I8042.consume_raw())
                .is_some_and(|r| {
                    r.byte == 0xee && !r.auxiliary() && !r.timeout() && !r.parity_error()
                })
        {
            exit(0x14);
        }
        // run.sh seeds sector 1 with a repeating little-endian byte ramp.
        let mut words = [0u16; 256];
        if PrimaryMaster.init_polled_raw().is_err()
            || PrimaryMaster.read_raw(&mut words, 1).is_err()
            || words
                .iter()
                .enumerate()
                .any(|(i, &w)| w != u16::from_le_bytes([(2 * i) as u8, (2 * i + 1) as u8]))
        {
            exit(0x15);
        }
    }
    abort_during_submission();
}

fn address_space_switch() {
    #[repr(align(4096))]
    struct Pml4([AtomicU64; 512]);
    static ALTERNATE: Pml4 = Pml4([const { AtomicU64::new(0) }; 512]);

    // boot.S maps this whole kernel via the single PML4[0] branch with
    // paging enabled, no PCID and default CR3 cache flags. All physical
    // addresses in use here are identity-mapped. The guest has one CPU.
    unsafe {
        let boot = vm::current_root();
        let entry = &*(boot.physical_address() as *const AtomicU64);
        ALTERNATE.0[0].store(entry.load(Ordering::Relaxed), Ordering::Relaxed);
        let alternate = vm::Root::new(ALTERNATE.0.as_ptr() as u64).unwrap();
        assert_ne!(alternate, boot);
        vm::switch_root(alternate);
        assert_eq!(vm::current_root(), alternate);
        vm::invalidate_page_local(ALTERNATE.0.as_ptr() as usize);
        vm::flush_local();
        vm::switch_root(boot);
        assert_eq!(vm::current_root(), boot);
    }
}

static PANIC_POOL: BufferPool<u8, 1, 1> = BufferPool::new(0);

fn abort_during_submission() -> ! {
    #[derive(Clone, Copy)]
    struct PanickingWrite;

    // SAFETY: This mock never accesses the buffer or starts actual I/O.
    unsafe impl DeviceWrite for PanickingWrite {
        type Item = u8;
        type Extra = ();
        type Ticket = ();
        type Error = ();

        unsafe fn write_raw(self, _: *const [u8], (): ()) -> Result<(), ()> {
            panic!("buffer pool abort smoke test");
        }
    }

    let slot = PANIC_POOL.try_acquire().unwrap();
    let _ = unsafe { slot.submit_write(PanickingWrite, ()) };
    exit(0x16); // The driver must reach the panic handler, not return.
}

fn uart_loopback() -> bool {
    let uart = Uart16550::COM1;
    // Only this core can access COM1, and interrupts are disabled.
    unsafe {
        uart.init_raw(1, true);
        uart.rx_interrupt_raw(true);
        let pending = uart.consume_raw().is_none()
            && uart.produce_raw(0xa5).is_ok()
            && (0..100_000).any(|_| uart.interrupt_id_raw() == Some(Uart16550::RX_READY));
        uart.rx_interrupt_raw(false);
        let passed = pending
            && uart.interrupt_id_raw().is_none()
            && (0..100_000)
                .find_map(|_| uart.consume_raw())
                .is_some_and(|byte| byte == 0xa5)
            && uart.consume_raw().is_none();
        uart.set_loopback_raw(false);
        passed
    }
}

fn vga_round_trip() -> bool {
    const OFFSET: usize = 80;
    static POOL: BufferPool<u16, 2, 1> = BufferPool::new(0);
    let cells = [0x1f4f, 0x2e4b];
    let mut buffer = POOL.try_acquire().unwrap();
    buffer.as_mut_slice().copy_from_slice(&cells);
    let vram = (0xb8000 + OFFSET * 2) as *const [u16; 2];
    // GRUB leaves VGA in text mode; VGA and pool RAM are identity-mapped.
    unsafe {
        let Ok(written) = buffer.submit_write(VgaText, OFFSET) else {
            return false;
        };
        // Check the write against actual VGA memory, independently of read_raw.
        if POOL.try_acquire().is_some() || vram.read_volatile() != cells {
            return false;
        }
        // VgaText implements SynchronousWrite and SynchronousRead.
        let buffer = written.assume_complete();
        // Change the cells independently so a stale read cannot pass.
        let reversed = [cells[1], cells[0]];
        vram.cast_mut().write_volatile(reversed);
        let Ok(read) = buffer.submit_read(VgaText, OFFSET) else {
            return false;
        };
        read.assume_complete().as_slice() == reversed
    }
}
