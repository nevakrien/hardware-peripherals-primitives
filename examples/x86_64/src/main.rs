#![no_std]
#![no_main]

mod runtime;
use core::sync::atomic::{AtomicBool, Ordering};
use hardware_peripherals_primitives::interrupts::{self, IrqHandler, IrqTable};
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
    exit(0x10);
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
    let cells = [0x1f4f, 0x2e4b];
    let mut readback = [0; 2];
    let vram = (0xb8000 + OFFSET * 2) as *const [u16; 2];
    // GRUB leaves VGA in text mode; VGA and stack are identity-mapped.
    unsafe {
        // Check the write against actual VGA memory, independently of read_raw.
        if VgaText.write_raw(&cells, OFFSET).is_err() || vram.read_volatile() != cells {
            return false;
        }
        // Change the cells independently so a stale read cannot pass.
        let reversed = [cells[1], cells[0]];
        vram.cast_mut().write_volatile(reversed);
        VgaText.read_raw(&mut readback, OFFSET).is_ok() && readback == reversed
    }
}
