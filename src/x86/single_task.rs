use super::{Memory, STACK_BASE, STACK_TOP};
use crate::{flat_program::LOAD_ADDRESS, user, virtual_memory};
use core::{arch::asm, mem::offset_of, ptr::addr_of_mut};

#[repr(C, align(4096))]
struct Table([u64; 512]);

const TRAP_STACK_SIZE: usize = 16384;
#[repr(C, align(16))]
struct TrapStack([u8; TRAP_STACK_SIZE]);

#[doc(hidden)]
pub struct Storage {
    leaves: Table,
    idt: [u128; 256],
    tss: [u8; 104],
    gdt: [u64; 7],
    sys_stack: TrapStack,
    fault_stack: TrapStack,
    sys_top: usize,
    saved_rsp: usize,
}

impl Storage {
    pub const fn new() -> Self {
        Self {
            leaves: Table([0; 512]),
            idt: [0; 256],
            tss: [0; 104],
            gdt: [0; 7],
            sys_stack: TrapStack([0; TRAP_STACK_SIZE]),
            fault_stack: TrapStack([0; TRAP_STACK_SIZE]),
            sys_top: 0,
            saved_rsp: 0,
        }
    }
}

impl Default for Storage {
    fn default() -> Self {
        Self::new()
    }
}

#[repr(C, packed)]
struct Descriptor {
    limit: u16,
    base: u64,
}

/// Architecture entry points emitted by `single_task::entry!(Handler)`.
///
/// # Safety
/// The entries must implement the SYSCALL and IST protocols of this
/// runtime for `Handler`, and `storage` must point to their dedicated static
/// storage. Use the macro instead of implementing this directly.
#[doc(hidden)]
pub unsafe trait Entry {
    type Handler: super::Handler;
    fn storage() -> *mut Storage;
    fn syscall_address() -> usize;
    fn fault_address() -> usize;
}

pub const SAVED_RSP_OFFSET: usize = offset_of!(Storage, saved_rsp);
pub const SYS_TOP_OFFSET: usize = offset_of!(Storage, sys_top);

pub(super) unsafe fn enter<E: Entry>(memory: *mut Memory) -> ! {
    unsafe {
        let state = E::storage();
        let leaves = addr_of_mut!((*state).leaves).cast::<u64>();
        let code = addr_of_mut!((*memory).code).addr() as u64;
        let stack = addr_of_mut!((*memory).stack).addr() as u64;
        for i in 0..super::CODE_SIZE / 4096 {
            leaves.add(i).write((code + i as u64 * 4096) | 5);
        }
        for i in 0..super::STACK_SIZE / 4096 {
            leaves
                .add((STACK_BASE - LOAD_ADDRESS) / 4096 + i)
                .write((stack + i as u64 * 4096) | 7 | (1 << 63));
        }
        let table_at = |p: u64| (p & 0x000f_ffff_ffff_f000) as *mut u64;
        let pml4 = table_at(virtual_memory::current_root().physical_address());
        let pdpt = table_at(pml4.read_volatile());
        let pd = table_at(pdpt.read_volatile());
        pd.add(LOAD_ADDRESS / (2 * 1024 * 1024))
            .write_volatile(leaves.addr() as u64 | 7);
        virtual_memory::flush_local();

        let sys_base = addr_of_mut!((*state).sys_stack).cast::<u8>();
        addr_of_mut!((*state).sys_top).write(sys_base.add(TRAP_STACK_SIZE).addr());
        let fault_base = addr_of_mut!((*state).fault_stack).cast::<u8>();
        let top = fault_base.add(TRAP_STACK_SIZE).addr() as u64;
        let tss = addr_of_mut!((*state).tss).cast::<u8>();
        tss.add(4).cast::<u64>().write_unaligned(top); // RSP0
        tss.add(36).cast::<u64>().write_unaligned(top); // IST1
        tss.add(102).cast::<u16>().write_unaligned(104); // no I/O bitmap
        let base = tss.addr() as u64;
        let gdt = addr_of_mut!((*state).gdt);
        gdt.write([
            0,
            0x00af9a000000ffff,
            0x00cf92000000ffff,
            0x00cff2000000ffff,
            0x00affa000000ffff,
            103 | ((base & 0xff_ffff) << 16) | (0x89 << 40) | ((base & 0xff00_0000) << 32),
            base >> 32,
        ]);
        let gdtr = Descriptor {
            limit: 55,
            base: gdt.addr() as u64,
        };
        asm!("lgdt [{}]", "ltr ax", in(reg) &gdtr, in("ax") 0x28u16, options(nostack));

        let fault_addr = E::fault_address() as u64;
        let gate = u128::from(
            (fault_addr & 0xffff)
                | (8 << 16)
                | (1 << 32)
                | (0x8e << 40)
                | ((fault_addr & 0xffff_0000) << 32),
        ) | (u128::from(fault_addr >> 32) << 64);
        let idt = addr_of_mut!((*state).idt);
        idt.write([gate; 256]);
        let idtr = Descriptor {
            limit: 4095,
            base: idt.addr() as u64,
        };
        asm!("lidt [{}]", in(reg) &idtr, options(nostack, readonly));

        // User GS base starts zero. SYSCALL swaps to the kernel stack state.
        asm!("mov gs, {zero:x}", zero = in(reg) 0u16, options(nostack));
        let base = state.addr() as u64;
        asm!("wrmsr", in("ecx") 0xc000_0102u32, in("eax") base as u32,
            in("edx") (base >> 32) as u32, options(nostack));
        crate::syscall::configure_entry_raw(E::syscall_address(), 8, 0, 0);
        asm!("mov ds, {zero:x}", "mov es, {zero:x}", "mov fs, {zero:x}",
            zero = in(reg) 0u16, options(nostack));
        let sp = user::function_entry_stack(STACK_TOP).unwrap();
        user::restore_raw(&user::Context::initial(LOAD_ADDRESS, sp, 0x23, 0x1b))
    }
}

/// Emit the x86-64 userspace entry wrappers and their private CPU storage.
#[doc(hidden)]
#[macro_export]
macro_rules! __hpp_single_task_entry {
    ($handler:ty) => {{
        #[unsafe(naked)]
        unsafe extern "C" fn syscall() {
            ::core::arch::naked_asm!(
                "swapgs",
                "mov gs:[{saved}], rsp", "mov rsp, gs:[{top}]",
                // Build IRET frame; the kernel never dereferences the user stack pointer.
                "push 0x1b", "push qword ptr gs:[{saved}]", "and r11d, 0xcd5", "or r11d, 2",
                "push r11", "push 0x23", "push rcx",
                "push rdi", "push rsi", "push rdx", "push r10", "push r8", "push r9",
                // 11 pushes so far. Argument seven goes on the stack and aligns CALL.
                "push r9",
                "mov r9, r8", "mov r8, r10", "mov rcx, rdx", "mov rdx, rsi", "mov rsi, rdi", "mov rdi, rax",
                "call {dispatch}", "add rsp, 8",
                "pop r9", "pop r8", "pop r10", "pop rdx", "pop rsi", "pop rdi", "swapgs", "iretq",
                saved = const $crate::single_task::__entry::SAVED_RSP_OFFSET,
                top = const $crate::single_task::__entry::SYS_TOP_OFFSET,
                dispatch = sym $crate::single_task::__entry::dispatch::<$handler>,
            );
        }

        #[unsafe(naked)]
        unsafe extern "C" fn fault() -> ! {
            ::core::arch::naked_asm!(
                // IST supplies a trusted stack independently of SWAPGS.
                "cld", "and rsp, -16", "call {fault}", "ud2",
                fault = sym $crate::single_task::__entry::fault::<$handler>,
            );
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
            fn syscall_address() -> usize { syscall as *const () as usize }
            fn fault_address() -> usize { fault as *const () as usize }
        }
        EntryPoints
    }};
}
