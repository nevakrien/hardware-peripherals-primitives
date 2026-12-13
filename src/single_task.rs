//! Fixed-layout, integer-only userspace for a single task on the QEMU bootstrap.
//! Supplies architecture-specific entry and syscall wrappers, not a scheduler
//! or general process ABI.

use crate::{flat_program::LOAD_ADDRESS, syscall::Syscall, virtual_memory::range_offsets};

#[cfg(target_arch = "aarch64")]
#[path = "arm/single_task.rs"]
mod arch;
#[cfg(target_arch = "x86_64")]
#[path = "x86/single_task.rs"]
mod arch;

pub use crate::__hpp_single_task_entry as entry;
pub use arch::Entry;

#[doc(hidden)]
pub mod __entry {
    pub use super::arch::Storage;
    #[cfg(target_arch = "x86_64")]
    pub use super::arch::{SAVED_RSP_OFFSET, SYS_TOP_OFFSET};
    pub use super::{dispatch, fault};
}

pub const CODE_SIZE: usize = 16 * 1024;
pub const STACK_SIZE: usize = 16 * 1024;
pub const STACK_BASE: usize = LOAD_ADDRESS + 0x10000;
pub const STACK_TOP: usize = STACK_BASE + STACK_SIZE;

#[repr(C, align(4096))]
pub struct Memory {
    code: [u8; CODE_SIZE],
    stack: [u8; STACK_SIZE],
}

impl Memory {
    pub const fn new() -> Self {
        Self {
            code: [0; CODE_SIZE],
            stack: [0; STACK_SIZE],
        }
    }

    pub fn load(&mut self, payload: &[u8]) -> bool {
        if payload.is_empty() || payload.len() > CODE_SIZE {
            return false;
        }
        self.code.fill(0);
        self.stack.fill(0);
        self.code[..payload.len()].copy_from_slice(payload);
        true
    }

    /// Resolve a syscall pointer against this process's mapped regions.
    /// Returns the kernel's backing slice, never a raw user virtual address.
    pub fn readable(&self, address: usize, len: usize) -> Option<&[u8]> {
        range_offsets(LOAD_ADDRESS, CODE_SIZE, address, len)
            .map(|r| &self.code[r])
            .or_else(|| range_offsets(STACK_BASE, STACK_SIZE, address, len).map(|r| &self.stack[r]))
    }

    pub fn writable(&mut self, address: usize, len: usize) -> Option<&mut [u8]> {
        Some(&mut self.stack[range_offsets(STACK_BASE, STACK_SIZE, address, len)?])
    }
}

impl Default for Memory {
    fn default() -> Self {
        Self::new()
    }
}

/// Statically selected syscall and fault handling. The kernel decides how
/// handlers find their state (for example, through its own task table).
pub trait Handler {
    /// # Safety
    /// The task must be stopped, with kernel state ready for dispatch. Do not
    /// reenter userspace, enable interrupts, or unwind.
    unsafe fn dispatch(call: Syscall) -> usize;

    /// # Safety
    /// Kernel state needed to handle faults must be ready. A fault can
    /// interrupt dispatch, so do not assume exclusive access to that state.
    unsafe fn fault() -> !;
}

/// # Safety
/// The caller must meet `H::dispatch`'s requirements.
pub unsafe extern "C" fn dispatch<H: Handler>(
    number: usize,
    a: usize,
    b: usize,
    c: usize,
    d: usize,
    e: usize,
    f: usize,
) -> usize {
    unsafe {
        H::dispatch(Syscall {
            number,
            args: [a, b, c, d, e, f],
        })
    }
}

/// # Safety
/// The caller must meet `H::fault`'s requirements.
pub unsafe extern "C" fn fault<H: Handler>() -> ! {
    unsafe { H::fault() }
}

/// Install the single-task runtime and enter the program at `LOAD_ADDRESS`.
/// Preserves integer registers across syscalls as documented by `Syscall`.
/// The kernel callback can terminate the task by not returning. All other
/// traps go to the fault callback; this runtime has no IRQ or FP/SIMD support.
/// Use `single_task::entry!(MyHandler)` to emit the entry points and their private
/// CPU storage in the calling kernel.
///
/// # Safety
/// Boot with `qemu_bootstrap::start!` and use one CPU with interrupts masked.
/// Call once, after loading the program. Keep the macro's entry storage and `memory`
/// identity-mapped in private kernel RAM. `memory` must remain allocated, with
/// no references live across user execution. The fault callback
/// must be safe to invoke even if a trap interrupts the syscall callback.
/// Initialize any kernel state the handlers use before entering. Callbacks
/// may borrow task memory only while the task is stopped;
/// they must not reenter userspace, enable interrupts, or unwind. Kernel and
/// user code must use the integer-only bare-metal ABI. Callbacks run on a trap stack.
pub unsafe fn enter_raw<E: Entry>(memory: *mut Memory, _entry: E) -> ! {
    unsafe { arch::enter::<E>(memory) }
}
