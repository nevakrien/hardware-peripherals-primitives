//! Legacy PS/2 controller data port. Does not initialize the controller.

use super::WouldBlock;
use super::port::{in8, out8};
use crate::{DeviceConsume, DeviceProduce};

const DATA_PORT: u16 = 0x60;
const STATUS_PORT: u16 = 0x64;
const OUTPUT_FULL: u8 = 1 << 0;
const INPUT_FULL: u8 = 1 << 1;

/// Data port of an initialized i8042-compatible controller.
///
/// The caller must have port I/O permission and serialize access to both
/// controller ports, including against interrupt handlers. For keyboard writes,
/// the controller must be ready to route data-port writes to the first PS/2
/// port, with no controller command awaiting a parameter.
#[derive(Clone, Copy)]
pub struct I8042;

/// A byte popped from the shared controller output buffer (including replies
/// and bytes with receive errors).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct I8042Byte {
    pub byte: u8,
    /// Raw controller status sampled immediately before reading the byte.
    pub status: u8,
}

impl I8042Byte {
    /// Auxiliary-port indication on controllers that use status bit 5 for it.
    pub const fn auxiliary(self) -> bool {
        self.status & (1 << 5) != 0
    }

    pub const fn timeout(self) -> bool {
        self.status & (1 << 6) != 0
    }

    pub const fn parity_error(self) -> bool {
        self.status & (1 << 7) != 0
    }
}

impl I8042 {
    /// Discard stale bytes after firmware setup, reading at most `max_bytes`.
    /// Returns `WouldBlock` if the shared output buffer is still full.
    ///
    /// # Safety
    /// Requires an initialized controller and exclusive access to its ports.
    /// This can discard keyboard and auxiliary data, including command replies.
    #[inline]
    pub unsafe fn drain_output_raw(self, max_bytes: usize) -> Result<(), WouldBlock> {
        for _ in 0..max_bytes {
            if unsafe { self.consume_raw() }.is_none() {
                return Ok(());
            }
        }
        if unsafe { self.status() } & OUTPUT_FULL != 0 {
            return Err(WouldBlock);
        }
        Ok(())
    }

    #[inline]
    unsafe fn status(self) -> u8 {
        unsafe { in8(STATUS_PORT) }
    }
}

// SAFETY: An empty output buffer is not read; otherwise exactly one byte is popped.
unsafe impl DeviceConsume for I8042 {
    type Item = I8042Byte;

    #[inline]
    unsafe fn consume_raw(self) -> Option<Self::Item> {
        let status = unsafe { self.status() };
        if status & OUTPUT_FULL == 0 {
            return None;
        }
        let byte = unsafe { in8(DATA_PORT) };
        Some(I8042Byte { byte, status })
    }
}

// SAFETY: Exactly one byte is written when the input buffer has room.
unsafe impl DeviceProduce for I8042 {
    type Item = u8;
    type Error = WouldBlock;

    /// Queues one keyboard command byte (or parameter), without waiting for a reply.
    ///
    /// # Safety
    /// Follow the port access and routing requirements of [`I8042`].
    #[inline]
    unsafe fn produce_raw(self, byte: u8) -> Result<(), Self::Error> {
        if unsafe { self.status() } & INPUT_FULL != 0 {
            return Err(WouldBlock);
        }
        unsafe { out8(DATA_PORT, byte) };
        Ok(())
    }
}
