//! 64-bit kernel interrupt gates for external IRQs (no error code).

use core::arch::{asm, naked_asm};

use crate::interrupts::IrqHandler;

// Keep the assembly boundary's ABI independent of the target's default ABI.
unsafe extern "sysv64" fn invoke<H: IrqHandler>() {
    unsafe { H::handle() }
}

#[unsafe(naked)]
unsafe extern "C" fn entry<H: IrqHandler>() {
    naked_asm!(
        "push rax", "push rcx", "push rdx", "push rsi", "push rdi",
        "push r8", "push r9", "push r10", "push r11", "push rbx",
        "mov rbx, rsp", "and rsp, -16", "cld",
        "call {}",
        "mov rsp, rbx", "pop rbx", "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax", "iretq",
        sym invoke::<H>,
    );
}

/// Kernel-only IDT for external interrupt vectors.
pub struct IrqTable {
    gates: [u128; 256],
    code_selector: u16,
}

impl IrqTable {
    pub const fn new(code_selector: u16) -> Self {
        Self {
            gates: [0; 256],
            code_selector,
        }
    }

    /// Install a ring-zero interrupt gate without a stack switch.
    #[inline(always)]
    pub fn set_irq<H: IrqHandler>(&mut self, vector: u16) {
        assert!((32..=255).contains(&vector));
        let addr = entry::<H> as *const () as u128;
        self.gates[vector as usize] = (addr & 0xffff)
            | (u128::from(self.code_selector) << 16)
            | (0x8e << 40)
            | ((addr >> 16) << 48);
    }

    /// Load this CPU's IDTR.
    ///
    /// # Safety
    /// Requires ring zero, valid gates for all deliverable vectors and a valid
    /// 64-bit kernel code selector. Only interrupt kernel code built without
    /// a red zone. Provide sufficient stack; handlers and callees must not use
    /// floating-point/SIMD or change preserved system state. Exclude user-mode
    /// entry and meet each handler's requirements while this table is active.
    #[inline(always)]
    pub unsafe fn load_raw(&'static self) {
        #[repr(C, packed)]
        struct Idtr(u16, *const u128);
        let idtr = Idtr((size_of_val(&self.gates) - 1) as u16, self.gates.as_ptr());
        unsafe { asm!("lidt [{}]", in(reg) &idtr, options(nostack, preserves_flags)) };
    }
}
