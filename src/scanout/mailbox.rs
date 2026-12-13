//! Allocation-free, latest-frame-wins presentation, above [`CpuScanout`].

use core::{
    cell::RefCell,
    mem,
    mem::ManuallyDrop,
    ops::{Deref, DerefMut},
};

use super::{CpuScanout, Event, Mode, Present, Screen, Status};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueDepth {
    One = 1,
    Two = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameStatus {
    Free,
    Writing,
    Pending,
    Presenting,
}

#[derive(Debug, Eq, PartialEq)]
pub enum MailboxError<E> {
    NoFrame,
    Unavailable,
    NotCheckedOut,
    Backend(E),
}

#[derive(Clone, Copy)]
enum State<T> {
    Free,
    Guard,
    Raw,
    Pending,
    Submitting,
    Presenting(T),
}

struct Slot<T> {
    pixels: *mut Screen,
    state: State<T>,
}

enum Backend<D> {
    Active(ManuallyDrop<D>),
    Closed,
    Poisoned,
}

struct Inner<D: CpuScanout, const N: usize> {
    backend: Backend<D>,
    slots: [Slot<D::Ticket>; N],
}

impl<D: CpuScanout, const N: usize> Inner<D, N> {
    fn active(&self) -> bool {
        matches!(self.backend, Backend::Active(_))
    }

    fn call<R>(&mut self, f: impl FnOnce(&mut D) -> R) -> Option<R> {
        if !self.active() {
            return None;
        }
        let Backend::Active(mut backend) = mem::replace(&mut self.backend, Backend::Poisoned)
        else {
            unreachable!();
        };
        // If the backend unwinds, do not touch it or reclaim its sources.
        let result = f(&mut backend);
        self.backend = Backend::Active(backend);
        Some(result)
    }

    fn reserve(&mut self, state: State<D::Ticket>) -> Option<(usize, *mut Screen)> {
        if !self.active() {
            return None;
        }
        let index = self
            .slots
            .iter()
            .position(|s| matches!(s.state, State::Free))
            .or_else(|| {
                self.slots
                    .iter()
                    .position(|s| matches!(s.state, State::Pending))
            })?;
        let slot = &mut self.slots[index];
        slot.state = state;
        Some((index, slot.pixels))
    }

    fn commit(&mut self, index: usize) {
        for slot in &mut self.slots {
            if matches!(slot.state, State::Pending) {
                slot.state = State::Free;
            }
        }
        self.slots[index].state = State::Pending;
    }

    fn find(&self, pixels: *const u32) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.pixels.cast::<u32>().cast_const() == pixels)
    }
}

/// Owns access to an output and `N` caller-provided frame buffers. Separate
/// guards may coexist for different slots. This type is not `Sync`; arrange
/// for interrupt handling and normal calls to run serially.
///
/// Call [`Self::shutdown`] to release the backend. Dropping or forgetting an
/// active mailbox is *not* shutdown and does not release backend resources or
/// make its backing memory available for reuse.
pub struct Mailbox<D: CpuScanout, const N: usize> {
    inner: RefCell<Inner<D, N>>,
    mode: Mode,
    depth: QueueDepth,
}

impl<D: CpuScanout, const N: usize> Mailbox<D, N> {
    /// Initialize an exclusively owned backend and adopt its frame storage.
    ///
    /// # Safety
    /// Meet `init_raw`'s hardware requirements. Give the mailbox exclusive
    /// access to distinct, nonoverlapping, initialized pixel buffers of the
    /// backend's required mode and layout. Their CPU addresses, backing and
    /// any required device mappings must remain valid until successful shutdown,
    /// even if the mailbox is dropped, forgotten, or the backend panics. Sources
    /// must already be usable for scanout; CPU writes must be coherent or the
    /// backend must handle cache maintenance on submit. No CPU or userspace may
    /// access a slot outside a live checkout. `depth` must be supported by this
    /// output. Do not reenter the mailbox from a backend method.
    pub unsafe fn new(
        backend: D,
        frames: [*mut Screen; N],
        depth: QueueDepth,
    ) -> Result<Self, D::Error> {
        let mut backend = ManuallyDrop::new(backend);
        let mode = match unsafe { backend.init_raw() } {
            Ok(mode) => mode,
            Err(err) => {
                drop(ManuallyDrop::into_inner(backend));
                return Err(err);
            }
        };
        Ok(Self {
            inner: RefCell::new(Inner {
                backend: Backend::Active(backend),
                slots: frames.map(|pixels| Slot {
                    pixels,
                    state: State::Free,
                }),
            }),
            mode,
            depth,
        })
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Acquire a writable frame. If there are no free slots, this may replace
    /// the unsubmitted pending frame. It never takes a hardware-held frame.
    pub fn try_acquire(&self) -> Option<FrameGuard<'_, D, N>> {
        let (index, pixels) = self.inner.borrow_mut().reserve(State::Guard)?;
        Some(FrameGuard {
            mailbox: self,
            index,
            pixels,
        })
    }

    /// Draw and submit (or park as the newest pending frame). If no slot is
    /// available the closure is not called. A panic in the closure cancels it.
    pub fn present<R>(
        &self,
        draw: impl FnOnce(&mut Screen) -> R,
    ) -> Result<R, MailboxError<D::Error>> {
        let mut frame = self.try_acquire().ok_or(MailboxError::NoFrame)?;
        let result = draw(&mut frame);
        frame.submit()?;
        Ok(result)
    }

    /// Checkout without a guard; explicitly submit or cancel to return it.
    /// This is the kernel-side pointer, not a userspace virtual address.
    #[must_use]
    pub fn try_acquire_raw(&self) -> Option<*mut Screen> {
        self.inner
            .borrow_mut()
            .reserve(State::Raw)
            .map(|(_, pixels)| pixels)
    }

    /// Submit a current raw checkout. The argument is matched by address, not
    /// dereferenced. An address is not proof of ownership across reuse.
    ///
    /// # Safety
    /// For a matching checkout, the caller must own this exact checkout and
    /// have ended all writing and outstanding borrows of it. For userspace,
    /// revoke access and synchronize that revocation before calling. Supply
    /// the mailbox's CPU pointer, not a user mapping address.
    pub unsafe fn submit_raw(&self, pixels: *const u32) -> Result<(), MailboxError<D::Error>> {
        let mut inner = self.inner.borrow_mut();
        if !inner.active() {
            return Err(MailboxError::Unavailable);
        }
        let index = inner
            .find(pixels)
            .filter(|&i| matches!(inner.slots[i].state, State::Raw))
            .ok_or(MailboxError::NotCheckedOut)?;
        inner.commit(index);
        drop(inner);
        self.flush().map(|_| ())
    }

    /// Return an unsubmitted raw checkout without presenting it.
    ///
    /// # Safety
    /// For a matching checkout, satisfy the ownership and access revocation
    /// requirements of [`Self::submit_raw`].
    pub unsafe fn cancel_raw(&self, pixels: *const u32) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some(index) = inner.find(pixels) else {
            return false;
        };
        let slot = &mut inner.slots[index];
        if !matches!(slot.state, State::Raw) {
            return false;
        }
        slot.state = State::Free;
        true
    }

    /// Snapshot of the slot at this CPU address, not of a particular use of it.
    pub fn frame_status(&self, pixels: *const u32) -> Option<FrameStatus> {
        let inner = self.inner.borrow();
        Some(match inner.slots[inner.find(pixels)?].state {
            State::Free => FrameStatus::Free,
            State::Guard | State::Raw => FrameStatus::Writing,
            State::Pending => FrameStatus::Pending,
            State::Submitting | State::Presenting(_) => FrameStatus::Presenting,
        })
    }

    pub fn status(&self) -> Status {
        let mut inner = self.inner.borrow_mut();
        if matches!(inner.backend, Backend::Closed) {
            Status::Inactive
        } else {
            inner
                .call(|backend| unsafe { backend.status_raw() })
                .unwrap_or(Status::Faulted)
        }
    }

    /// Try to submit the pending frame. `Ok(false)` means no pending frame or
    /// no room in the hardware queue. Rejection frees the rejected frame.
    pub fn flush(&self) -> Result<bool, MailboxError<D::Error>> {
        let mut inner = self.inner.borrow_mut();
        if !inner.active() {
            return Err(MailboxError::Unavailable);
        }
        if inner
            .slots
            .iter()
            .filter(|s| matches!(s.state, State::Presenting(_)))
            .count()
            >= self.depth as usize
        {
            return Ok(false);
        }
        let Some(index) = inner
            .slots
            .iter()
            .position(|s| matches!(s.state, State::Pending))
        else {
            return Ok(false);
        };
        let pixels = inner.slots[index].pixels;
        inner.slots[index].state = State::Submitting;
        let result = inner
            .call(|backend| unsafe { backend.present_raw(pixels) })
            .unwrap();
        inner.slots[index].state = match &result {
            Ok(Present::Queued(ticket)) => State::Presenting(*ticket),
            Ok(Present::Copied) | Err(_) => State::Free,
        };
        result.map(|_| true).map_err(MailboxError::Backend)
    }

    /// Service one event, freeing a matching retired slot. Drain until `None`,
    /// then call [`Self::flush`] to submit the latest pending frame if desired.
    pub fn handle_irq(&self) -> Option<Event<D::Ticket>> {
        let mut inner = self.inner.borrow_mut();
        let event = inner.call(|backend| unsafe { backend.handle_irq_raw() })??;
        if let Event::Retired(ticket) = event {
            if let Some(slot) = inner
                .slots
                .iter_mut()
                .find(|s| matches!(s.state, State::Presenting(t) if t == ticket))
            {
                slot.state = State::Free;
            }
        }
        Some(event)
    }

    /// Stop scanout and release the backend. Return raw checkouts first.
    pub fn shutdown(&mut self) -> Result<(), MailboxError<D::Error>> {
        let inner = self.inner.get_mut();
        if matches!(inner.backend, Backend::Closed) {
            return Ok(());
        }
        if inner.slots.iter().any(|s| matches!(s.state, State::Raw)) {
            return Err(MailboxError::Unavailable);
        }
        inner
            .call(|backend| unsafe { backend.deinit_raw() })
            .ok_or(MailboxError::Unavailable)?
            .map_err(MailboxError::Backend)?;
        let Backend::Active(backend) = mem::replace(&mut inner.backend, Backend::Closed) else {
            unreachable!();
        };
        for slot in &mut inner.slots {
            slot.state = State::Free;
        }
        drop(ManuallyDrop::into_inner(backend));
        Ok(())
    }
}

/// A writable frame tied to this exact mailbox. Dropping rather than submitting
/// it returns the slot. Use the raw checkout API if a guard is not convenient.
pub struct FrameGuard<'a, D: CpuScanout, const N: usize> {
    mailbox: &'a Mailbox<D, N>,
    index: usize,
    pixels: *mut Screen,
}

impl<D: CpuScanout, const N: usize> FrameGuard<'_, D, N> {
    pub fn submit(self) -> Result<(), MailboxError<D::Error>> {
        let mut inner = self.mailbox.inner.borrow_mut();
        if !inner.active() {
            return Err(MailboxError::Unavailable);
        }
        inner.commit(self.index);
        drop(inner);
        self.mailbox.flush().map(|_| ())
    }
}

impl<D: CpuScanout, const N: usize> Deref for FrameGuard<'_, D, N> {
    type Target = Screen;

    fn deref(&self) -> &Screen {
        // SAFETY: This guard owns the CPU checkout of a disjoint frame.
        unsafe { &*self.pixels }
    }
}

impl<D: CpuScanout, const N: usize> DerefMut for FrameGuard<'_, D, N> {
    fn deref_mut(&mut self) -> &mut Screen {
        // SAFETY: Exclusive access to the guard grants exclusive pixel access.
        unsafe { &mut *self.pixels }
    }
}

impl<D: CpuScanout, const N: usize> Drop for FrameGuard<'_, D, N> {
    fn drop(&mut self) {
        let mut inner = self.mailbox.inner.borrow_mut();
        let slot = &mut inner.slots[self.index];
        if matches!(slot.state, State::Guard) {
            slot.state = State::Free;
        }
    }
}
