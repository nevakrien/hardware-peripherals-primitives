//! QEMU virt bootstrap and semihosting exit.
use core::arch::{asm, global_asm};

global_asm!(
    ".section .text.boot,\"ax\"",
    ".global _start",
    "_start:",
    "msr daifset, #0xf",
    "ldr x0, =stack_top",
    "mov sp, x0",
    "bl {}",
    sym super::kernel,
);

pub fn exit(status: u64) -> ! {
    let args = [0x20026, status];
    unsafe { asm!("hlt #0xf000", in("x0") 0x20u64, in("x1") args.as_ptr(), options(noreturn)) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    exit(1)
}
