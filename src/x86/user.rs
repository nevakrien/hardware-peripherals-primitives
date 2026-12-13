use core::{arch::naked_asm, mem::offset_of};

/// General-purpose registers other than RSP, which is part of [`Context`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Registers {
    pub rax: usize,
    pub rbx: usize,
    pub rcx: usize,
    pub rdx: usize,
    pub rsi: usize,
    pub rdi: usize,
    pub rbp: usize,
    pub r8: usize,
    pub r9: usize,
    pub r10: usize,
    pub r11: usize,
    pub r12: usize,
    pub r13: usize,
    pub r14: usize,
    pub r15: usize,
}

/// Integer state for a return to 64-bit ring 3. Public fields are not validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Context {
    pub regs: Registers,
    pub rip: usize,
    pub rsp: usize,
    pub rflags: usize,
    pub cs: u16,
    pub ss: u16,
}

impl Context {
    /// Initialize integer state with zeroed registers and maskable interrupts
    /// disabled. `rsp` is the actual initial RSP, not the top of the allocation.
    pub fn initial(rip: usize, rsp: usize, cs: u16, ss: u16) -> Self {
        Self {
            regs: Registers::default(),
            rip,
            rsp,
            rflags: 2,
            cs,
            ss,
        }
    }
}

/// Compute SysV x86-64 function-entry RSP from an exclusive stack top, as if a
/// `call` pushed a return address. This does not write that slot. A returning
/// entry function needs a valid return address there; a program entry point
/// such as ELF `_start` may instead require a different initial stack layout.
pub const fn function_entry_stack(top: usize) -> Option<usize> {
    (top & !15).checked_sub(8)
}

/// Restore all integer registers and enter user mode with `iretq`.
///
/// # Safety
/// Call at ring 0 in 64-bit mode with a valid kernel stack, mappings, and trap
/// entry (including TSS stacks as needed). Keep asynchronous entry excluded or
/// safe throughout this transition. `context` must reside in stable kernel
/// memory. Validate the return state: CS and SS must select valid 64-bit user
/// code and user stack descriptors with RPL 3, RIP and RSP must be canonical
/// user addresses appropriate to the task, and RFLAGS must be safe for ring 3
/// (in particular, IOPL and NT must be clear). This function does not switch
/// roots, manage segment selectors other than CS/SS, perform `swapgs`, or
/// restore FS/GS bases, debug registers, CET, or FP/SIMD state. The caller must
/// arrange these as appropriate before entering userspace.
#[unsafe(naked)]
pub unsafe extern "sysv64" fn restore_raw(_context: &Context) -> ! {
    naked_asm!(
        "movzx eax, word ptr [rdi + {ss}]", "push rax",
        "push qword ptr [rdi + {rsp}]", "push qword ptr [rdi + {rflags}]",
        "movzx eax, word ptr [rdi + {cs}]", "push rax",
        "push qword ptr [rdi + {rip}]",
        "mov rax, [rdi + {rax}]", "mov rbx, [rdi + {rbx}]",
        "mov rcx, [rdi + {rcx}]", "mov rdx, [rdi + {rdx}]",
        "mov rsi, [rdi + {rsi}]", "mov rbp, [rdi + {rbp}]",
        "mov r8, [rdi + {r8}]", "mov r9, [rdi + {r9}]",
        "mov r10, [rdi + {r10}]", "mov r11, [rdi + {r11}]",
        "mov r12, [rdi + {r12}]", "mov r13, [rdi + {r13}]",
        "mov r14, [rdi + {r14}]", "mov r15, [rdi + {r15}]",
        "mov rdi, [rdi + {rdi}]", "iretq",
        ss = const offset_of!(Context, ss), rsp = const offset_of!(Context, rsp),
        rflags = const offset_of!(Context, rflags), cs = const offset_of!(Context, cs),
        rip = const offset_of!(Context, rip),
        rax = const offset_of!(Context, regs.rax), rbx = const offset_of!(Context, regs.rbx),
        rcx = const offset_of!(Context, regs.rcx), rdx = const offset_of!(Context, regs.rdx),
        rsi = const offset_of!(Context, regs.rsi), rdi = const offset_of!(Context, regs.rdi),
        rbp = const offset_of!(Context, regs.rbp),
        r8 = const offset_of!(Context, regs.r8), r9 = const offset_of!(Context, regs.r9),
        r10 = const offset_of!(Context, regs.r10), r11 = const offset_of!(Context, regs.r11),
        r12 = const offset_of!(Context, regs.r12), r13 = const offset_of!(Context, regs.r13),
        r14 = const offset_of!(Context, regs.r14), r15 = const offset_of!(Context, regs.r15),
    );
}
