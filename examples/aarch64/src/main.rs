#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use hardware_peripherals_primitives::{
    DeviceConsume, DeviceProduce, DeviceRead, InterruptControl,
    arm::{CpuInterrupts, pl011::Pl011, pl031::Pl031},
};

global_asm!(
    ".section .text.boot,\"ax\"",
    ".global _start",
    "_start:",
    "msr daifset, #0xf",
    "ldr x0, =stack_top",
    "mov sp, x0",
    "bl kernel",
);

#[unsafe(no_mangle)]
extern "C" fn kernel() -> ! {
    // Single CPU, identity mapped QEMU virt devices, interrupts masked upstream.
    unsafe {
        // QEMU virt's GIC is still disabled. Exercise both DAIF bits independently.
        for mask in [CpuInterrupts::IRQ, CpuInterrupts::FIQ] {
            CpuInterrupts.set_interrupts_raw(mask);
            assert_eq!(CpuInterrupts.enabled_interrupts_raw(), mask);
        }
        CpuInterrupts.enable_all_raw();
        assert_eq!(CpuInterrupts.enabled_interrupts_raw(), CpuInterrupts::ALL);
        CpuInterrupts.disable_all_raw();
        assert_eq!(CpuInterrupts.enabled_interrupts_raw(), 0);
        let uart = Pl011::at_address(0x0900_0000);
        uart.init_raw(24_000_000, 115_200);
        // run.sh supplies one byte via the serial backend.
        uart.set_interrupts_raw(Pl011::RX | Pl011::RX_TIMEOUT);
        assert_eq!(uart.enabled_interrupts_raw(), Pl011::RX | Pl011::RX_TIMEOUT);
        assert!(uart.produce_raw(b'>').is_ok());
        let rx_status = 0x0900_0040 as *const u32;
        while rx_status.read_volatile() & (1 << 4) == 0 {
            core::hint::spin_loop();
        }
        uart.disable_all_raw();
        assert_eq!(uart.enabled_interrupts_raw(), 0);
        assert_eq!(rx_status.read_volatile() & (1 << 4), 0);
        assert_eq!(uart.consume_raw(), Some(0x5a));
        assert!(uart.consume_raw().is_none());

        let rtc = Pl031::at_address(0x0901_0000);
        let mut seconds = [0u32];
        assert!(rtc.read_raw(&mut seconds, ()).is_ok());
        assert!((1_704_067_200..1_704_067_220).contains(&seconds[0]));
        // Let the alarm fire while masked. Check the actual masked interrupt
        // status (MIS), not just the enable bit. run.sh bounds the wait.
        let mis = 0x0901_0018 as *const u32;
        rtc.disable_all_raw();
        rtc.clear_alarm_raw();
        rtc.set_alarm_raw(seconds[0] + 2);
        while !rtc.alarm_pending_raw() {
            core::hint::spin_loop();
        }
        assert_eq!(mis.read_volatile() & 1, 0);
        for enabled in [Pl031::ALARM, 0] {
            rtc.set_interrupts_raw(enabled);
            assert_eq!(mis.read_volatile() & 1, enabled as u32);
        }
        rtc.clear_alarm_raw();
        assert!(!rtc.alarm_pending_raw());
        for &byte in b"PASS: PL011 PL031\n" {
            while uart.produce_raw(byte).is_err() {
                core::hint::spin_loop();
            }
        }
    }
    exit(0)
}

// AArch64 semihosting SYS_EXIT_EXTENDED, ADP_Stopped_ApplicationExit.
fn exit(status: u64) -> ! {
    let args = [0x20026, status];
    unsafe { asm!("hlt #0xf000", in("x0") 0x20u64, in("x1") args.as_ptr(), options(noreturn)) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(1)
}
