//! Raw 64-bit syscall register ABI, with up to six machine-word arguments.
//! Numbers and result meanings belong to the kernel. The register conventions
//! match native Linux, but nothing here depends on Linux syscall numbers.

use core::arch::asm;

/// The register values a userspace caller passes to a kernel entry stub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Syscall {
    pub number: usize,
    pub args: [usize; 6],
}

impl Syscall {
    /// Invoke the kernel and return the raw result word (including any error
    /// representation chosen by the kernel).
    ///
    /// On x86-64: `syscall`, number/result in RAX, args in RDI, RSI, RDX,
    /// R10, R8, R9; RCX and R11 are clobbered. On AArch64: `svc #0`, number
    /// in X8, args in X0–X5, result in X0.
    ///
    /// # Safety
    /// Run from userspace under a kernel implementing this ABI. Apart from
    /// the result and the listed clobbers, it must restore user registers and
    /// the stack according to the ABI. The caller must uphold the selected
    /// syscall's memory, pointer, ownership and other requirements.
    #[inline]
    pub unsafe fn invoke_raw(self) -> usize {
        let [a, b, c, d, e, f] = self.args;
        let result: usize;
        #[cfg(target_arch = "x86_64")]
        unsafe {
            asm!(
                "syscall",
                inlateout("rax") self.number => result,
                in("rdi") a, in("rsi") b, in("rdx") c,
                in("r10") d, in("r8") e, in("r9") f,
                lateout("rcx") _, lateout("r11") _,
            );
        }
        #[cfg(target_arch = "aarch64")]
        unsafe {
            asm!(
                "svc #0",
                in("x8") self.number,
                inlateout("x0") a => result, in("x1") b, in("x2") c,
                in("x3") d, in("x4") e, in("x5") f,
            );
        }
        result
    }
}

/// Does an ESR_EL1 from the lower AArch64 synchronous vector describe the
/// `svc #0` used by this ABI? The vector slot establishes the origin (EL0).
#[cfg(target_arch = "aarch64")]
pub const fn is_svc0(esr_el1: u64) -> bool {
    ((esr_el1 >> 26) & 0x3f) == 0x15 && (esr_el1 & 0xffff) == 0
}

/// Program the current CPU for 64-bit `syscall`. Does not install a stack
/// switch, save a register frame, implement dispatch, or provide a user return.
///
/// `kernel_cs` is the STAR kernel code selector; `kernel_cs + 8` is the
/// kernel stack selector. `user_star_base` is the raw STAR user selector
/// field: if using 64-bit SYSRET, SS is `(base + 8) | 3` and CS is
/// `(base + 16) | 3`. With an IRETQ-only return path the field can be zero.
/// `extra_flags_to_clear` extends the default IA32_FMASK (TF, IF, DF, IOPL,
/// NT and AC).
///
/// # Safety
/// Run at ring 0 on a CPU supporting SYSCALL/SYSRET. Stay on that CPU and
/// exclude reconfiguration and syscall entry during setup. Use only with
/// 64-bit userspace (compatibility entry is not configured here). Supply
/// valid selectors and an executable, canonical
/// `entry` mapped in every user context. It must be an assembly entry stub:
/// SYSCALL leaves RSP pointing at the user stack, saves RIP/RFLAGS in RCX/R11,
/// and does not save other registers. The stub must establish a trusted stack
/// and per-CPU state before calling Rust and support any exceptions/NMIs that
/// can arrive on entry. The kernel must validate any user-return context and
/// provide its own secure return path. Configure each participating CPU.
#[cfg(target_arch = "x86_64")]
pub unsafe fn configure_entry_raw(
    entry: usize,
    kernel_cs: u16,
    user_star_base: u16,
    extra_flags_to_clear: u32,
) {
    const EFER: u32 = 0xc000_0080;
    const STAR: u32 = 0xc000_0081;
    const LSTAR: u32 = 0xc000_0082;
    const FMASK: u32 = 0xc000_0084;
    const DEFAULT_MASK: u32 = (1 << 8) | (1 << 9) | (1 << 10) | (3 << 12) | (1 << 14) | (1 << 18);

    unsafe fn write_msr(index: u32, value: u64) {
        unsafe {
            asm!("wrmsr", in("ecx") index, in("eax") value as u32,
                in("edx") (value >> 32) as u32, options(nostack, preserves_flags));
        }
    }

    unsafe {
        write_msr(
            STAR,
            (u64::from(user_star_base) << 48) | (u64::from(kernel_cs) << 32),
        );
        write_msr(LSTAR, entry as u64);
        write_msr(FMASK, u64::from(DEFAULT_MASK | extra_flags_to_clear));
        let (lo, hi): (u32, u32);
        asm!("rdmsr", in("ecx") EFER, out("eax") lo, out("edx") hi,
            options(nostack, preserves_flags));
        write_msr(EFER, (u64::from(hi) << 32) | u64::from(lo | 1)); // SCE
    }
}
