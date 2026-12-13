#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::panic::PanicInfo;
use hardware_peripherals_primitives::InterruptControl;
use hardware_peripherals_primitives::x86::{
    CpuInterrupts, Uart16550, VgaText, ata::PrimaryMaster, i8042::I8042,
};
use hardware_peripherals_primitives::{DeviceConsume, DeviceProduce, DeviceRead, DeviceWrite};

global_asm!(include_str!("boot.S"), kernel_main = sym kernel_main);

extern "C" fn kernel_main() -> ! {
    // Mask both legacy PICs before testing IF; this kernel has no IDT.
    unsafe {
        outb(0x21, 0xff);
        outb(0xa1, 0xff);
        CpuInterrupts.enable_all_raw();
        assert_eq!(CpuInterrupts.enabled_interrupts_raw(), CpuInterrupts::IF);
        CpuInterrupts.disable_all_raw();
        assert_eq!(CpuInterrupts.enabled_interrupts_raw(), 0);
    }
    if !uart_loopback() {
        exit(0x11);
    }
    if !vga_round_trip() {
        exit(0x12);
    }
    // Firmware initialized the keyboard. Drain stale bytes before echo.
    unsafe {
        while I8042.consume_raw().is_some() {}
        if !(0..100_000).any(|_| I8042.produce_raw(0xee).is_ok())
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
        if PrimaryMaster.read_raw(&mut words, 1).is_err()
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
        outb(0x3fb, 0x80); // DLAB set
        outb(0x3f8, 1); // Divisor 1 (115200 baud)
        outb(0x3f9, 0);
        outb(0x3fb, 0x03); // 8N1, DLAB clear
        outb(0x3f9, 0); // Disable UART interrupts
        outb(0x3fa, 0x07); // Enable and clear FIFOs
        outb(0x3fc, 0x10); // Internal loopback
        uart.set_interrupts_raw(Uart16550::RX);
        let pending = uart.consume_raw().is_none()
            && uart.produce_raw(0xa5).is_ok()
            && (0..100_000).any(|_| inb(0x3fa) & 0xf == 4);
        uart.disable_all_raw();
        let passed = pending
            && inb(0x3fa) & 1 == 1
            && (0..100_000)
                .find_map(|_| uart.consume_raw())
                .is_some_and(|byte| byte == 0xa5)
            && uart.consume_raw().is_none();
        outb(0x3fc, 0); // Leave loopback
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
        // Prevent optimization from forwarding the previous write to the read.
        asm!("", options(nostack, preserves_flags));
        VgaText.read_raw(&mut readback, OFFSET).is_ok() && readback == cells
    }
}

unsafe fn inb(port: u16) -> u8 {
    let value;
    unsafe { asm!("in al, dx", in("dx") port, out("al") value, options(nostack)) }
    value
}

unsafe fn outb(port: u16, value: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nostack)) }
}

fn exit(code: u8) -> ! {
    unsafe { outb(0xf4, code) };
    loop {
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) }
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    exit(0x13)
}
