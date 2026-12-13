use core::arch::asm;

use crate::virtual_memory::PAGE_SIZE;

pub(crate) const ROOT_ADDRESS_BITS: u32 = 40;

pub(crate) unsafe fn read_root() -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        asm!("mrrc p15, 0, {}, {}, c2", out(reg) low, out(reg) high, options(nostack, preserves_flags));
    }
    (u64::from(high) << 32) | u64::from(low)
}

// Declare the minimum ISA in each block so the v7 barriers assemble even
// on Rust targets that default to ARMv6. Callers still need LPAE hardware.
pub(crate) unsafe fn write_root(root: u64) {
    unsafe {
        asm!(
            ".arch armv7-a",
            "dsb sy",
            "mcrr p15, 0, {low}, {high}, c2", // TTBR0 (LPAE)
            "isb",
            "mcr p15, 0, {zero}, c8, c7, 0",  // TLBIALL (local)
            "dsb sy",
            "isb",
            zero = in(reg) 0u32, low = in(reg) root as u32, high = in(reg) (root >> 32) as u32,
            options(nostack, preserves_flags)
        );
    }
}

pub(crate) unsafe fn invalidate_page(address: usize) {
    let page = address & !(PAGE_SIZE - 1);
    unsafe {
        asm!(
            ".arch armv7-a",
            "dsb sy",
            "mcr p15, 0, {page}, c8, c7, 3", // TLBIMVAA (local, all ASIDs)
            "dsb sy",
            "isb",
            page = in(reg) page, options(nostack, preserves_flags)
        );
    }
}

pub(crate) unsafe fn flush() {
    unsafe {
        asm!(
            ".arch armv7-a",
            "dsb sy",
            "mcr p15, 0, {zero}, c8, c7, 0",
            "dsb sy",
            "isb",
            zero = in(reg) 0u32, options(nostack, preserves_flags)
        );
    }
}
