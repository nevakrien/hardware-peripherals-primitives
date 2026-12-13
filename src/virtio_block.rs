//! Polled, modern VirtIO-MMIO block input with one in-flight request.

use core::{
    ptr::{addr_of_mut, read_volatile, write_volatile},
    sync::atomic::{Ordering, fence},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    NoDevice,
    Unsupported,
    Timeout,
    Device,
    InvalidBlock,
}

#[repr(C)]
struct Descriptor {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}
#[repr(C, align(4))]
struct Available {
    flags: u16,
    index: u16,
    ring: [u16; 4],
}
#[repr(C, align(4))]
struct Used {
    flags: u16,
    index: u16,
    ring: [[u32; 2]; 4],
}

/// Dedicated device-visible storage. Keep it reserved until a device reset,
/// including after a failed open, a timeout or dropping the driver.
#[repr(C, align(16))]
pub struct QueueMemory {
    desc: [Descriptor; 4],
    avail: Available,
    used: Used,
    request: [u64; 2],
    data: [u8; 512],
    status: u8,
}

impl QueueMemory {
    pub const fn new() -> Self {
        Self {
            desc: [const {
                Descriptor {
                    addr: 0,
                    len: 0,
                    flags: 0,
                    next: 0,
                }
            }; 4],
            avail: Available {
                flags: 1,
                index: 0,
                ring: [0; 4],
            },
            used: Used {
                flags: 0,
                index: 0,
                ring: [[0; 2]; 4],
            },
            request: [0; 2],
            data: [0; 512],
            status: 0xff,
        }
    }
}

impl Default for QueueMemory {
    fn default() -> Self {
        Self::new()
    }
}

pub struct MmioDisk {
    base: usize,
    queue: *mut QueueMemory,
    blocks: u64,
    index: u16,
    failed: bool,
}

impl MmioDisk {
    /// Check a mapped modern transport slot and open it if it is a block device.
    ///
    /// # Safety
    /// Own the MMIO slot exclusively; map its register aperture as device
    /// memory. `queue` must point to dedicated, writable, coherent static RAM
    /// whose CPU and DMA addresses are identical. Exclude IRQ service and other
    /// access. Do not reclaim or reuse the RAM without a confirmed device reset.
    pub unsafe fn open_raw(base: usize, queue: *mut QueueMemory) -> Result<Self, Error> {
        let mut dev = Self {
            base,
            queue,
            blocks: 0,
            index: 0,
            failed: false,
        };
        unsafe {
            if dev.read(0) != 0x74726976 || dev.read(8) != 2 {
                return Err(Error::NoDevice);
            }
            if dev.read(4) != 2 {
                return Err(Error::Unsupported);
            }
            dev.write(0x70, 0);
            let mut reset = false;
            for _ in 0..1_000_000 {
                if dev.read(0x70) == 0 {
                    reset = true;
                    break;
                }
                core::hint::spin_loop();
            }
            if !reset {
                return Err(Error::Timeout);
            }
            dev.write(0x70, 1);
            dev.write(0x70, 3);
            dev.write(0x14, 1);
            if dev.read(0x10) & 1 == 0 {
                dev.write(0x70, 131);
                return Err(Error::Unsupported);
            }
            dev.write(0x24, 0);
            dev.write(0x20, 0);
            dev.write(0x24, 1);
            dev.write(0x20, 1); // VERSION_1; no indirect, event index or IOMMU features.
            dev.write(0x70, 11);
            if dev.read(0x70) & 8 == 0 {
                dev.write(0x70, 131);
                return Err(Error::Unsupported);
            }
            dev.write(0x30, 0);
            if dev.read(0x34) < 4 || dev.read(0x44) != 0 {
                dev.write(0x70, 139);
                return Err(Error::Unsupported);
            }
            queue.write(QueueMemory::new());
            dev.write(0x38, 4);
            dev.address(0x80, addr_of_mut!((*queue).desc).addr());
            dev.address(0x90, addr_of_mut!((*queue).avail).addr());
            dev.address(0xa0, addr_of_mut!((*queue).used).addr());
            fence(Ordering::SeqCst);
            dev.write(0x44, 1);
            dev.write(0x70, 15);
            for _ in 0..1024 {
                let generation = dev.read(0xfc);
                let count = u64::from(dev.read(0x100)) | (u64::from(dev.read(0x104)) << 32);
                if generation == dev.read(0xfc) {
                    dev.blocks = count;
                    return Ok(dev);
                }
            }
        }
        Err(Error::Timeout)
    }

    unsafe fn read(&self, reg: usize) -> u32 {
        unsafe { read_volatile((self.base + reg) as *const u32) }
    }
    unsafe fn write(&self, reg: usize, value: u32) {
        unsafe { write_volatile((self.base + reg) as *mut u32, value) }
    }
    unsafe fn address(&self, reg: usize, address: usize) {
        let address = address as u64;
        unsafe {
            self.write(reg, address as u32);
            self.write(reg + 4, (address >> 32) as u32);
        }
    }
    /// Capacity in 512-byte sectors as reported when the device was opened.
    pub fn block_count(&self) -> u64 {
        self.blocks
    }

    /// Read one 512-byte sector synchronously. The device only accesses the
    /// dedicated queue storage, never `out`. On timeout, the queue may still
    /// be in use; this handle rejects further reads until replaced after reset.
    ///
    /// # Safety
    /// Maintain `open_raw`'s MMIO access, DMA mapping and exclusivity
    /// requirements. Do not access or reclaim queue storage from the CPU.
    pub unsafe fn read_block_raw(&mut self, lba: u64, out: &mut [u8]) -> Result<(), Error> {
        if out.len() != 512 || lba >= self.blocks {
            return Err(Error::InvalidBlock);
        }
        if self.failed {
            return Err(Error::Device);
        }
        let queue = self.queue;
        unsafe {
            addr_of_mut!((*queue).request).write([0, lba]); // VIRTIO_BLK_T_IN
            addr_of_mut!((*queue).status).write(0xff);
            let desc = addr_of_mut!((*queue).desc).cast::<Descriptor>();
            desc.write(Descriptor {
                addr: addr_of_mut!((*queue).request).addr() as u64,
                len: 16,
                flags: 1,
                next: 1,
            });
            desc.add(1).write(Descriptor {
                addr: addr_of_mut!((*queue).data).addr() as u64,
                len: 512,
                flags: 3,
                next: 2,
            });
            desc.add(2).write(Descriptor {
                addr: addr_of_mut!((*queue).status).addr() as u64,
                len: 1,
                flags: 2,
                next: 0,
            });
            let slot = usize::from(self.index % 4);
            addr_of_mut!((*queue).avail.ring)
                .cast::<u16>()
                .add(slot)
                .write_volatile(0);
            fence(Ordering::SeqCst);
            self.index = self.index.wrapping_add(1);
            addr_of_mut!((*queue).avail.index).write_volatile(self.index);
            fence(Ordering::SeqCst);
            self.write(0x50, 0);
            for _ in 0..10_000_000 {
                if addr_of_mut!((*queue).used.index).read_volatile() == self.index {
                    fence(Ordering::SeqCst);
                    let [id, len] = addr_of_mut!((*queue).used.ring)
                        .cast::<[u32; 2]>()
                        .add(slot)
                        .read_volatile();
                    self.write(0x64, self.read(0x60));
                    if id != 0 {
                        self.failed = true;
                        return Err(Error::Device);
                    }
                    if len != 513 || addr_of_mut!((*queue).status).read_volatile() != 0 {
                        return Err(Error::Device);
                    }
                    out.copy_from_slice(&*addr_of_mut!((*queue).data));
                    return Ok(());
                }
                core::hint::spin_loop();
            }
        }
        self.failed = true;
        Err(Error::Timeout)
    }
}
