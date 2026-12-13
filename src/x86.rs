//! Legacy PC peripherals. Memory operands require flat segments and identity
//! mappings (or flat addressing with paging off). Port numbers are separate
//! from physical memory addresses. Hardware setup, where provided, is explicit.

use crate::{DeviceConsume, DeviceProduce, DeviceRead, DeviceWrite};
use port::{in8, out8};

pub mod ata;
pub mod i8042;
#[cfg(target_arch = "x86_64")]
pub mod idt;
pub mod pic;
pub mod pit;
pub mod port;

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
    const LOOPBACK: u8 = 1 << 4;

    /// Interrupt ID for received data at the FIFO threshold.
    pub const RX_READY: u8 = 4;
    pub const COM1: Self = Self::at_port(0x3f8);
    pub const COM2: Self = Self::at_port(0x2f8);

    pub const fn at_port(base: u16) -> Self {
        assert!(base <= u16::MAX - 7);
        Self { base }
    }

    /// Configure 8N1 with cleared FIFOs, all interrupts off and a one-byte
    /// receive threshold. The baud rate is the UART clock / (16 * divisor).
    ///
    /// # Safety
    /// Own an idle 16550A-compatible UART and its ports exclusively. Pending
    /// data will be lost. Loopback disconnects the external serial line.
    #[inline]
    pub unsafe fn init_raw(self, divisor: u16, loopback: bool) {
        assert_ne!(divisor, 0);
        let [lo, hi] = divisor.to_le_bytes();
        unsafe {
            out8(self.base + 3, 0x80); // DLAB
            out8(self.base, lo);
            out8(self.base + 1, hi);
            out8(self.base + 3, 3);
            out8(self.base + 1, 0);
            out8(self.base + 2, 7);
            out8(self.base + 4, if loopback { Self::LOOPBACK } else { 0 });
        }
    }

    /// Change internal loopback without reprogramming the baud rate or
    /// clearing the FIFOs. Other modem-control bits are left unchanged.
    ///
    /// # Safety
    /// Own the initialized UART exclusively. Changing routing can disrupt
    /// bytes in flight and change modem status; block or handle its IRQs.
    #[inline(always)]
    pub unsafe fn set_loopback_raw(self, enabled: bool) {
        let port = self.base + 4;
        let control = unsafe { in8(port) } & !Self::LOOPBACK;
        unsafe { out8(port, control | if enabled { Self::LOOPBACK } else { 0 }) };
    }

    /// Select receive-only interrupts or disable all UART interrupts. This
    /// leaves the PC's external IRQ gate (MCR OUT2) unchanged.
    ///
    /// # Safety
    /// Requires serialized UART access, DLAB clear and a prepared IRQ route
    /// or blocked delivery.
    #[inline(always)]
    pub unsafe fn rx_interrupt_raw(self, enabled: bool) {
        unsafe { out8(self.base + 1, u8::from(enabled)) }
    }

    /// Read the interrupt identification register (may acknowledge TX empty).
    ///
    /// # Safety
    /// Requires exclusive access to this initialized UART, including its IRQs.
    #[inline(always)]
    pub unsafe fn interrupt_id_raw(self) -> Option<u8> {
        let id = unsafe { in8(self.base + 2) } & 0xf;
        (id & 1 == 0).then_some(id)
    }

    #[inline]
    unsafe fn status(self) -> u8 {
        unsafe { in8(self.base + 5) }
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
        Some(unsafe { in8(self.base) })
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
        unsafe { out8(self.base, byte) };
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
