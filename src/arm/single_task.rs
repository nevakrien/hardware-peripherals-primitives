use super::{Memory, STACK_BASE, STACK_TOP};
use crate::{flat_program::LOAD_ADDRESS, user, virtual_memory};
use core::{arch::asm, ptr::addr_of_mut};

/// Architecture entry points emitted by `single_task::entry!(Handler)`.
///
/// # Safety
/// The vectors must implement the runtime's EL1 trap protocol for `Handler`,
/// and `storage` must point to their dedicated static storage. Use the macro
/// rather than implementing this.
#[doc(hidden)]
pub unsafe trait Entry {
    type Handler: super::Handler;
    fn storage() -> *mut Storage;
    fn vector_address() -> usize;
}

#[repr(C, align(4096))]
struct Table([u64; 512]);
#[doc(hidden)]
pub struct Storage {
    root: Table,
    low: Table,
    leaves: Table,
    trap: [u128; 1024],
}

impl Storage {
    pub const fn new() -> Self {
        Self {
            root: Table([0; 512]),
            low: Table([0; 512]),
            leaves: Table([0; 512]),
            trap: [0; 1024],
        }
    }
}

impl Default for Storage {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) unsafe fn enter<E: Entry>(memory: *mut Memory) -> ! {
    // QEMU virt: low 1 GiB MMIO, RAM starting at 1 GiB. Slot 256 of the
    // low table hosts user aliases and replaces an unused device block.
    const AF: u64 = 1 << 10;
    const PXN: u64 = 1 << 53;
    const UXN: u64 = 1 << 54;
    const NORMAL: u64 = (1 << 2) | (3 << 8);
    unsafe {
        let state = E::storage();
        let root = addr_of_mut!((*state).root).cast::<u64>();
        let low = addr_of_mut!((*state).low).cast::<u64>();
        let leaves = addr_of_mut!((*state).leaves).cast::<u64>();
        for i in 0..512 {
            low.add(i).write(((i as u64) << 21) | AF | PXN | UXN | 1);
        }
        root.write(low.addr() as u64 | 3);
        root.add(1).write(0x4000_0000 | NORMAL | AF | UXN | 1);
        low.add(LOAD_ADDRESS >> 21).write(leaves.addr() as u64 | 3);
        let code = addr_of_mut!((*memory).code).addr() as u64;
        let stack = addr_of_mut!((*memory).stack).addr() as u64;
        for i in 0..super::CODE_SIZE / 4096 {
            leaves
                .add(i)
                .write((code + i as u64 * 4096) | NORMAL | AF | PXN | (3 << 6) | 3);
        }
        for i in 0..super::STACK_SIZE / 4096 {
            leaves
                .add((STACK_BASE - LOAD_ADDRESS) / 4096 + i)
                .write((stack + i as u64 * 4096) | NORMAL | AF | PXN | UXN | (1 << 6) | 3);
        }
        // 39-bit TTBR0, 4 KiB granule, 32-bit PA, non-cacheable walks, no TTBR1.
        // RAM is normal non-cacheable; device memory is nGnRnE.
        asm!("msr mair_el1, {mair}", "msr tcr_el1, {tcr}",
            "msr vbar_el1, {vbar}", "msr cpacr_el1, xzr", "isb",
            mair = in(reg) 0x4400u64, tcr = in(reg) ((1 << 23) | 25u64),
            vbar = in(reg) E::vector_address());
        virtual_memory::switch_root(virtual_memory::Root::new(root.addr() as u64).unwrap());
        let mut sctlr: u64;
        asm!("mrs {}, sctlr_el1", out(reg) sctlr);
        // Disable caches, user cache/ID access, and allow no EL0 WFI/WFE.
        sctlr &=
            !((1 << 2) | (1 << 12) | (1 << 14) | (1 << 15) | (1 << 16) | (1 << 18) | (1 << 26));
        asm!("dsb sy", "ic iallu", "dsb sy", "isb", "msr sctlr_el1, {}", "isb", in(reg) (sctlr | 1));
        let sp = user::function_entry_stack(STACK_TOP).unwrap();
        user::restore_raw(
            &user::Context::initial(LOAD_ADDRESS, sp),
            addr_of_mut!((*state).trap).add(1).addr(),
        )
    }
}

/// Emit the AArch64 userspace entry wrappers and their private CPU storage.
#[doc(hidden)]
#[macro_export]
macro_rules! __hpp_single_task_entry {
    ($handler:ty) => {{
#[unsafe(naked)]
unsafe extern "C" fn vectors() -> usize {
    // Return the aligned table inside this wrapper. VBAR points at the first
    // vector slot, not at the wrapper's function entry or its alignment padding.
    ::core::arch::naked_asm!(
        "adr x0, 2f", "ret", ".balign 2048", "2:",
        ".rept 8", "b {fault}", ".balign 128", ".endr",
        "b {svc}", ".balign 128",
        ".rept 7", "b {fault}", ".balign 128", ".endr",
        svc = sym svc, fault = sym fault,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn svc() {
    ::core::arch::naked_asm!(
        "sub sp, sp, #256",
        "stp x0, x1, [sp, #0]", "stp x2, x3, [sp, #16]", "stp x4, x5, [sp, #32]",
        "stp x6, x7, [sp, #48]", "stp x8, x9, [sp, #64]", "stp x10, x11, [sp, #80]",
        "stp x12, x13, [sp, #96]", "stp x14, x15, [sp, #112]", "stp x16, x17, [sp, #128]",
        "stp x18, x19, [sp, #144]", "stp x20, x21, [sp, #160]", "stp x22, x23, [sp, #176]",
        "stp x24, x25, [sp, #192]", "stp x26, x27, [sp, #208]", "stp x28, x29, [sp, #224]",
        "str x30, [sp, #240]",
        "mrs x9, esr_el1", "lsr w10, w9, #26", "cmp w10, #0x15", "b.ne {fault}",
        "tst w9, #0xffff", "b.ne {fault}",
        "mov x6, x5", "mov x5, x4", "mov x4, x3", "mov x3, x2", "mov x2, x1", "mov x1, x0",
        "mov x0, x8", "bl {dispatch}",
        "ldr x1, [sp, #8]", "ldp x2, x3, [sp, #16]", "ldp x4, x5, [sp, #32]",
        "ldp x6, x7, [sp, #48]", "ldp x8, x9, [sp, #64]", "ldp x10, x11, [sp, #80]",
        "ldp x12, x13, [sp, #96]", "ldp x14, x15, [sp, #112]", "ldp x16, x17, [sp, #128]",
        "ldp x18, x19, [sp, #144]", "ldp x20, x21, [sp, #160]", "ldp x22, x23, [sp, #176]",
        "ldp x24, x25, [sp, #192]", "ldp x26, x27, [sp, #208]", "ldp x28, x29, [sp, #224]",
        "ldr x30, [sp, #240]", "add sp, sp, #256", "eret",
        dispatch = sym $crate::single_task::__entry::dispatch::<$handler>, fault = sym fault,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn fault() -> ! {
    ::core::arch::naked_asm!("b {fault}", fault = sym $crate::single_task::__entry::fault::<$handler>);
}
        struct EntryPoints;
        // SAFETY: These wrappers implement the matching runtime entry protocols.
        unsafe impl $crate::single_task::Entry for EntryPoints {
            type Handler = $handler;
            fn storage() -> *mut $crate::single_task::__entry::Storage {
                static mut STORAGE: $crate::single_task::__entry::Storage =
                    $crate::single_task::__entry::Storage::new();
                &raw mut STORAGE
            }
            fn vector_address() -> usize { unsafe { vectors() } }
        }
        EntryPoints
    }};
}
