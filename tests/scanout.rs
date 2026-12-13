use hardware_peripherals_primitives::scanout::{
    CpuScanout, FixedFramebuffer, FramebufferError, Mode, PixelFormat, Present, Status,
};

const MODE: Mode = Mode {
    width: 2,
    height: 2,
    format: PixelFormat::Xrgb8888,
};

#[test]
fn fixed_framebuffer_copies_packed_rows_without_touching_padding() {
    let mut destination = [99; 6];
    let aperture = core::ptr::addr_of_mut!(destination);
    let mut output = unsafe { FixedFramebuffer::new(aperture, MODE, 3) }.unwrap();
    let source = [1, 2, 3, 4];
    let source_ptr = core::ptr::addr_of!(source);
    unsafe {
        assert_eq!(output.status_raw(), Status::Inactive);
        assert_eq!(
            output.present_raw(source_ptr),
            Err(FramebufferError::Inactive)
        );
        assert_eq!(output.init_raw(), Ok(MODE));
        assert_eq!(output.status_raw(), Status::Active);
        let short = [7; 3];
        assert_eq!(
            output.present_raw(core::ptr::addr_of!(short)),
            Err(FramebufferError::WrongScreenSize),
        );
        assert_eq!(output.present_raw(source_ptr), Ok(Present::Copied));
        assert_eq!(output.handle_irq_raw(), None);
        assert_eq!(output.deinit_raw(), Ok(()));
        assert_eq!(output.status_raw(), Status::Inactive);
    }
    assert_eq!(destination, [1, 2, 99, 3, 4, 99]);
}

#[test]
fn rejects_invalid_or_overflowing_layouts() {
    let mut destination = [0; 4];
    let aperture = core::ptr::addr_of_mut!(destination);
    for stride in [1, 3, usize::MAX] {
        assert!(matches!(
            unsafe { FixedFramebuffer::new(aperture, MODE, stride) },
            Err(FramebufferError::InvalidLayout),
        ));
    }
    assert!(matches!(
        unsafe { FixedFramebuffer::new(aperture, Mode { height: 0, ..MODE }, 2) },
        Err(FramebufferError::InvalidLayout),
    ));
}
