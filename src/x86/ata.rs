//! Polled ATA PIO on the legacy primary IDE channel.

use crate::{DeviceRead, SynchronousRead};
use core::arch::asm;

const BASE: u16 = 0x1f0;
const STATUS: u16 = BASE + 7;
const ALT_STATUS: u16 = 0x3f6;
const WORDS: usize = 256;
const BSY: u8 = 0x80;
const DRDY: u8 = 0x40;
const DF: u8 = 0x20;
const DRQ: u8 = 0x08;
const ERR: u8 = 0x01;

/// One 512-byte logical sector from the primary master, as 256 little-endian
/// words. `Extra` is the LBA28 sector index (not a byte offset).
///
/// Requires an initialized legacy IDE channel, an LBA-capable ATA disk (not
/// ATAPI), port I/O permission, and exclusive access to the whole channel,
/// including both drives and any IRQ handler. Status reads acknowledge IRQs.
/// Four alternate-status reads must provide the ATA 400 ns settling delay.
/// The destination is ordinary writable RAM, identity-mapped as required by
/// `DeviceRead`; PIO does not give its address to the controller.
///
/// A hardware error can leave the destination modified. If the command is
/// still pending on return, the caller must recover the channel before reuse;
/// the controller cannot access the destination after return in any case.
#[derive(Clone, Copy)]
pub struct PrimaryMaster;

#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    InvalidBufferLength,
    LbaOutOfRange,
    NoDevice,
    Timeout,
    /// ATA status with ERR or DF set after BSY cleared.
    DeviceError(u8),
}

enum Phase {
    Idle,
    Ready,
    Data,
    Done,
}

#[inline]
unsafe fn in8(port: u16) -> u8 {
    let value: u8;
    unsafe { asm!("in al, dx", in("dx") port, out("al") value, options(nostack, preserves_flags)) };
    value
}

#[inline]
unsafe fn out8(port: u16, value: u8) {
    unsafe { asm!("out dx, al", in("dx") port, in("al") value, options(nostack, preserves_flags)) };
}

unsafe fn settle() {
    for _ in 0..4 {
        unsafe { in8(ALT_STATUS) };
    }
}

unsafe fn wait(phase: Phase) -> Result<(), ReadError> {
    // Bound each phase by port reads, not wall-clock time.
    for _ in 0..1_000_000 {
        let status = unsafe { in8(STATUS) };
        if status == 0xff || (status == 0 && !matches!(phase, Phase::Idle)) {
            return Err(ReadError::NoDevice);
        }
        if status & BSY != 0 {
            continue;
        }
        // Before issuing a command, ERR/DF may belong to an earlier command.
        if matches!(phase, Phase::Data | Phase::Done) && status & (ERR | DF) != 0 {
            return Err(ReadError::DeviceError(status));
        }
        if match phase {
            Phase::Idle | Phase::Done => status & DRQ == 0,
            Phase::Ready => status & (DRDY | DRQ) == DRDY,
            Phase::Data => status & DRQ != 0,
        } {
            return Ok(());
        }
    }
    Err(ReadError::Timeout)
}

// SAFETY: Only the CPU writes the destination, without indirect accesses, and
// all buffer accesses are confined to this call and the validated length.
unsafe impl DeviceRead for PrimaryMaster {
    type Item = u16;
    type Extra = u32;
    type Ticket = ();
    type Error = ReadError;

    unsafe fn read_raw(self, data: *mut [u16], lba: u32) -> Result<(), ReadError> {
        if data.len() != WORDS {
            return Err(ReadError::InvalidBufferLength);
        }
        if lba >= 1 << 28 {
            return Err(ReadError::LbaOutOfRange);
        }

        unsafe {
            wait(Phase::Idle)?;
            out8(BASE + 6, 0xe0 | (lba >> 24) as u8); // master, LBA mode
            settle();
            wait(Phase::Ready)?;
            out8(BASE + 2, 1);
            out8(BASE + 3, lba as u8);
            out8(BASE + 4, (lba >> 8) as u8);
            out8(BASE + 5, (lba >> 16) as u8);
            out8(STATUS, 0x20); // READ SECTORS
            settle();
            wait(Phase::Data)?;

            let dst = data.cast::<u16>();
            for i in 0..WORDS {
                let word: u16;
                asm!("in ax, dx", in("dx") BASE, out("ax") word, options(nostack, preserves_flags));
                dst.add(i).write(word);
            }
            settle();
            wait(Phase::Done)
        }
    }
}

// SAFETY: Success initializes all 256 words and waits for command completion.
// Even on failure there is no outstanding access to the host buffer.
unsafe impl SynchronousRead for PrimaryMaster {}
