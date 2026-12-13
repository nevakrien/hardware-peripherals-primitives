//! Port I/O. These operations act as compiler barriers for memory accesses.

use core::arch::asm;

/// # Safety
/// Requires port access permission and a valid, serialized byte read, including
/// any side effects such as clearing latched status or consuming FIFO data.
#[inline(always)]
pub unsafe fn in8(port: u16) -> u8 {
    let value;
    unsafe { asm!("in al, dx", in("dx") port, out("al") value, options(nostack, preserves_flags)) };
    value
}

/// # Safety
/// Requires permission and a valid, serialized word read from this device.
#[inline(always)]
pub unsafe fn in16(port: u16) -> u16 {
    let value;
    unsafe { asm!("in ax, dx", in("dx") port, out("ax") value, options(nostack, preserves_flags)) };
    value
}

/// # Safety
/// Requires permission and a valid, serialized byte write. Meet all device
/// requirements for the operation triggered by `value`.
#[inline(always)]
pub unsafe fn out8(port: u16, value: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nostack, preserves_flags)) };
}

/// # Safety
/// Requires permission and a valid, serialized word write to this device.
pub unsafe fn out16(port: u16, value: u16) {
    unsafe { asm!("out dx, ax", in("dx") port, in("ax") value, options(nostack, preserves_flags)) };
}

/// # Safety
/// Requires permission and a valid, serialized doubleword write to this device.
pub unsafe fn out32(port: u16, value: u32) {
    unsafe {
        asm!("out dx, eax", in("dx") port, in("eax") value, options(nostack, preserves_flags))
    };
}
