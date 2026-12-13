#![no_std]
#![no_main]

mod runtime;
use core::sync::atomic::{AtomicBool, Ordering};
use hardware_peripherals_primitives::{
    DeviceConsume, DeviceProduce, DeviceRead,
    arm::{gic::GicV2, pl011::Pl011, pl031::Pl031},
    interrupts::{self, IrqHandler, IrqTable},
};

const RTC: Pl031 = Pl031::at_address(0x0901_0000);
const RTC_IRQ: u16 = 32 + 2; // QEMU virt SPI 2
const ALARM_DELAY_SECONDS: u32 = 2;
const GIC: GicV2 = GicV2 {
    distributor: 0x0800_0000,
    cpu: 0x0801_0000,
};
static DELIVERED: AtomicBool = AtomicBool::new(false);

struct Timer;

impl IrqHandler for Timer {
    #[inline(always)]
    unsafe fn handle() {
        // Drop the level-triggered signal before the GIC dispatcher sends EOI.
        unsafe { RTC.clear_alarm_raw() };
        DELIVERED.store(true, Ordering::Relaxed);
    }
}

extern "C" fn kernel() -> ! {
    // Single CPU, identity mapped QEMU virt devices, interrupts masked upstream.
    unsafe {
        // QEMU virt's GIC is still disabled. Exercise both DAIF bits independently.
        for mask in [interrupts::IRQ, interrupts::FIQ] {
            interrupts::set(mask);
            let saved = interrupts::disable_all();
            assert_eq!(saved, mask);
            assert_eq!(interrupts::enabled(), 0);
            interrupts::set(saved);
            assert_eq!(interrupts::enabled(), mask);
        }
        interrupts::enable_all();
        assert_eq!(interrupts::disable_all(), interrupts::ALL);
        let uart = Pl011::at_address(0x0900_0000);
        uart.init_raw(24_000_000, 115_200);
        // Check the boot clock before waiting for serial input from the host.
        let mut seconds = [0u32];
        assert!(RTC.read_raw(&mut seconds, ()).is_ok());
        assert!((1_704_067_200..1_704_067_220).contains(&seconds[0]));
        // run.sh supplies 'Z' automatically in smoke mode.
        uart.rx_interrupt_raw(true);
        assert!(uart.produce_raw(b'>').is_ok());
        while !uart.rx_asserted_raw() {
            core::hint::spin_loop();
        }
        uart.rx_interrupt_raw(false);
        assert!(!uart.rx_asserted_raw());
        assert_eq!(uart.consume_raw(), Some(0x5a));
        assert!(uart.consume_raw().is_none());

        static mut TABLE: IrqTable = IrqTable::new(GIC);
        let table = &mut *(&raw mut TABLE);
        table.set_irq::<Timer>(RTC_IRQ);
        table.load_raw();
        GIC.enable_spi_raw(RTC_IRQ);
        pending_alarm();
        serial_write(uart, b"PASS: PL011 PL031\n");
        #[cfg(feature = "interactive")]
        console(uart);
    }
    runtime::exit(0)
}

// Call on the boot CPU with the RTC IRQ installed and routed, and CPU IRQs masked.
unsafe fn pending_alarm() {
    unsafe {
        DELIVERED.store(false, Ordering::Relaxed);
        RTC.init_alarm_raw();
        let mut seconds = [0u32];
        assert!(RTC.read_raw(&mut seconds, ()).is_ok());
        RTC.set_alarm_raw(seconds[0].wrapping_add(ALARM_DELAY_SECONDS));

        // The alarm can latch while its device interrupt is masked. Poll raw
        // status rather than the interrupt signal, which must still be low.
        while !RTC.alarm_pending_raw() {
            core::hint::spin_loop();
        }
        assert!(!RTC.alarm_asserted_raw());

        // Unmask at the RTC. The signal reaches the GIC, but the CPU still
        // has IRQs masked, so the handler has not run.
        RTC.alarm_interrupt_raw(true);
        assert!(RTC.alarm_asserted_raw());
        assert!(!DELIVERED.load(Ordering::Relaxed));

        // Now allow CPU delivery. Wait for the handler's flag, not just the
        // mask change; clearing the mask does not wait for pending work.
        interrupts::set(interrupts::IRQ);
        while !DELIVERED.load(Ordering::Relaxed) {
            core::hint::spin_loop();
        }
        interrupts::disable_all();
        RTC.alarm_interrupt_raw(false);
        assert!(!RTC.alarm_pending_raw());
    }
}

unsafe fn serial_write(uart: Pl011, text: &[u8]) {
    for &byte in text {
        while unsafe { uart.produce_raw(byte) }.is_err() {
            core::hint::spin_loop();
        }
    }
}

#[cfg(feature = "interactive")]
unsafe fn console(uart: Pl011) {
    const HELP: &[u8] = b"t: trigger RTC alarm | ?: help | q: quit\r\n";
    unsafe {
        serial_write(uart, b"\r\n");
        serial_write(uart, HELP);
        loop {
            match uart.consume_raw() {
                Some(b't') => {
                    serial_write(uart, b"Waiting for a masked RTC alarm...\r\n");
                    pending_alarm();
                    serial_write(uart, b"RTC IRQ handled after unmasking.\r\n");
                }
                Some(b'q') => return,
                Some(b'\r' | b'\n') => {}
                Some(_) => serial_write(uart, HELP),
                None => core::hint::spin_loop(),
            }
        }
    }
}
