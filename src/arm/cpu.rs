use crate::InterruptControl;
use core::arch::asm;

/// Current AArch64 PE at a privileged exception level with DAIF access.
/// Controls PSTATE.I/F only. Routing to higher exception levels still applies.
#[derive(Clone, Copy)]
pub struct CpuInterrupts;

impl CpuInterrupts {
    pub const IRQ: usize = 1 << 7;
    pub const FIQ: usize = 1 << 6;
}

// SAFETY: Invert only I/F. Mask both before selectively unmasking so we
// never enable a source absent from both the old and requested sets.
unsafe impl InterruptControl for CpuInterrupts {
    const ALL: usize = Self::IRQ | Self::FIQ;

    unsafe fn enabled_interrupts_raw(self) -> usize {
        let daif: usize;
        unsafe { asm!("mrs {}, daif", out(reg) daif, options(nostack)) };
        !daif & Self::ALL
    }

    unsafe fn set_interrupts_raw(self, enabled: usize) {
        unsafe {
            asm!("msr daifset, #3", options(nostack));
            match enabled & Self::ALL {
                Self::IRQ => asm!("msr daifclr, #2", options(nostack)),
                Self::FIQ => asm!("msr daifclr, #1", options(nostack)),
                Self::ALL => asm!("msr daifclr, #3", options(nostack)),
                _ => {}
            }
        }
    }
}
