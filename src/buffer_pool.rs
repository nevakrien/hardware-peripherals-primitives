//! Allocation-free, statically backed transfer buffers. A CPU lease gives
//! up access on submission. Completion can return the lease to the caller
//! or release the slot directly to the pool from an interrupt handler.
//!
//! A panic during submission leaves the slots locked, whether it unwinds or
//! enters a non-unwinding panic handler. A panic does not stop device access.

use core::cell::UnsafeCell;
use core::mem::{ManuallyDrop, size_of};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::{CheckCompletion, DeviceRead, DeviceTransfer, DeviceWrite};

/// `SLOTS` independent buffers, each containing `LEN` initialized items.
///
/// The pool does not pin physical pages, configure DMA mappings, or perform
/// cache maintenance. Slots have the alignment of `T`, not necessarily that
/// required by the device.
pub struct BufferPool<T: Copy, const LEN: usize, const SLOTS: usize> {
    locked: [AtomicBool; SLOTS],
    data: UnsafeCell<[[T; LEN]; SLOTS]>,
}

// SAFETY: The atomic locks serialize CPU access to each disjoint slot. `T`
// can move between threads as the exclusive lease is handed off.
unsafe impl<T: Copy + Send, const LEN: usize, const SLOTS: usize> Sync
    for BufferPool<T, LEN, SLOTS>
{
}

impl<T: Copy + 'static, const LEN: usize, const SLOTS: usize> BufferPool<T, LEN, SLOTS> {
    pub const fn new(initial: T) -> Self {
        Self {
            locked: [const { AtomicBool::new(false) }; SLOTS],
            data: UnsafeCell::new([[initial; LEN]; SLOTS]),
        }
    }

    /// Try to obtain a CPU lease without waiting. The contents are retained
    /// across leases; `initial` is used only at construction.
    pub fn try_acquire(&'static self) -> Option<Buffer<T, LEN>> {
        for (index, locked) in self.locked.iter().enumerate() {
            if locked
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                // SAFETY: Index is in bounds. Do not form a reference to the
                // storage array: other slots can be leased independently.
                let data = unsafe { self.data.get().cast::<[T; LEN]>().add(index) };
                return Some(Buffer { locked, data });
            }
        }
        None
    }

    /// Return a completed slot directly to the pool, for example from an IRQ.
    /// `ptr` is the slot's first-item CPU address, as returned by [`Buffer::as_ptr`].
    /// It is compared by address and never dereferenced. Returns `false` for
    /// addresses outside this pool, non-slot starts, already free slots, and
    /// zero-sized slots (whose addresses cannot identify an individual slot).
    ///
    /// # Safety
    /// For a matching locked slot, the pointer must identify the **current**
    /// submitted operation, all device access to the slot must have ended,
    /// and its contents must be valid `T`s visible to the CPU. There must be no CPU
    /// lease, and the matching `Pending` must not be polled or reclaimed. Use
    /// [`Pending::detach`] to give up that completion path. Serialize the
    /// handoff with the handler and do not replay completion reports: an old
    /// pointer is indistinguishable from a pointer to a reused slot.
    pub unsafe fn release_ptr(&'static self, ptr: *const T) -> bool {
        let stride = size_of::<[T; LEN]>();
        let Some(offset) = ptr.addr().checked_sub(self.data.get().addr()) else {
            return false;
        };
        if stride == 0 || offset % stride != 0 {
            return false;
        }
        let Some(locked) = self.locked.get(offset / stride) else {
            return false;
        };
        locked
            .compare_exchange(true, false, Ordering::Release, Ordering::Relaxed)
            .is_ok()
    }
}

/// An exclusive CPU lease. Dropping it returns the slot to its pool.
pub struct Buffer<T: Copy + 'static, const LEN: usize> {
    locked: &'static AtomicBool,
    data: *mut [T; LEN],
}

// SAFETY: Moving the lease transfers exclusive access to its static slot.
unsafe impl<T: Copy + Send, const LEN: usize> Send for Buffer<T, LEN> {}

impl<T: Copy, const LEN: usize> Buffer<T, LEN> {
    /// The slot's base CPU address. Record it before submitting if an interrupt
    /// handler will return the slot using [`BufferPool::release_ptr`].
    pub fn as_ptr(&self) -> *const T {
        self.data.cast::<T>()
    }

    pub fn as_slice(&self) -> &[T] {
        // SAFETY: A CPU lease is only exposed while no device owns the buffer.
        unsafe { &*self.data }
    }

    pub fn as_mut_slice(&mut self) -> &mut [T] {
        // SAFETY: The slot lock and the mutable borrow grant exclusive access.
        unsafe { &mut *self.data }
    }

    /// Submit this slot as device input. Rejection returns it to the pool.
    ///
    /// # Safety
    /// Meet [`DeviceWrite::write_raw`]'s device requirements. The slot's native
    /// CPU pointer is passed unchanged, so it must be a usable address for this
    /// driver. Keep its mapping valid until completion. Any cache maintenance
    /// or device access must not interfere with neighboring slots or pool locks.
    pub unsafe fn submit_write<D: DeviceWrite<Item = T>>(
        self,
        device: D,
        extra: D::Extra,
    ) -> Result<Pending<D, D::Ticket, Self>, D::Error> {
        let data: *const [T] = self.data;
        submit(device, self, || unsafe { device.write_raw(data, extra) })
    }

    /// Submit this slot as device output. Rejection returns it to the pool.
    ///
    /// # Safety
    /// Meet [`DeviceRead::read_raw`]'s device requirements and the pointer,
    /// mapping, and cache requirements of [`Self::submit_write`].
    pub unsafe fn submit_read<D: DeviceRead<Item = T>>(
        self,
        device: D,
        extra: D::Extra,
    ) -> Result<Pending<D, D::Ticket, Self>, D::Error> {
        let data: *mut [T] = self.data;
        submit(device, self, || unsafe { device.read_raw(data, extra) })
    }

    /// Submit this slot as input and `rx` as output in the same operation.
    /// Rejection returns both slots to their pools.
    ///
    /// # Safety
    /// Meet [`DeviceTransfer::transfer_raw`]'s device requirements and the
    /// pointer, mapping, and cache requirements of [`Self::submit_write`] for
    /// both slots. The leases ensure the slots do not overlap.
    pub unsafe fn submit_transfer<D: DeviceTransfer<Tx = T>, const RX_LEN: usize>(
        self,
        device: D,
        rx: Buffer<D::Rx, RX_LEN>,
        extra: D::Extra,
    ) -> Result<Pending<D, D::Ticket, (Self, Buffer<D::Rx, RX_LEN>)>, D::Error> {
        let tx_data: *const [T] = self.data;
        let rx_data: *mut [D::Rx] = rx.data;
        submit(device, (self, rx), || unsafe {
            device.transfer_raw(tx_data, rx_data, extra)
        })
    }
}

impl<T: Copy, const LEN: usize> Drop for Buffer<T, LEN> {
    fn drop(&mut self) {
        self.locked.store(false, Ordering::Release);
    }
}

/// A submitted operation and its locked slots. Dropping or forgetting this
/// handle leaves the slots locked: it does not cancel the hardware operation.
#[must_use = "keep the handle until completion or its slots stay locked"]
pub struct Pending<D, Ticket, Buffers> {
    device: D,
    ticket: Ticket,
    buffers: ManuallyDrop<Buffers>,
}

fn submit<D, Ticket, Buffers, E>(
    device: D,
    buffers: Buffers,
    start: impl FnOnce() -> Result<Ticket, E>,
) -> Result<Pending<D, Ticket, Buffers>, E> {
    // Keep the slots locked before entering the driver. Neither unwinding nor
    // a non-unwinding panic handler may make them available for reuse.
    let buffers = ManuallyDrop::new(buffers);
    match start() {
        Ok(ticket) => Ok(Pending {
            device,
            ticket,
            buffers,
        }),
        Err(err) => {
            // A submission error guarantees that all buffer access has ended.
            drop(ManuallyDrop::into_inner(buffers));
            Err(err)
        }
    }
}

impl<D, Ticket: Copy, Buffers> Pending<D, Ticket, Buffers> {
    pub fn ticket(&self) -> Ticket {
        self.ticket
    }

    /// Give up the ability to reclaim these leases through this handle, keeping
    /// the slots locked. Use this when the interrupt path will return the slots
    /// directly with [`BufferPool::release_ptr`].
    pub fn detach(self) -> Ticket {
        self.ticket
    }

    /// Reclaim the CPU lease(s) using external completion evidence, e.g. a
    /// matching interrupt report or the return of a synchronous operation.
    ///
    /// # Safety
    /// This exact submission must be finished (or canceled with hardware
    /// access stopped). All device accesses to every slot must have ended and
    /// each slot must contain valid items visible to the CPU.
    pub unsafe fn assume_complete(self) -> Buffers {
        ManuallyDrop::into_inner(self.buffers)
    }
}

impl<D: CheckCompletion, Buffers> Pending<D, D::Ticket, Buffers> {
    /// Check the stored ticket on the submitting device. If not ready, returns
    /// the still-locked handle. A report (even a failure) returns the leases.
    ///
    /// # Safety
    /// Meet [`CheckCompletion::check_completion`]'s requirements. The device's
    /// completion implementation must cover this operation and its ticket,
    /// which must still be outstanding. Serialize with other completion paths.
    pub unsafe fn poll(self) -> Result<(D::Report, Buffers), Self> {
        match unsafe { self.device.check_completion(self.ticket) } {
            Some(report) => Ok((report, ManuallyDrop::into_inner(self.buffers))),
            None => Err(self),
        }
    }
}
