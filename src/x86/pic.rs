//! Legacy PC dual 8259A PIC, with the slave on master IRQ2.
//! Requires exclusive port access and a platform supporting back-to-back writes.

use super::port::{in8, out8};

const COMMAND: u16 = 0x20;
const MASK: u16 = 0x21;
/// The fixed-port PC 8259A pair, with operations for the master PIC.
#[derive(Clone, Copy)]
pub struct Pic8259;

impl Pic8259 {
    /// Master input mask for PIT channel 0 (IRQ0, at the base vector).
    pub const TIMER: u8 = 1;

    /// Remap the master and leave both PICs masked. The slave stays unused.
    ///
    /// # Safety
    /// Disable CPU interrupts first. Own both PICs, with no active handlers or
    /// outstanding acknowledgments. Reserve eight vectors starting at `base`.
    #[inline(always)]
    pub unsafe fn init_master_raw(self, base: u8) {
        assert!(base >= 32 && base % 8 == 0);
        unsafe {
            out8(COMMAND, 0x11); // Cascaded, edge triggered, ICW4 follows
            out8(MASK, base);
            out8(MASK, 1 << 2);
            out8(MASK, 1); // 8086 mode, explicit EOI
            out8(MASK, 0xff);
            out8(0xa1, 0xff);
        }
    }

    /// Replace the set of enabled master inputs with `lines`.
    ///
    /// # Safety
    /// Serialize master PIC access and install handlers before unmasking lines.
    /// Keep the cascade masked unless the slave is configured separately.
    #[inline(always)]
    pub unsafe fn enable_master_raw(self, lines: u8) {
        unsafe { out8(MASK, !lines) }
    }

    /// Read the master's interrupt request register without acknowledging it.
    ///
    /// # Safety
    /// Requires serialized access to an initialized master PIC.
    #[inline(always)]
    pub unsafe fn pending_master_raw(self) -> u8 {
        unsafe {
            out8(COMMAND, 0x0a);
            in8(COMMAND)
        }
    }

    /// # Safety
    /// Issue exactly once for the highest priority in-service master interrupt,
    /// after servicing the source. A slave IRQ requires its own EOI first.
    #[inline(always)]
    pub unsafe fn end_master_raw(self) {
        unsafe { out8(COMMAND, 0x20) }
    }
}

pub const TIMER: u8 = Pic8259::TIMER;

/// See [`Pic8259::init_master_raw`].
///
/// # Safety
/// Follow the requirements of [`Pic8259::init_master_raw`].
#[inline(always)]
pub unsafe fn init_master_raw(base: u8) {
    unsafe { Pic8259.init_master_raw(base) }
}

/// See [`Pic8259::enable_master_raw`].
///
/// # Safety
/// Follow the requirements of [`Pic8259::enable_master_raw`].
#[inline(always)]
pub unsafe fn enable_master_raw(lines: u8) {
    unsafe { Pic8259.enable_master_raw(lines) }
}

/// See [`Pic8259::pending_master_raw`].
///
/// # Safety
/// Follow the requirements of [`Pic8259::pending_master_raw`].
#[inline(always)]
pub unsafe fn pending_master_raw() -> u8 {
    unsafe { Pic8259.pending_master_raw() }
}

/// See [`Pic8259::end_master_raw`].
///
/// # Safety
/// Follow the requirements of [`Pic8259::end_master_raw`].
#[inline(always)]
pub unsafe fn end_master_raw() {
    unsafe { Pic8259.end_master_raw() }
}
