#![no_std]
#![no_main]

mod runtime;
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use hardware_peripherals_primitives::{
    DeviceConsume, DeviceProduce, DeviceRead,
    arm::{gic::GicV2, pl011::Pl011, pl031::Pl031},
    interrupts::{self, IrqHandler, IrqTable},
    virtual_memory as vm,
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
    address_space_switch();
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

fn address_space_switch() {
    #[repr(align(4096))]
    struct L1([AtomicU64; 512]);
    static FIRST: L1 = L1([const { AtomicU64::new(0) }; 512]);
    static SECOND: L1 = L1([const { AtomicU64::new(0) }; 512]);

    const RAM: u64 = 0x4000_0000;
    // L1[1] identity-maps the kernel with a 1 GiB block: AF, inner shareable,
    // normal memory (MAIR index 0), EL1 read/write, no EL0 execution or access.
    const BLOCK: u64 = RAM | (1 << 54) | (1 << 10) | (3 << 8) | 1;
    // 39-bit VA, 4 KiB granules, WBWA inner shareable walks, TTBR1 disabled.
    const TCR: u64 = 25 | (1 << 8) | (1 << 10) | (3 << 12) | (25 << 16) | (1 << 23) | (2 << 30);

    // This guest starts at EL1 with the MMU off, on one CPU with IRQs masked.
    // Code, stack, and both tables are in RAM. Don't touch MMIO while enabled.
    unsafe {
        let sctlr: u64;
        asm!("mrs {}, sctlr_el1", out(reg) sctlr);
        assert_eq!(sctlr & 1, 0);
        FIRST.0[1].store(BLOCK, Ordering::Relaxed);
        SECOND.0[1].store(BLOCK, Ordering::Relaxed);
        let first = vm::Root::new(FIRST.0.as_ptr() as u64).unwrap();
        let second = vm::Root::new(SECOND.0.as_ptr() as u64).unwrap();
        asm!(
            "dsb ishst", "msr mair_el1, {mair}", "msr tcr_el1, {tcr}",
            "msr ttbr0_el1, {root}", "isb", "tlbi vmalle1", "dsb ish", "isb",
            "msr sctlr_el1, {sctlr}", "isb",
            mair = in(reg) 0xffu64, tcr = in(reg) TCR,
            root = in(reg) first.physical_address(), sctlr = in(reg) sctlr | 1,
            options(nostack, preserves_flags)
        );
        vm::switch_root(second);
        assert_eq!(vm::current_root(), second);
        vm::invalidate_page_local(SECOND.0.as_ptr() as usize);
        vm::flush_local();
        vm::switch_root(first);
        assert_eq!(vm::current_root(), first);
        asm!("dsb sy", "msr sctlr_el1, {}", "isb", in(reg) sctlr, options(nostack, preserves_flags));
    }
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
