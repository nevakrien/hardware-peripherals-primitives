//! AArch64 EL1h IRQ entry for a single shared GICv2 table, with no nesting.

use crate::interrupts::IrqHandler;
use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicPtr, Ordering};

/// CPU and distributor MMIO bases for a little-endian GICv2.
#[derive(Clone, Copy)]
pub struct GicV2 {
    pub distributor: usize,
    pub cpu: usize,
}

impl GicV2 {
    /// Route one level-triggered SPI to CPU 0, priority 0x80, and enable IRQs.
    ///
    /// # Safety
    /// Own a reset, single-security-state GICv2 with mapped device registers.
    /// Use an implemented SPI on CPU 0 with CPU IRQs masked and the table loaded.
    #[inline(always)]
    pub unsafe fn enable_spi_raw(self, id: u16) {
        assert!((32..1020).contains(&id));
        let n = usize::from(id);
        let dist = self.distributor;
        unsafe {
            ((dist + 0x400 + n) as *mut u8).write_volatile(0x80); // IPRIORITYR
            ((dist + 0x800 + n) as *mut u8).write_volatile(1); // ITARGETSR
            ((dist + 0x100 + 4 * (n / 32)) as *mut u32).write_volatile(1 << (n % 32));
            ((self.cpu + 4) as *mut u32).write_volatile(0xff); // PMR
            (self.cpu as *mut u32).write_volatile(1);
            (dist as *mut u32).write_volatile(1);
            asm!("dsb sy", "isb", options(nostack));
        }
    }
}

/// Dispatch by GIC interrupt ID, preserving the original acknowledgment for EOI.
pub struct IrqTable {
    gic: GicV2,
    handlers: [Option<unsafe fn()>; 1020],
}

static ACTIVE: AtomicPtr<IrqTable> = AtomicPtr::new(core::ptr::null_mut());

impl IrqTable {
    pub const fn new(gic: GicV2) -> Self {
        Self {
            gic,
            handlers: [None; 1020],
        }
    }

    #[inline(always)]
    pub fn set_irq<H: IrqHandler>(&mut self, id: u16) {
        self.handlers[usize::from(id)] = Some(H::handle);
    }

    /// Install the EL1 vector base. Only current-EL IRQs using SP_EL1 are handled.
    ///
    /// # Safety
    /// Run at EL1h with exceptions masked, an aligned kernel stack and exclusive
    /// ownership of the shared table. Only registered IRQs may be delivered.
    /// Other exception slots park the CPU. Use a mapped GICv2 CPU interface in
    /// combined EOI mode. All IRQ code must avoid FP/SIMD and satisfy the
    /// registered handlers' requirements. Do not replace a live table.
    #[inline(always)]
    pub unsafe fn load_raw(&'static self) {
        ACTIVE.store(core::ptr::from_ref(self).cast_mut(), Ordering::Release);
        unsafe {
            asm!("msr vbar_el1, {}", "isb", in(reg) &raw const hpp_el1_vectors, options(nostack));
        }
    }
}

unsafe extern "C" fn dispatch() {
    // The table is published before VBAR is installed and stays immutable.
    let table = unsafe { &*ACTIVE.load(Ordering::Acquire) };
    let cpu = table.gic.cpu;
    let ack = unsafe { ((cpu + 0x0c) as *const u32).read_volatile() };
    let id = (ack & 0x3ff) as usize;
    if id >= 1020 {
        return; // Special/spurious IDs do not receive an EOI.
    }
    unsafe {
        if let Some(handle) = table.handlers[id] {
            handle();
        }
        asm!("dsb sy", options(nostack)); // Complete device clears before EOI.
        ((cpu + 0x10) as *mut u32).write_volatile(ack);
    }
}

unsafe extern "C" {
    static hpp_el1_vectors: u8;
}

global_asm!(include_str!("vectors.S"), vectors = sym hpp_el1_vectors, dispatch = sym dispatch);
