//! Multiboot entry and QEMU isa-debug-exit.
use hardware_peripherals_primitives::x86::port::out8;

pub const KERNEL_CODE_SELECTOR: u16 = 0x08;

core::arch::global_asm!(
    include_str!("boot.S"),
    kernel_main = sym super::kernel_main,
    kernel_code_selector = const KERNEL_CODE_SELECTOR,
);

pub fn exit(code: u8) -> ! {
    unsafe { out8(0xf4, code) };
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    exit(0x13)
}
