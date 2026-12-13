//! Legacy PC peripherals. Memory operands require flat segments and identity
//! mappings (or flat addressing with paging off). Port numbers are separate
//! from physical memory addresses. Neither interface initializes hardware.

use crate::{DeviceConsume, DeviceProduce, DeviceRead, DeviceWrite};
use core::arch::asm;

pub mod ata;
pub mod i8042;

/// Current logical CPU's interrupt flag. Requires privilege for CLI/STI.
/// Does not mask NMIs or exceptions.
#[derive(Clone, Copy)]
pub struct CpuInterrupts;

impl CpuInterrupts {
    pub const IF: usize = 1 << 9;
}

// SAFETY: CLI/STI change only IF. Leave memory effects on the asm blocks
// to prevent the compiler moving accesses across the interrupt boundary.
unsafe impl crate::InterruptControl for CpuInterrupts {
    const ALL: usize = Self::IF;

    unsafe fn enabled_interrupts_raw(self) -> usize {
        let flags: usize;
        unsafe { asm!("pushf", "pop {}", out(reg) flags, options(preserves_flags)) };
        flags & Self::IF
    }

    unsafe fn set_interrupts_raw(self, enabled: usize) {
        unsafe {
            if enabled & Self::IF != 0 {
                asm!("sti", "nop", options(nostack));
            } else {
                asm!("cli", options(nostack));
            }
        }
    }
}

/// 16550-compatible UART in normal 8-bit mode, DLAB clear. The caller must
/// have port I/O permission and exclusive access across the status/data pair.
/// Both operations read LSR, which can clear latched line errors. This byte
/// interface discards error status and must not share it with another reader.
#[derive(Clone, Copy)]
pub struct Uart16550 {
    base: u16,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WouldBlock;

impl Uart16550 {
    pub const RX: usize = 1;
    pub const TX_EMPTY: usize = 2;
    pub const LINE_STATUS: usize = 4;
    pub const MODEM_STATUS: usize = 8;
    pub const COM1: Self = Self::at_port(0x3f8);
    pub const COM2: Self = Self::at_port(0x2f8);

    pub const fn at_port(base: u16) -> Self {
        assert!(base <= u16::MAX - 7);
        Self { base }
    }

    #[inline]
    unsafe fn status(self) -> u8 {
        let status: u8;
        unsafe {
            asm!("in al, dx", in("dx") self.base + 5, out("al") status,
                 options(nostack, preserves_flags));
        }
        status
    }
}

// SAFETY: DLAB clear selects IER. Preserve extended IER bits.
unsafe impl crate::InterruptControl for Uart16550 {
    const ALL: usize = Self::RX | Self::TX_EMPTY | Self::LINE_STATUS | Self::MODEM_STATUS;

    unsafe fn enabled_interrupts_raw(self) -> usize {
        let ier: u8;
        unsafe {
            asm!("in al, dx", in("dx") self.base + 1, out("al") ier,
            options(nostack, preserves_flags))
        };
        ier as usize & Self::ALL
    }

    /// MCR OUT2 must also be open for PC IRQ delivery. Requires DLAB clear.
    unsafe fn set_interrupts_raw(self, enabled: usize) {
        let ier: u8;
        unsafe {
            asm!("in al, dx", in("dx") self.base + 1, out("al") ier,
                options(nostack, preserves_flags));
            let value = (ier & !(Self::ALL as u8)) | (enabled & Self::ALL) as u8;
            asm!("out dx, al", in("dx") self.base + 1, in("al") value,
                options(nostack, preserves_flags));
        }
    }
}

// SAFETY: With DLAB clear, reading offset zero pops one byte iff data is ready.
unsafe impl DeviceConsume for Uart16550 {
    type Item = u8;

    #[inline]
    unsafe fn consume_raw(self) -> Option<u8> {
        if unsafe { self.status() } & 1 == 0 {
            return None;
        }
        let byte: u8;
        unsafe {
            asm!("in al, dx", in("dx") self.base, out("al") byte,
                 options(nostack, preserves_flags));
        }
        Some(byte)
    }
}

// SAFETY: THRE guarantees space for one byte. Acceptance isn't wire completion.
unsafe impl DeviceProduce for Uart16550 {
    type Item = u8;
    type Error = WouldBlock;

    #[inline]
    unsafe fn produce_raw(self, byte: u8) -> Result<(), WouldBlock> {
        if unsafe { self.status() } & (1 << 5) == 0 {
            return Err(WouldBlock);
        }
        unsafe {
            asm!("out dx, al", in("dx") self.base, in("al") byte,
                 options(nostack, preserves_flags));
        }
        Ok(())
    }
}

/// VGA color text page zero, 80×25. Each word is a character (low byte)
/// and attribute (high byte). `Extra` is the starting cell index.
/// Requires standard color text mode, uncached VGA memory at 0xb8000 and
/// identity-mapped, disjoint RAM for the buffer. Both directions transfer
/// all requested cells synchronously, without waiting for display refresh.
/// The mapping must support ordinary non-volatile `core::ptr::copy` accesses.
#[derive(Clone, Copy)]
pub struct VgaText;

#[derive(Debug, PartialEq, Eq)]
pub struct OutOfBounds;

impl VgaText {
    fn address(offset: usize, len: usize) -> Result<usize, OutOfBounds> {
        const CELLS: usize = 80 * 25;
        if offset > CELLS || len > CELLS - offset {
            return Err(OutOfBounds);
        }
        Ok(0xb8000 + 2 * offset)
    }
}

// SAFETY: Bounds are checked before the synchronous copy.
unsafe impl DeviceWrite for VgaText {
    type Item = u16;
    type Extra = usize;
    type Ticket = ();
    type Error = OutOfBounds;

    #[inline]
    unsafe fn write_raw(self, data: *const [u16], offset: usize) -> Result<(), OutOfBounds> {
        let dst = Self::address(offset, data.len())?;
        unsafe { core::ptr::copy(data.cast::<u16>(), dst as *mut u16, data.len()) };
        Ok(())
    }
}

// SAFETY: Same bounds as write_raw; every returned word is a valid u16.
unsafe impl DeviceRead for VgaText {
    type Item = u16;
    type Extra = usize;
    type Ticket = ();
    type Error = OutOfBounds;

    #[inline]
    unsafe fn read_raw(self, data: *mut [u16], offset: usize) -> Result<(), OutOfBounds> {
        let src = Self::address(offset, data.len())?;
        unsafe { core::ptr::copy(src as *const u16, data.cast::<u16>(), data.len()) };
        Ok(())
    }
}

// SAFETY: The CPU copies every cell before returning. VGA scans its own memory.
unsafe impl crate::SynchronousWrite for VgaText {}
unsafe impl crate::SynchronousRead for VgaText {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vga_page_boundary() {
        assert_eq!(VgaText::address(1999, 1), Ok(0xb8f9e));
        assert_eq!(VgaText::address(1999, 2), Err(OutOfBounds));
        assert_eq!(VgaText::address(1, usize::MAX), Err(OutOfBounds));
        assert_eq!(VgaText::address(usize::MAX, 1), Err(OutOfBounds));
    }
}
