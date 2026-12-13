//! Polled ATA PIO on the legacy primary IDE channel.

use super::port::{in8, in16, out8};
use crate::{DeviceRead, SynchronousRead};

const BASE: u16 = 0x1f0;
const STATUS: u16 = BASE + 7;
const ALT_STATUS_DEVICE_CONTROL: u16 = 0x3f6;
const NIEN: u8 = 1 << 1;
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
/// Use [`PrimaryMaster::init_polled_raw`] or otherwise block ATA IRQ delivery.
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
    UnsupportedGeometry,
    Timeout,
    /// ATA status with ERR or DF set after BSY cleared.
    DeviceError(u8),
}

impl PrimaryMaster {
    /// Identify a disk with 512-byte logical sectors and return the number of
    /// sectors addressable by this driver's LBA28 reads.
    ///
    /// # Safety
    /// Initialize the channel for polled I/O first. This call requires port
    /// permission, exclusive access to both drives and their ports, and no
    /// outstanding command. Four alternate-status reads must provide a 400 ns
    /// settling delay. Recover the channel before reuse if a command may
    /// still be pending on error.
    pub unsafe fn identify_raw(self) -> Result<u64, ReadError> {
        unsafe {
            wait(Phase::Idle)?;
            out8(BASE + 6, 0xe0);
            settle();
            wait(Phase::Ready)?;
            out8(STATUS, 0xec); // IDENTIFY DEVICE
            settle();
            wait(Phase::Data)?;
            let mut words = [0; WORDS];
            for word in &mut words {
                *word = in16(BASE);
            }
            settle();
            wait(Phase::Done)?;
            if words[49] & (1 << 9) == 0 || words[106] & 0xd000 == 0x5000 {
                return Err(ReadError::UnsupportedGeometry);
            }
            let blocks = (u64::from(words[60]) | (u64::from(words[61]) << 16)).min(1 << 28);
            if blocks == 0 {
                return Err(ReadError::UnsupportedGeometry);
            }
            Ok(blocks)
        }
    }

    /// Select the primary master and disable its device interrupts for polled
    /// I/O. Does not discover, configure, or reset the IDE controller.
    ///
    /// # Safety
    /// The legacy primary channel must already be configured. Own both drives
    /// and their ports exclusively, block IRQ delivery during setup, and ensure
    /// no outstanding commands. Four alternate-status reads must take at least
    /// 400 ns. This can acknowledge pending ATA interrupts.
    pub unsafe fn init_polled_raw(self) -> Result<(), ReadError> {
        unsafe {
            wait(Phase::Idle)?;
            out8(BASE + 6, 0xe0); // Select master before setting nIEN.
            settle();
            wait(Phase::Ready)?;
            out8(ALT_STATUS_DEVICE_CONTROL, NIEN);
        }
        Ok(())
    }
}

enum Phase {
    Idle,
    Ready,
    Data,
    Done,
}

unsafe fn settle() {
    for _ in 0..4 {
        unsafe { in8(ALT_STATUS_DEVICE_CONTROL) };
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
                dst.add(i).write(in16(BASE));
            }
            settle();
            wait(Phase::Done)
        }
    }
}

// SAFETY: Success initializes all 256 words and waits for command completion.
// Even on failure there is no outstanding access to the host buffer.
unsafe impl SynchronousRead for PrimaryMaster {}
