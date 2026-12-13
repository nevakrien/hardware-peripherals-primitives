//! CPU-rendered graphics. A `Screen` is packed pixel RAM, not a GPU image.
//! Scanout is a peripheral operation, not an ISA operation.

use core::convert::Infallible;
use core::mem::size_of;

pub mod mailbox;
pub mod text;

/// A tightly packed, row-major image in the output's pixel format.
pub type Screen = [u32];

/// Channel positions in a native-endian 32-bit pixel word. X is ignored.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PixelFormat {
    /// `0xXXRRGGBB`.
    Xrgb8888,
    /// `0xXXBBGGRR`.
    Xbgr8888,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mode {
    pub width: usize,
    pub height: usize,
    pub format: PixelFormat,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Inactive,
    Active,
    Faulted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Present<T> {
    /// The backend is done with the source. The copy may still be scanned out.
    Copied,
    /// Keep the source reserved until retirement or successful deinit.
    Queued(T),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event<T> {
    VBlank,
    FlipLatched(T),
    /// Hardware and backend will no longer read this submission's source.
    Retired(T),
    Underrun,
    AccessFault,
}

/// A CPU scanout output. Pooling and presentation policy belong to the caller.
///
/// # Safety
/// With the documented setup, submission-related reads must stay within the
/// source (or its dedicated scanout backing), and the device and backend must
/// not write the source. Rejected device accesses must be contained, not
/// redirected to unrelated memory. `Err` from `present_raw`
/// and `Present::Copied` release the source immediately; queued sources are
/// released only by matching retirement or successful deinit. Tickets must
/// compare equal exactly when they identify the same outstanding submission.
/// Do not report stale retirements for reused tickets. A vblank, latch, or
/// access fault is not retirement.
pub unsafe trait CpuScanout {
    type Ticket: Copy + Eq;
    type Error;

    /// Initialize or adopt the output and return its required source layout.
    /// On error, the backend may be dropped without leaving live operations.
    ///
    /// # Safety
    /// Start inactive. Supply the backend's required hardware setup and own
    /// the output exclusively. Serialize operations, including IRQ service.
    unsafe fn init_raw(&mut self) -> Result<Mode, Self::Error>;

    /// Present an image. Success does not imply the frame is already visible.
    ///
    /// # Safety
    /// Follow the setup and serialization rules of `init_raw`. `screen` must
    /// be valid to read during this call. For backends that can queue, prepare
    /// the required device mapping and cache visibility before submission. On
    /// `Queued`, keep the source and its mapping valid and unchanged until
    /// release. A copying backend does not require a device mapping for source
    /// RAM; CPU faults when reading invalid source memory are not safe failures.
    unsafe fn present_raw(
        &mut self,
        screen: *const Screen,
    ) -> Result<Present<Self::Ticket>, Self::Error>;

    /// # Safety
    /// Follow the setup and serialization rules of `init_raw`, except the
    /// output may already be active.
    unsafe fn status_raw(&mut self) -> Status;

    /// Service the device's interrupt source and take one pending event.
    /// Drain until `None`. CPU interrupt-controller EOI is separate.
    ///
    /// # Safety
    /// Use an initialized output and serialize with other output operations.
    unsafe fn handle_irq_raw(&mut self) -> Option<Event<Self::Ticket>>;

    /// Stop using this output. Success releases all submitted sources. On
    /// error, keep outstanding sources reserved until confirmed retired. The
    /// backend must remain safe to call as an initialized output on error
    /// (it may report faults or reject submissions).
    ///
    /// # Safety
    /// Use an initialized output and serialize with other output operations.
    unsafe fn deinit_raw(&mut self) -> Result<(), Self::Error>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FramebufferError {
    InvalidLayout,
    Inactive,
    WrongScreenSize,
}

/// Copy into an already-configured linear framebuffer, on any ISA.
///
/// This backend does not set a hardware mode, flip pages, or own an IRQ.
/// Copies can tear. Deinit stops copying but does not stop hardware scanout of
/// the destination aperture; the platform must keep that backing reserved.
pub struct FixedFramebuffer {
    base: *mut u32,
    stride_words: usize,
    source_words: usize,
    mode: Mode,
    active: bool,
}

impl FixedFramebuffer {
    /// Adopt a mapped 32-bit framebuffer. `stride_words` includes row padding.
    ///
    /// # Safety
    /// `aperture` must cover the already-configured framebuffer with the given
    /// layout. Keep its writable CPU mapping valid while in use. Aligned
    /// volatile `u32` stores must be supported, nontrapping, and visible to the
    /// display (use appropriate mapping attributes). Exclude other CPU access
    /// to the destination during copies and never use its backing as a source.
    pub unsafe fn new(
        aperture: *mut [u32],
        mode: Mode,
        stride_words: usize,
    ) -> Result<Self, FramebufferError> {
        let base = aperture.cast::<u32>();
        if mode.width == 0
            || mode.height == 0
            || stride_words < mode.width
            || base.is_null()
            || !base.is_aligned()
        {
            return Err(FramebufferError::InvalidLayout);
        }
        (mode.height - 1)
            .checked_mul(stride_words)
            .and_then(|n| n.checked_add(mode.width))
            .filter(|&n| n <= aperture.len() && n <= isize::MAX as usize / size_of::<u32>())
            .ok_or(FramebufferError::InvalidLayout)?;

        Ok(Self {
            base,
            stride_words,
            // Fits because stride_words >= width and the used extent fits.
            source_words: mode.width * mode.height,
            mode,
            active: false,
        })
    }
}

// SAFETY: Source access is synchronous and bounded; the destination is the
// dedicated aperture provided at construction. No source pointers are stored.
unsafe impl CpuScanout for FixedFramebuffer {
    type Ticket = Infallible;
    type Error = FramebufferError;

    unsafe fn init_raw(&mut self) -> Result<Mode, Self::Error> {
        self.active = true;
        Ok(self.mode)
    }

    unsafe fn present_raw(
        &mut self,
        screen: *const Screen,
    ) -> Result<Present<Self::Ticket>, Self::Error> {
        if !self.active {
            return Err(FramebufferError::Inactive);
        }
        if screen.len() != self.source_words {
            return Err(FramebufferError::WrongScreenSize);
        }

        let src = screen.cast::<u32>();
        for y in 0..self.mode.height {
            for x in 0..self.mode.width {
                // The destination can be an aperture outside a Rust allocation.
                let dst = self.base.wrapping_add(y * self.stride_words + x);
                unsafe { dst.write_volatile(src.add(y * self.mode.width + x).read()) };
            }
        }
        Ok(Present::Copied)
    }

    unsafe fn status_raw(&mut self) -> Status {
        if self.active {
            Status::Active
        } else {
            Status::Inactive
        }
    }

    unsafe fn handle_irq_raw(&mut self) -> Option<Event<Self::Ticket>> {
        None
    }

    unsafe fn deinit_raw(&mut self) -> Result<(), Self::Error> {
        self.active = false;
        Ok(())
    }
}
