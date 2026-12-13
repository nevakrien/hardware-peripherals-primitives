/*!
 *  This package documents common peripheral I/O patterns.
 *  Raw operations leave hardware setup and synchronization to the caller.
 *  The buffer pool manages CPU ownership across transfers.
 */

#![no_std]

pub mod block;
#[cfg(target_has_atomic = "8")]
pub mod buffer_pool;
pub mod fat16;
pub mod flat_program;
#[cfg(all(
    target_pointer_width = "64",
    target_os = "none",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub mod qemu;
#[cfg(all(
    target_pointer_width = "64",
    target_os = "none",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub mod qemu_bootstrap;
pub mod scanout;
#[cfg(all(
    feature = "single-task-runtime",
    target_pointer_width = "64",
    target_os = "none",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub mod single_task;
#[cfg(target_endian = "little")]
pub mod virtio_block;

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub mod x86;

#[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
pub mod arm {
    #[cfg(target_arch = "aarch64")]
    pub mod gic;
    pub mod pl011;
    pub mod pl031;
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64"))]
pub mod interrupts;

#[cfg(all(
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub mod syscall;
#[cfg(all(
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub mod user;
#[cfg(all(
    target_has_atomic = "64",
    any(
        target_arch = "x86",
        target_arch = "arm",
        all(
            target_pointer_width = "64",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    )
))]
pub mod virtual_memory;

/// # Safety
/// The device may only read the supplied transfer buffer, within its bounds.
/// `Extra` is metadata (such as an offset), not a source of additional host
/// buffers. Neither `data` nor `Extra` may be followed as indirect descriptors.
/// All buffer access must end before completion or submission error.
pub unsafe trait DeviceWrite: Copy {
    type Item: Copy;
    type Extra: Copy;
    type Ticket: Copy;
    type Error;

    /// # Safety
    /// Initialize the hardware and exclude conflicting operations. Keep `data`
    /// valid for reads until completion. Meet the device's alignment, mapping,
    /// address (CPU or physical), coherency, and contiguity requirements.
    unsafe fn write_raw(
        self,
        data: *const [Self::Item],
        extra: Self::Extra,
    ) -> Result<Self::Ticket, Self::Error>;
}

/// # Safety
/// The device may only write the supplied transfer buffer, within its bounds.
/// `Extra` may not designate additional host buffers, directly or indirectly.
/// All buffer access must end before completion or submission error. If the
/// buffer started initialized, it must contain valid `Item`s when released,
/// even on failure. Device writes must be visible before reuse, subject to the
/// driver's documented coherency requirements.
pub unsafe trait DeviceRead: Copy {
    type Item: Copy;
    type Extra: Copy;
    type Ticket: Copy;
    type Error;

    /// # Safety
    /// Initialize the hardware and exclude conflicting operations. Keep `data`
    /// valid and exclusive for writes until completion. Meet the device's alignment,
    /// mapping, address (CPU or physical), coherency, and contiguity requirements.
    unsafe fn read_raw(
        self,
        data: *mut [Self::Item],
        extra: Self::Extra,
    ) -> Result<Self::Ticket, Self::Error>;
}

/// A single operation with explicit device input and output, such as SPI
/// full-duplex I/O or a command with a response buffer.
///
/// # Safety
/// Apply the [`DeviceWrite`] contract to `tx` and the [`DeviceRead`] contract
/// to `rx`. The device may not access any other caller-supplied host buffers.
/// Both buffers are released together on completion or submission error.
pub unsafe trait DeviceTransfer: Copy {
    type Tx: Copy;
    type Rx: Copy;
    type Extra: Copy;
    type Ticket: Copy;
    type Error;

    /// # Safety
    /// Meet the requirements of [`DeviceWrite::write_raw`] for `tx` and
    /// [`DeviceRead::read_raw`] for `rx`. The buffers must not overlap.
    unsafe fn transfer_raw(
        self,
        tx: *const [Self::Tx],
        rx: *mut [Self::Rx],
        extra: Self::Extra,
    ) -> Result<Self::Ticket, Self::Error>;
}

/// # Safety
/// Implementors must return a valid owned item or consume nothing on None.
pub unsafe trait DeviceConsume: Copy {
    type Item;

    /// # Safety
    /// Hardware must be initialized, access permitted and conflicting operations excluded.
    unsafe fn consume_raw(self) -> Option<Self::Item>;
}

/// # Safety
/// Implementors must submit exactly one item on success and none on error.
pub unsafe trait DeviceProduce: Copy {
    type Item;
    type Error;

    /// # Safety
    /// Hardware must be initialized, access permitted and conflicting operations excluded.
    unsafe fn produce_raw(self, x: Self::Item) -> Result<(), Self::Error>;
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
/// Return only the requested submission's report, once all buffer access has ended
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
/// accessing all of its buffers and its writes are visible, including on failure.
/// Tickets must identify the submission unambiguously across ring wraparound.
/// Callers must not reuse a ticket while its completion is outstanding.
pub unsafe trait CompletionRing:
    CheckCompletion + DeviceConsume<Item = Self::Report>
{
}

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
