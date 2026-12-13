//! Arm PL031 real-time clock.

use crate::{DeviceRead, InterruptControl, SynchronousRead};
use core::ptr::{read_volatile, write_volatile};

const RTC_DR: usize = 0x00;
const RTC_MR: usize = 0x04;
const RTC_IMSC: usize = 0x10;
const RTC_RIS: usize = 0x14;
const RTC_ICR: usize = 0x1c;
const ALARM: u32 = 1;

/// A handle to an initialized PL031. Its base is a CPU-accessible MMIO address
/// with 32-bit little-endian register accesses.
#[derive(Clone, Copy)]
pub struct Pl031 {
    base: usize,
}

/// The time read requires exactly one destination word.
#[derive(Debug, PartialEq, Eq)]
pub struct InvalidLength;

impl Pl031 {
    pub const ALARM: usize = 1;

    /// Creates a handle without accessing or initializing hardware.
    pub const fn at_address(base: usize) -> Self {
        assert!(base % 4 == 0 && base <= usize::MAX - (RTC_ICR + 3));
        Self { base }
    }

    unsafe fn read_register(self, offset: usize) -> u32 {
        u32::from_le(unsafe { read_volatile((self.base + offset) as *const u32) })
    }

    unsafe fn write_register(self, offset: usize, value: u32) {
        unsafe { write_volatile((self.base + offset) as *mut u32, value.to_le()) };
    }

    /// Sets the counter value that raises the alarm. Does not unmask the
    /// interrupt or clear a pending alarm.
    ///
    /// # Safety
    /// The RTC must be initialized and accessible. Serialize alarm programming
    /// with conflicting operations, including interrupt handlers.
    pub unsafe fn set_alarm_raw(self, time: u32) {
        unsafe { self.write_register(RTC_MR, time) };
    }

    /// Returns whether an alarm is pending, even if its interrupt is masked.
    ///
    /// # Safety
    /// The RTC must be initialized and accessible.
    pub unsafe fn alarm_pending_raw(self) -> bool {
        unsafe { self.read_register(RTC_RIS) & ALARM != 0 }
    }

    /// Acknowledges a pending alarm without changing its match or mask.
    ///
    /// # Safety
    /// The RTC must be initialized and accessible. Serialize this with
    /// conflicting alarm operations, including interrupt handlers.
    pub unsafe fn clear_alarm_raw(self) {
        unsafe { self.write_register(RTC_ICR, ALARM) };
    }
}

// SAFETY: The CPU writes exactly one word on success; there are no indirect accesses.
unsafe impl DeviceRead for Pl031 {
    type Item = u32;
    type Extra = ();
    type Ticket = ();
    type Error = InvalidLength;

    unsafe fn read_raw(self, data: *mut [u32], (): ()) -> Result<(), InvalidLength> {
        if data.len() != 1 {
            return Err(InvalidLength);
        }
        let time = unsafe { self.read_register(RTC_DR) };
        unsafe { data.cast::<u32>().write(time) };
        Ok(())
    }
}

// SAFETY: The destination is initialized by the CPU before returning success.
unsafe impl SynchronousRead for Pl031 {}

// SAFETY: RTCIMSC bit zero controls the alarm interrupt without acknowledging it.
unsafe impl InterruptControl for Pl031 {
    const ALL: usize = Self::ALARM;

    unsafe fn enabled_interrupts_raw(self) -> usize {
        (unsafe { self.read_register(RTC_IMSC) } as usize) & Self::ALL
    }

    unsafe fn set_interrupts_raw(self, enabled: usize) {
        unsafe { self.write_register(RTC_IMSC, (enabled & Self::ALL) as u32) };
    }
}
