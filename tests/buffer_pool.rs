#![cfg(target_has_atomic = "8")]

use core::cell::Cell;
use core::mem;
use hardware_peripherals_primitives::buffer_pool::BufferPool;
use hardware_peripherals_primitives::{CheckCompletion, DeviceTransfer, DeviceWrite};

#[derive(Clone, Copy)]
enum Write {
    Accept,
    Reject,
    #[cfg(panic = "unwind")]
    Panic,
}

// SAFETY: Accept returns a ticket without touching the buffer. Rejection and
// panic likewise leave the memory alone.
unsafe impl DeviceWrite for Write {
    type Item = u8;
    type Extra = ();
    type Ticket = u8;
    type Error = ();

    unsafe fn write_raw(self, _: *const [u8], (): ()) -> Result<u8, ()> {
        match self {
            Self::Accept => Ok(42),
            Self::Reject => Err(()),
            #[cfg(panic = "unwind")]
            Self::Panic => panic!("submission unwound"),
        }
    }
}

#[test]
fn leases_are_exclusive_and_rejection_releases() {
    static POOL: BufferPool<u8, 1, 1> = BufferPool::new(0);
    let mut slot = POOL.try_acquire().unwrap();
    assert!(POOL.try_acquire().is_none());
    slot.as_mut_slice()[0] = 13;
    assert!(unsafe { slot.submit_write(Write::Reject, ()) }.is_err());
    let slot = POOL.try_acquire().unwrap();
    assert_eq!(slot.as_slice(), &[13]);
    drop(slot);
    assert!(POOL.try_acquire().is_some());
}

#[test]
fn abandoning_a_ticket_does_not_release_the_slot() {
    static POOL: BufferPool<u8, 1, 2> = BufferPool::new(0);
    let first = POOL.try_acquire().unwrap();
    let second = POOL.try_acquire().unwrap();
    let second = unsafe { second.submit_write(Write::Accept, ()) }.unwrap();
    {
        let first = unsafe { first.submit_write(Write::Accept, ()) }.unwrap();
        assert_eq!(first.ticket(), 42);
    }
    mem::forget(second);
    assert!(POOL.try_acquire().is_none());
}

#[test]
fn interrupt_style_release_returns_only_the_matching_slot() {
    static POOL: BufferPool<u8, 2, 2> = BufferPool::new(0);
    let occupied = POOL.try_acquire().unwrap();
    let slot = POOL.try_acquire().unwrap();
    let ptr = slot.as_ptr();
    // The mock does not retain or access the pointer after returning.
    let pending = unsafe { slot.submit_write(Write::Accept, ()) }.unwrap();
    assert_eq!(pending.detach(), 42);
    assert!(POOL.try_acquire().is_none());
    let foreign = 0u8;
    assert!(!unsafe { POOL.release_ptr(&foreign) });
    assert!(!unsafe { POOL.release_ptr(ptr.wrapping_add(1)) });
    assert!(unsafe { POOL.release_ptr(ptr) });
    assert!(!unsafe { POOL.release_ptr(ptr) }); // Still free.
    let reused = POOL.try_acquire().unwrap();
    assert_eq!(reused.as_ptr(), ptr);
    assert!(POOL.try_acquire().is_none());
    drop((occupied, reused));
}

#[test]
fn zero_sized_slots_cannot_be_released_by_address() {
    static POOL: BufferPool<u8, 0, 1> = BufferPool::new(0);
    let slot = POOL.try_acquire().unwrap();
    assert!(!unsafe { POOL.release_ptr(slot.as_ptr()) });
    assert!(POOL.try_acquire().is_none());
}

#[cfg(panic = "unwind")]
#[test]
fn unwinding_during_submission_leaves_the_slot_locked() {
    static POOL: BufferPool<u8, 1, 1> = BufferPool::new(0);
    assert!(
        std::panic::catch_unwind(|| {
            let _ = unsafe { POOL.try_acquire().unwrap().submit_write(Write::Panic, ()) };
        })
        .is_err()
    );
    assert!(POOL.try_acquire().is_none());
}

type TransferState = Cell<Option<(*const [u8], *mut [u8])>>;

#[derive(Clone, Copy)]
struct Transfer<'a> {
    state: &'a TransferState,
    ready: &'a Cell<bool>,
}

// SAFETY: The transfer stores just its two explicit buffers. Polling copies
// one byte within their bounds and clears the stored pointers before reporting.
unsafe impl DeviceTransfer for Transfer<'_> {
    type Tx = u8;
    type Rx = u8;
    type Extra = bool;
    type Ticket = u8;
    type Error = ();

    unsafe fn transfer_raw(self, tx: *const [u8], rx: *mut [u8], reject: bool) -> Result<u8, ()> {
        if reject || tx.len() != 1 || rx.len() != 1 {
            return Err(());
        }
        self.state.set(Some((tx, rx)));
        Ok(7)
    }
}

// SAFETY: Only reports ticket 7, once, after releasing both buffers.
unsafe impl CheckCompletion for Transfer<'_> {
    type Ticket = u8;
    type Report = Result<(), ()>;

    unsafe fn check_completion(self, ticket: u8) -> Option<Self::Report> {
        if ticket != 7 || !self.ready.get() {
            return None;
        }
        let (tx, rx) = self.state.take()?;
        unsafe { rx.cast::<u8>().write(tx.cast::<u8>().read() + 1) };
        Some(Err(())) // A failed operation still releases both buffers.
    }
}

#[test]
fn bidirectional_completion_reclaims_both_leases() {
    static POOL: BufferPool<u8, 1, 2> = BufferPool::new(0);
    let state = Cell::new(None);
    let ready = Cell::new(false);
    let device = Transfer {
        state: &state,
        ready: &ready,
    };

    let tx = POOL.try_acquire().unwrap();
    let rx = POOL.try_acquire().unwrap();
    assert!(unsafe { tx.submit_transfer(device, rx, true) }.is_err());

    let mut tx = POOL.try_acquire().unwrap();
    tx.as_mut_slice()[0] = 9;
    let rx = POOL.try_acquire().unwrap();
    let pending = unsafe { tx.submit_transfer(device, rx, false) }.unwrap();
    let Err(pending) = (unsafe { pending.poll() }) else {
        panic!("reported completion too early");
    };
    assert!(POOL.try_acquire().is_none());
    ready.set(true);
    let Ok((report, (tx, rx))) = (unsafe { pending.poll() }) else {
        panic!("missing completion");
    };
    assert_eq!(report, Err(()));
    assert_eq!(tx.as_slice(), &[9]);
    assert_eq!(rx.as_slice(), &[10]);
    assert!(POOL.try_acquire().is_none());
    drop((tx, rx));
    let _tx = POOL.try_acquire().unwrap();
    let _rx = POOL.try_acquire().unwrap();
}
