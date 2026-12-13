//! PC 8254 programmable interval timer.
use super::port::out8;

/// Arm channel zero in mode 0. A count of zero means 65536 input ticks.
///
/// # Safety
/// Own the timer and its ports exclusively. Arrange for IRQ0 delivery or
/// mask it before programming the counter.
#[inline(always)]
pub unsafe fn one_shot_raw(ticks: u16) {
    let [lo, hi] = ticks.to_le_bytes();
    unsafe {
        out8(0x43, 0x30);
        out8(0x40, lo);
        out8(0x40, hi);
    }
}
