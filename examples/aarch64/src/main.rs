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
const GIC: GicV2 = GicV2 {
    distributor: 0x0800_0000,
    cpu: 0x0801_0000,
};
static DELIVERED: AtomicBool = AtomicBool::new(false);

struct Timer;

impl IrqHandler for Timer {
    #[inline(always)]
    unsafe fn handle() {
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
        // run.sh supplies one byte via the serial backend.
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
        let rtc = RTC;
        let mut seconds = [0u32];
        assert!(rtc.read_raw(&mut seconds, ()).is_ok());
        assert!((1_704_067_200..1_704_067_220).contains(&seconds[0]));
        // Let the alarm fire while masked. run.sh bounds the wait.
        rtc.alarm_interrupt_raw(false);
        rtc.clear_alarm_raw();
        rtc.set_alarm_raw(seconds[0] + 2);
        while !rtc.alarm_pending_raw() {
            core::hint::spin_loop();
        }
        assert!(!rtc.alarm_asserted_raw());
        rtc.alarm_interrupt_raw(true);
        assert!(rtc.alarm_asserted_raw());
        assert!(!DELIVERED.load(Ordering::Relaxed));
        interrupts::set(interrupts::IRQ);
        while !DELIVERED.load(Ordering::Relaxed) {
            core::hint::spin_loop();
        }
        interrupts::disable_all();
        rtc.alarm_interrupt_raw(false);
        assert!(!rtc.alarm_pending_raw());
        for &byte in b"PASS: PL011 PL031\n" {
            while uart.produce_raw(byte).is_err() {
                core::hint::spin_loop();
            }
        }
    }
    runtime::exit(0)
}
