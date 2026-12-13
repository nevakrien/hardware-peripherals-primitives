//! Current-core interrupt enables. Set bits always mean enabled. This affects
//! neither other cores nor device/controller masks, NMIs or synchronous faults.
//! Keep the compiler memory barrier implicit in `asm!` around mask changes.

use core::arch::asm;

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod arch {
    use super::asm;

    pub const IF: usize = 1 << 9;
    pub const ALL: usize = IF;

    #[inline]
    pub(super) unsafe fn read<const DISABLE: bool>() -> usize {
        let flags: usize;
        unsafe {
            if DISABLE {
                asm!("pushf", "cli", "pop {}", out(reg) flags);
            } else {
                asm!("pushf", "pop {}", out(reg) flags, options(preserves_flags));
            }
        }
        flags & IF
    }

    #[inline]
    pub(super) unsafe fn write(mask: usize) {
        unsafe {
            if mask & IF != 0 {
                // Keep the instruction following STI inside the asm block.
                asm!("sti", "nop", options(nostack));
            } else {
                asm!("cli", options(nostack));
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
mod arch {
    use super::asm;

    pub const IRQ: usize = 1 << 7;
    pub const FIQ: usize = 1 << 6;
    pub const ALL: usize = IRQ | FIQ;

    #[inline]
    pub(super) unsafe fn read<const DISABLE: bool>() -> usize {
        let daif: usize;
        unsafe {
            if DISABLE {
                asm!("mrs {}, daif", "msr daifset, #3", out(reg) daif, options(nostack));
            } else {
                asm!("mrs {}, daif", out(reg) daif, options(nostack));
            }
        }
        !daif & ALL
    }

    #[inline]
    pub(super) unsafe fn write(mask: usize) {
        unsafe {
            match mask & ALL {
                0 => asm!("msr daifset, #3", options(nostack)),
                IRQ => asm!("msr daifset, #1", "msr daifclr, #2", options(nostack)),
                FIQ => asm!("msr daifset, #2", "msr daifclr, #1", options(nostack)),
                _ => asm!("msr daifclr, #3", options(nostack)),
            }
        }
    }
}

pub use arch::*;

/// Read the enabled subset of [`ALL`], not the pending interrupt status.
///
/// # Safety
/// Requires permission to read CPU interrupt state.
#[inline]
pub unsafe fn enabled() -> usize {
    unsafe { arch::read::<false>() }
}

/// Disable all maskable interrupt classes and return their previous enables.
/// Restore with [`set`] in reverse nesting order on the same core.
///
/// # Safety
/// Requires privileged access. Prevent migration and ensure the masked region
/// can make progress without interrupts. An interrupt can precede the disable.
#[inline]
pub unsafe fn disable_all() -> usize {
    unsafe { arch::read::<true>() }
}

/// Replace the enabled subset of [`ALL`]. Other bits are ignored.
/// Pending eligible interrupts may run immediately; this does not drain them.
///
/// # Safety
/// Requires privileged access and valid handlers for any deliverable sources.
/// Respect enclosing critical sections and restore saved masks on the same core.
#[inline]
pub unsafe fn set(mask: usize) {
    unsafe { arch::write(mask) }
}

/// Enable all maskable interrupt classes on this core.
///
/// # Safety
/// Same requirements as [`set`] with [`ALL`].
#[inline]
pub unsafe fn enable_all() {
    unsafe { set(ALL) }
}
