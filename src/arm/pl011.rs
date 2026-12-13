//! Memory-mapped ARM PL011 UART.

use crate::{DeviceConsume, DeviceProduce, InterruptControl};
use core::ptr::{read_volatile, write_volatile};

const DR: usize = 0x00;
const FR: usize = 0x18;
const IBRD: usize = 0x24;
const FBRD: usize = 0x28;
const LCR_H: usize = 0x2c;
const CR: usize = 0x30;
const IMSC: usize = 0x38;
const ICR: usize = 0x44;

const RXFE: u32 = 1 << 4;
const TXFF: u32 = 1 << 5;
const WLEN_8: u32 = 0b11 << 5;
const UARTEN: u32 = 1;
const TXE: u32 = 1 << 8;
const RXE: u32 = 1 << 9;

/// Byte interface to a PL011. Receive error flags are discarded.
#[derive(Clone, Copy)]
pub struct Pl011 {
    base: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WouldBlock;

impl Pl011 {
    pub const RING: usize = 1;
    pub const CTS: usize = 1 << 1;
    pub const DCD: usize = 1 << 2;
    pub const DSR: usize = 1 << 3;
    pub const RX: usize = 1 << 4;
    pub const TX: usize = 1 << 5;
    pub const RX_TIMEOUT: usize = 1 << 6;
    pub const FRAMING: usize = 1 << 7;
    pub const PARITY: usize = 1 << 8;
    pub const BREAK: usize = 1 << 9;
    pub const OVERRUN: usize = 1 << 10;

    /// Creates a handle without accessing the UART.
    pub const fn at_address(base: usize) -> Self {
        assert!(base % 4 == 0 && base <= usize::MAX - (ICR + 3));
        Self { base }
    }

    #[inline]
    unsafe fn read(self, offset: usize) -> u32 {
        unsafe { read_volatile((self.base + offset) as *const u32) }
    }

    #[inline]
    unsafe fn write(self, offset: usize, value: u32) {
        unsafe { write_volatile((self.base + offset) as *mut u32, value) }
    }

    /// Configures a clocked PL011 (as on QEMU virt) for 8N1 with interrupts
    /// initially masked. FIFO mode stays off so one byte can trigger RX.
    ///
    /// # Safety
    /// The base must map an idle PL011 as device memory supporting 32-bit MMIO.
    /// Access must be permitted and exclusive, including against IRQ handlers.
    pub unsafe fn init_raw(self, clock_hz: u32, baud: u32) {
        assert!(baud != 0);
        let baud = u64::from(baud);
        // Round UARTCLK / (16 * baud) in units of 1/64.
        let divisor = (4 * u64::from(clock_hz) + baud / 2) / baud;
        assert!((64..=64 * u64::from(u16::MAX)).contains(&divisor));

        unsafe {
            self.write(IMSC, 0);
            self.write(CR, 0);
            self.write(ICR, 0x7ff);
            self.write(IBRD, (divisor >> 6) as u32);
            self.write(FBRD, (divisor & 0x3f) as u32);
            self.write(LCR_H, WLEN_8); // Latches the baud divisor.
            self.write(CR, UARTEN | TXE | RXE);
        }
    }
}

// SAFETY: With other consumers excluded, nonempty DR reads consume one byte.
unsafe impl DeviceConsume for Pl011 {
    type Item = u8;

    #[inline]
    unsafe fn consume_raw(self) -> Option<u8> {
        if unsafe { self.read(FR) } & RXFE != 0 {
            return None;
        }
        Some(unsafe { self.read(DR) } as u8)
    }
}

// SAFETY: With other producers excluded, a nonfull transmitter accepts one byte.
unsafe impl DeviceProduce for Pl011 {
    type Item = u8;
    type Error = WouldBlock;

    #[inline]
    unsafe fn produce_raw(self, byte: u8) -> Result<(), WouldBlock> {
        if unsafe { self.read(FR) } & TXFF != 0 {
            return Err(WouldBlock);
        }
        unsafe { self.write(DR, u32::from(byte)) };
        Ok(())
    }
}

// SAFETY: The serialized read-modify-write changes only defined IMSC bits.
unsafe impl InterruptControl for Pl011 {
    const ALL: usize = 0x7ff;

    unsafe fn enabled_interrupts_raw(self) -> usize {
        (unsafe { self.read(IMSC) } as usize) & Self::ALL
    }

    unsafe fn set_interrupts_raw(self, enabled: usize) {
        let mask = unsafe { self.read(IMSC) };
        let bits = (enabled & Self::ALL) as u32;
        unsafe { self.write(IMSC, (mask & !(Self::ALL as u32)) | bits) };
    }
}
