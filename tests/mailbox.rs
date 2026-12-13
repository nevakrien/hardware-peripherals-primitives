use std::{cell::RefCell, collections::VecDeque};

use hardware_peripherals_primitives::scanout::{
    CpuScanout, Event, Mode, PixelFormat, Present, Screen, Status,
    mailbox::{FrameStatus, Mailbox, MailboxError, QueueDepth},
};

const MODE: Mode = Mode {
    width: 1,
    height: 1,
    format: PixelFormat::Xrgb8888,
};

#[derive(Default)]
struct Control {
    pixels: Vec<u32>,
    events: VecDeque<Event<usize>>,
    reject: bool,
}

struct Output<'a>(&'a RefCell<Control>);

// SAFETY: Only reads the supplied pixel while submitting. Test-supplied
// retirement events identify the active submissions.
unsafe impl CpuScanout for Output<'_> {
    type Ticket = usize;
    type Error = ();

    unsafe fn init_raw(&mut self) -> Result<Mode, ()> {
        Ok(MODE)
    }

    unsafe fn present_raw(&mut self, screen: *const Screen) -> Result<Present<usize>, ()> {
        let mut ctl = self.0.borrow_mut();
        if ctl.reject {
            return Err(());
        }
        ctl.pixels.push(unsafe { screen.cast::<u32>().read() });
        Ok(Present::Queued(ctl.pixels.len()))
    }

    unsafe fn status_raw(&mut self) -> Status {
        Status::Active
    }

    unsafe fn handle_irq_raw(&mut self) -> Option<Event<usize>> {
        self.0.borrow_mut().events.pop_front()
    }

    unsafe fn deinit_raw(&mut self) -> Result<(), ()> {
        Ok(())
    }
}

fn frames<const N: usize>() -> [*mut Screen; N] {
    core::array::from_fn(|_| Box::into_raw(Box::new([0u32])) as *mut Screen)
}

#[test]
fn independent_writers_and_latest_pending_frame() {
    let ctl = RefCell::new(Control::default());
    let backing = frames::<3>();
    let mut mailbox = unsafe { Mailbox::new(Output(&ctl), backing, QueueDepth::Two) }.unwrap();
    let mut first = mailbox.try_acquire().unwrap();
    let mut second = mailbox.try_acquire().unwrap();
    let first_ptr = first.as_ptr();
    first[0] = 10;
    second[0] = 20;
    first.submit().unwrap();
    second.submit().unwrap();
    assert_eq!(
        mailbox.frame_status(first_ptr),
        Some(FrameStatus::Presenting)
    );

    mailbox.present(|frame| frame[0] = 30).unwrap();
    mailbox.present(|frame| frame[0] = 40).unwrap();
    assert!(!mailbox.flush().unwrap());
    assert_eq!(ctl.borrow().pixels, [10, 20]);

    ctl.borrow_mut().events.extend([
        Event::VBlank,
        Event::FlipLatched(2),
        Event::AccessFault,
        Event::Retired(1),
    ]);
    for _ in 0..3 {
        mailbox.handle_irq().unwrap();
        assert_eq!(
            mailbox.frame_status(first_ptr),
            Some(FrameStatus::Presenting)
        );
        assert!(!mailbox.flush().unwrap());
    }
    assert_eq!(mailbox.handle_irq(), Some(Event::Retired(1)));
    assert_eq!(mailbox.frame_status(first_ptr), Some(FrameStatus::Free));
    assert!(mailbox.flush().unwrap());
    assert_eq!(ctl.borrow().pixels, [10, 20, 40]);
    mailbox.shutdown().unwrap();
    for ptr in backing {
        drop(unsafe { Box::from_raw(ptr.cast::<[u32; 1]>()) });
    }
}

#[test]
fn raw_checkout_cannot_submit_a_guard_and_rejection_releases_slot() {
    let ctl = RefCell::new(Control::default());
    let backing = frames::<1>();
    let mut mailbox = unsafe { Mailbox::new(Output(&ctl), backing, QueueDepth::One) }.unwrap();
    let guard = mailbox.try_acquire().unwrap();
    assert_eq!(
        mailbox.present(|_| unreachable!()),
        Err(MailboxError::NoFrame)
    );
    assert_eq!(
        unsafe { mailbox.submit_raw(guard.as_ptr()) },
        Err(MailboxError::NotCheckedOut)
    );
    drop(guard);

    let raw = mailbox.try_acquire_raw().unwrap().cast::<u32>();
    assert_eq!(mailbox.frame_status(raw), Some(FrameStatus::Writing));
    assert_eq!(mailbox.shutdown(), Err(MailboxError::Unavailable));
    assert!(unsafe { mailbox.cancel_raw(raw) });
    assert!(!unsafe { mailbox.cancel_raw(raw) });

    let raw = mailbox.try_acquire_raw().unwrap().cast::<u32>();
    unsafe { raw.write(5) };
    ctl.borrow_mut().reject = true;
    assert_eq!(
        unsafe { mailbox.submit_raw(raw) },
        Err(MailboxError::Backend(()))
    );
    assert_eq!(mailbox.frame_status(raw), Some(FrameStatus::Free));
    ctl.borrow_mut().reject = false;
    let raw = mailbox.try_acquire_raw().unwrap().cast::<u32>();
    unsafe { raw.write(6) };
    assert_eq!(unsafe { mailbox.submit_raw(raw) }, Ok(()));
    assert_eq!(mailbox.frame_status(raw), Some(FrameStatus::Presenting));
    assert_eq!(ctl.borrow().pixels, [6]);
    mailbox.shutdown().unwrap();
    drop(unsafe { Box::from_raw(backing[0].cast::<[u32; 1]>()) });
}

#[test]
fn panicking_draw_returns_the_slot_without_submitting() {
    let ctl = RefCell::new(Control::default());
    let backing = frames::<1>();
    let mut mailbox = unsafe { Mailbox::new(Output(&ctl), backing, QueueDepth::One) }.unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        mailbox.present(|frame| {
            frame[0] = 1;
            panic!("draw failed");
        })
    }));
    assert!(result.is_err());
    assert!(ctl.borrow().pixels.is_empty());
    assert_eq!(
        mailbox.frame_status(backing[0].cast::<u32>()),
        Some(FrameStatus::Free)
    );
    mailbox.shutdown().unwrap();
    drop(unsafe { Box::from_raw(backing[0].cast::<[u32; 1]>()) });
}
