/*!
 *  This package documents how perphirals like NVMe network drives and similar work.
 *  As such it is comically unsafe, and has no intention of producing a safe abstraction. 
 *  The intended use case is for the user to create a general safe abstraction aplicable for many cases
 */

#![no_std]

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub mod x86;

#[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
pub mod arm {
    #[cfg(target_arch = "aarch64")]
    mod cpu;
    #[cfg(target_arch = "aarch64")]
    pub use cpu::CpuInterrupts;
    pub mod pl011;
    pub mod pl031;
}

/// One bank of interrupt enables. Set bits mean enabled, even on CPUs where
/// the hardware mask has inverted polarity. No routing or draining is implied.
///
/// # Safety
/// Implementors must preserve bits outside `ALL` and ignore unknown input bits.
pub unsafe trait InterruptControl: Copy {
    const ALL: usize;

    /// Read the enabled subset of `ALL` (not pending status).
    ///
    /// # Safety
    /// Access must be initialized, permitted and serialized. CPU state is local
    /// to this core; prevent migration across save/restore pairs.
    unsafe fn enabled_interrupts_raw(self) -> usize;

    /// Replace the enabled set. Passing a saved value restores it.
    ///
    /// # Safety
    /// Initialize the device and serialize register access. Before enabling,
    /// arrange for immediate delivery (or mask upstream). Keep handlers and
    /// their state live until pending and in-flight interrupts are drained.
    unsafe fn set_interrupts_raw(self, enabled: usize);

    /// # Safety
    /// Same requirements as [`Self::set_interrupts_raw`] for every source.
    unsafe fn enable_all_raw(self) {
        unsafe { self.set_interrupts_raw(Self::ALL) }
    }

    /// # Safety
    /// Same requirements as [`Self::set_interrupts_raw`] with an empty set.
    unsafe fn disable_all_raw(self) {
        unsafe { self.set_interrupts_raw(0) }
    }
}

/// # Safety
/// The primary buffer is read-only for the device. Implementors must document any
/// indirect accesses through `data` or `Extra`, including nested descriptors,
/// specifying each region's bounds and access direction. All such accesses
/// and primary buffer reads must end before completion or submission error.
pub unsafe trait DeviceWrite: Copy {

    ///basic aligment requirments really
    type Item : Copy;

    ///additional info like offset
    type Extra : Copy;

    ///a way to track the result (sometimes not aplicable)
    type Ticket: Copy;
    type Error;

    /// # Safety
    ///  1. if the underlying hardware is globaly racey then there must be only 1 access 
    ///      (for example device driver being asked to write the same part twice)
    /// 
    ///  2. the data must be valid for read for the duration of the operation
    ///     use the device's completion contract to determine when access ends.
    ///     note that a Rust lifetime is inssufishent to enforce the borrow because of forget
    /// 
    ///  3. hardware device was inilized properly
    ///  4. data must point to a physically contiguous buffer by its physical
    ///     address and meet the device's mapping and access requirements.
    ///  5. Keep all indirectly referenced regions valid and mapped for their
    ///     documented accesses until the operation ends. Keep descriptors
    ///     stable and exclude conflicting accesses throughout.
    unsafe fn write_raw(self,data:*const [Self::Item],extra:Self::Extra)->Result<Self::Ticket,Self::Error>;
 }


/// # Safety
/// The primary buffer is write-only for the device. Implementors must document any
/// indirect accesses through `Extra`, including nested descriptors,
/// specifying each region's bounds and access direction. All such accesses
/// and primary buffer writes must end before completion or submission error.
pub unsafe trait DeviceRead: Copy {

    ///basic aligment requirments really
    type Item : Copy;

    ///additional info like offset
    type Extra : Copy;

    ///a way to track the result (sometimes not aplicable)
    type Ticket: Copy;
    type Error;


    /// # Safety
    ///  1. if the underlying hardware is globaly racey then there must be only 1 access 
    ///      (for example device driver being asked to write the same part twice)
    /// 
    ///  2. the data must be valid for write for the duration of the operation
    ///     use the device's completion contract to determine when access ends.
    ///     note that a Rust lifetime is inssufishent to enforce the borrow because of forget
    /// 
    ///  3. hardware device was inilized properly
    ///  4. data must point to a physically contiguous buffer by its physical
    ///     address and meet the device's mapping and access requirements.
    ///  5. Keep all indirectly referenced regions valid and mapped for their
    ///     documented accesses until the operation ends. Keep descriptors
    ///     stable and exclude conflicting accesses throughout.
    unsafe fn read_raw(self,data:*mut [Self::Item],extra:Self::Extra)->Result<Self::Ticket,Self::Error>;
 }

/// # Safety
/// Implementors must return a valid owned item or consume nothing on None.
pub unsafe trait DeviceConsume: Copy {
    type Item;

    /// # Safety
    /// Hardware must be initialized, access permitted and conflicting operations excluded.
    unsafe fn consume_raw(self)->Option<Self::Item>;
 }

/// # Safety
/// Implementors must submit exactly one item on success and none on error.
pub unsafe trait DeviceProduce: Copy {
    type Item;
    type Error;
    
    /// # Safety
    /// Hardware must be initialized, access permitted and conflicting operations excluded.
    unsafe fn produce_raw(self,x:Self::Item)->Result<(),Self::Error>;
 }

/// # Safety
/// Every write finishes before `write_raw` returns. The caller may immediately
/// reuse the source buffer, even if the device is still displaying a copy.
pub unsafe trait SynchronousWrite: DeviceWrite {}

/// # Safety
/// Every read finishes before `read_raw` returns. On success the entire
/// destination is initialized and visible to the caller.
pub unsafe trait SynchronousRead: DeviceRead {}

/// A single buffer held until replacement, for example a scanout buffer.
///
/// # Safety
/// The previous buffer is released by the time the next successful `write_raw`
/// on the same mailbox returns. A rejected write leaves the previous buffer
/// held. Merely queuing a future page flip does not satisfy this contract.
pub unsafe trait MailboxWrite: DeviceWrite {}

unsafe impl<T> MailboxWrite for T where T: SynchronousWrite {}

/// Check one submission, for example by inspecting its descriptor's done bit.
///
/// # Safety
/// Return only the requested submission's report, once buffer access has ended
/// and device writes are visible, including on failure. Preserve other reports.
pub unsafe trait CheckCompletion: Copy {
    type Ticket: Copy;
    type Report;

    /// Take the report if ready. On `None` the ticket remains outstanding.
    ///
    /// # Safety
    /// Use an outstanding ticket from this completion source. Ensure access is
    /// permitted and serialize checks with other consumers, including interrupts.
    unsafe fn check_completion(self, ticket: Self::Ticket) -> Option<Self::Report>;
}

/// A completion ring, possibly serviced by a separate interrupt handler.
/// `DeviceConsume::Item` is the completion report. It can be a plain ID or
/// `Result<Id, (Id, Error)>` so failures also identify the submission.
/// `consume_raw` returns `None` when no completion is available.
///
/// # Safety
/// Return each completion at most once across both methods. A FIFO must retain
/// unrelated reports encountered during lookup. Report only once the device has stopped
/// accessing its buffer and its writes are visible, including on failure.
/// Tickets must identify the submission unambiguously across ring wraparound.
/// Callers must not reuse a ticket while its completion is outstanding.
pub unsafe trait CompletionRing: CheckCompletion + DeviceConsume<Item = Self::Report> {}

/// Decode completion information captured by an interrupt handler.
/// For example, `Interrupt` can be a snapshot of a read-to-clear DMA status
/// register with one completion bit per channel. Drain it until `None`.
/// If the interrupt only signals that a ring has entries, use `CompletionRing`.
///
/// # Safety
/// Report each submission at most once, only after buffer access has
/// ended and device writes are visible. Ignore unrelated interrupt causes.
pub unsafe trait InterruptCompletion: Copy {
    type Interrupt;
    /// Identifies the completed submission and may include its outcome.
    type Report;

    /// Remove one completion from the snapshot, or return `None` if exhausted.
    ///
    /// # Safety
    /// Use a fresh snapshot from this initialized device. Serialize handling,
    /// never replay a snapshot, and keep ticket identities valid until drained.
    unsafe fn take_completion(self, interrupt: &mut Self::Interrupt) -> Option<Self::Report>;
}

/// An output buffer the device reads repeatedly at its own pace.
///
/// # Safety
/// The cursor and ranges use item indices into the same physical buffer.
/// Update windows must account for cursor uncertainty, prefetching, wraparound
/// and the fastest consumption possible under the current configuration.
pub unsafe trait CyclicBuffer: Copy {
    type Item: Copy;

    /// # Safety
    /// Keep the buffer configured and mapped. Write only while the device
    /// cannot access the affected items, and make writes visible in time.
    unsafe fn buffer_raw(self) -> *mut [Self::Item];

    /// Current hardware cursor. Observing it does not reserve any items.
    ///
    /// # Safety
    /// The device must be initialized and cursor access permitted.
    unsafe fn position_raw(self) -> usize;

    /// Guaranteed whole milliseconds from call entry before the device may
    /// read any item in `range`. Return zero if already in use or uncertain.
    ///
    /// # Safety
    /// Supply a nonempty in-bounds range. Keep the configuration stable and
    /// count time spent in this call and any preemption against the window.
    unsafe fn update_window_ms_raw(self, range: core::ops::Range<usize>) -> u64;
}
