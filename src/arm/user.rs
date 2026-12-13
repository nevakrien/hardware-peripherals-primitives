use core::{arch::naked_asm, mem::offset_of};

/// Integer state for an exception return to AArch64 EL0. Public fields are
/// not validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Context {
    /// X0 through X30, in order.
    pub regs: [usize; 31],
    pub pc: usize,
    pub sp: usize,
    /// Saved PSTATE, as written to SPSR_EL1. This must select AArch64 EL0t.
    pub pstate: usize,
}

impl Context {
    /// Initialize zeroed integer registers and select EL0t with DAIF masked.
    pub const fn initial(pc: usize, sp: usize) -> Self {
        Self {
            regs: [0; 31],
            pc,
            sp,
            pstate: 0x3c0,
        }
    }
}

/// Compute AAPCS64 function-entry SP from an exclusive stack top. This does
/// not write the stack or set X30; a returning function needs a valid X30.
pub const fn function_entry_stack(top: usize) -> Option<usize> {
    Some(top & !15)
}

/// Restore all integer registers and enter user mode with `eret`. Set SP_EL1
/// to `kernel_sp` so the next EL0 trap lands on the caller's kernel stack.
///
/// # Safety
/// Call at EL1 using SP_EL1, with the target address space and trap vectors
/// already installed. Keep asynchronous entry excluded or safe throughout
/// the transition. `kernel_sp` must be the 16-byte-aligned top of a writable kernel
/// stack, and `context` must reside in stable kernel memory until the return.
/// Validate that PSTATE selects AArch64 EL0t with supported, appropriate bits
/// and that PC and SP are aligned user addresses appropriate to the task.
/// The caller must arrange TLS, debug, FP/SIMD and other extension state.
#[unsafe(naked)]
pub unsafe extern "C" fn restore_raw(_context: &Context, _kernel_sp: usize) -> ! {
    naked_asm!(
        "ldr x2, [x0, #{pc}]", "msr elr_el1, x2",
        "ldr x2, [x0, #{sp}]", "msr sp_el0, x2",
        "ldr x2, [x0, #{pstate}]", "msr spsr_el1, x2",
        "ldp x2, x3, [x0, #16]", "ldp x4, x5, [x0, #32]",
        "ldp x6, x7, [x0, #48]", "ldp x8, x9, [x0, #64]",
        "ldp x10, x11, [x0, #80]", "ldp x12, x13, [x0, #96]",
        "ldp x14, x15, [x0, #112]", "ldp x16, x17, [x0, #128]",
        "ldp x18, x19, [x0, #144]", "ldp x20, x21, [x0, #160]",
        "ldp x22, x23, [x0, #176]", "ldp x24, x25, [x0, #192]",
        "ldp x26, x27, [x0, #208]", "ldp x28, x29, [x0, #224]",
        "ldr x30, [x0, #240]", "mov sp, x1", "ldp x0, x1, [x0]", "eret",
        pc = const offset_of!(Context, pc), sp = const offset_of!(Context, sp),
        pstate = const offset_of!(Context, pstate),
    );
}
