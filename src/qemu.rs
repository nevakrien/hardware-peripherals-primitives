//! Board conveniences for QEMU PC and Arm `virt`, not hardware discovery APIs.

use crate::{
    DeviceProduce,
    scanout::{FixedFramebuffer, FramebufferError, Mode, PixelFormat},
};
#[cfg(target_arch = "aarch64")]
use core::ptr::write_volatile;
use core::{
    ptr::{addr_of_mut, read_volatile},
    sync::atomic::{Ordering, fence},
};

#[cfg(target_arch = "aarch64")]
use crate::virtio_block::{self, MmioDisk, QueueMemory};

/// Find and open a modern VirtIO-MMIO block device on QEMU `virt`.
///
/// # Safety
/// Use QEMU `virt`, once, on a single CPU with identity-mapped, coherent RAM
/// and the standard MMIO layout. Own the MMIO slots exclusively. Keep
/// `queue` in dedicated static DMA RAM until a confirmed device reset,
/// including on error. See `MmioDisk::open_raw`.
#[cfg(target_arch = "aarch64")]
pub unsafe fn disk_raw(queue: *mut QueueMemory) -> Result<MmioDisk, virtio_block::Error> {
    for slot in 0..32 {
        match unsafe { MmioDisk::open_raw(0x0a00_0000 + slot * 0x200, queue) } {
            Err(virtio_block::Error::NoDevice) => continue,
            result => return result,
        }
    }
    Err(virtio_block::Error::NoDevice)
}

#[derive(Debug)]
pub enum DisplayError {
    Missing,
    InvalidLayout,
    Dma,
    Framebuffer(FramebufferError),
}

#[repr(C, align(16))]
pub struct RamFbConfig {
    control: u32,
    len: u32,
    address: u64,
    config: [u8; 28],
}

impl RamFbConfig {
    pub const fn new() -> Self {
        Self {
            control: 0,
            len: 0,
            address: 0,
            config: [0; 28],
        }
    }
}

impl Default for RamFbConfig {
    fn default() -> Self {
        Self::new()
    }
}

unsafe fn select(selector: u16) {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        crate::x86::port::out16(0x510, selector)
    };
    #[cfg(target_arch = "aarch64")]
    unsafe {
        write_volatile(0x0902_0008 as *mut u16, selector.to_be())
    };
}

unsafe fn read_bytes(buf: &mut [u8]) {
    for byte in buf {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            *byte = crate::x86::port::in8(0x511)
        };
        #[cfg(target_arch = "aarch64")]
        unsafe {
            *byte = read_volatile(0x0902_0000 as *const u8)
        };
    }
}

/// Configure QEMU `-device ramfb` to scan out from dedicated guest RAM.
///
/// # Safety
/// Use the standard PC or Arm `virt` fw_cfg DMA interface with exclusive
/// access, once on a single CPU. Keep `dma` and `pixels` in disjoint, dedicated,
/// identity-mapped coherent writable RAM for the VM's lifetime (also on error).
/// The pixels must satisfy `FixedFramebuffer::new`'s safety contract.
pub unsafe fn ramfb_raw(
    dma: *mut RamFbConfig,
    pixels: *mut [u32],
    width: usize,
    height: usize,
) -> Result<FixedFramebuffer, DisplayError> {
    let mode = Mode {
        width,
        height,
        format: PixelFormat::Xrgb8888,
    };
    let fb =
        unsafe { FixedFramebuffer::new(pixels, mode, width) }.map_err(DisplayError::Framebuffer)?;
    let stride = u32::try_from(width)
        .ok()
        .and_then(|n| n.checked_mul(4))
        .ok_or(DisplayError::InvalidLayout)?;
    let height = u32::try_from(height).map_err(|_| DisplayError::InvalidLayout)?;
    unsafe {
        let mut bytes = [0; 4];
        select(0);
        read_bytes(&mut bytes);
        if bytes != *b"QEMU" {
            return Err(DisplayError::Missing);
        }
        select(1);
        read_bytes(&mut bytes);
        if bytes[0] & 2 == 0 {
            return Err(DisplayError::Missing);
        }
        select(0x19);
        read_bytes(&mut bytes);
        for _ in 0..u32::from_be_bytes(bytes).min(4096) {
            let mut entry = [0; 64];
            read_bytes(&mut entry);
            if !entry[8..].starts_with(b"etc/ramfb\0") {
                continue;
            }
            if entry[..4] != 28u32.to_be_bytes() {
                return Err(DisplayError::Missing);
            }
            let selector = u16::from_be_bytes([entry[4], entry[5]]);
            let d = dma;
            let cfg = &mut *addr_of_mut!((*d).config);
            cfg[..8].copy_from_slice(&(pixels.cast::<u32>().addr() as u64).to_be_bytes());
            cfg[8..12].copy_from_slice(&u32::from_le_bytes(*b"XR24").to_be_bytes());
            cfg[16..20].copy_from_slice(&((stride / 4).to_be_bytes()));
            cfg[20..24].copy_from_slice(&height.to_be_bytes());
            cfg[24..28].copy_from_slice(&stride.to_be_bytes());
            addr_of_mut!((*d).len).write(28u32.to_be());
            addr_of_mut!((*d).address).write((addr_of_mut!((*d).config).addr() as u64).to_be());
            addr_of_mut!((*d).control).write(((u32::from(selector) << 16) | 8 | 16).to_be());
            fence(Ordering::SeqCst);
            let addr = d.addr() as u64;
            #[cfg(target_arch = "x86_64")]
            {
                crate::x86::port::out32(0x514, ((addr >> 32) as u32).to_be());
                crate::x86::port::out32(0x518, (addr as u32).to_be());
            }
            #[cfg(target_arch = "aarch64")]
            {
                write_volatile(0x0902_0010 as *mut u32, ((addr >> 32) as u32).to_be());
                write_volatile(0x0902_0014 as *mut u32, (addr as u32).to_be());
            }
            for _ in 0..1_000_000 {
                match u32::from_be(read_volatile(addr_of_mut!((*d).control))) {
                    0 => return Ok(fb),
                    n if n & 1 != 0 => break,
                    _ => core::hint::spin_loop(),
                }
            }
            return Err(DisplayError::Dma);
        }
    }
    Err(DisplayError::Missing)
}

#[cfg(target_arch = "x86_64")]
const UART: crate::x86::Uart16550 = crate::x86::Uart16550::COM1;
#[cfg(target_arch = "aarch64")]
const UART: crate::arm::pl011::Pl011 = crate::arm::pl011::Pl011::at_address(0x0900_0000);

/// # Safety
/// Requires exclusive access to the standard QEMU machine's serial device.
pub unsafe fn serial_init_raw() {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        UART.init_raw(1, false)
    };
    #[cfg(target_arch = "aarch64")]
    unsafe {
        UART.init_raw(24_000_000, 115_200)
    };
}

/// # Safety
/// Use an initialized serial device with exclusive access.
pub unsafe fn serial_write_raw(bytes: &[u8]) {
    for &byte in bytes {
        while unsafe { UART.produce_raw(byte) }.is_err() {
            core::hint::spin_loop();
        }
    }
}

/// # Safety
/// Use only with QEMU's debug-exit device (PC) or semihosting (Arm).
pub unsafe fn exit_raw(code: u8) -> ! {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        crate::x86::port::out32(0xf4, u32::from(code));
    }
    #[cfg(target_arch = "aarch64")]
    unsafe {
        let args = [0x20026, u64::from(code)];
        core::arch::asm!("hlt #0xf000", in("x0") 0x20u64, in("x1") args.as_ptr());
    }
    idle()
}

pub fn idle() -> ! {
    loop {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            core::arch::asm!("hlt", options(nomem, nostack));
        }
        #[cfg(target_arch = "aarch64")]
        unsafe {
            core::arch::asm!("wfi", options(nomem, nostack));
        }
    }
}
