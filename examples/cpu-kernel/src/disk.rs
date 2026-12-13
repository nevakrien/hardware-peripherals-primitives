//! The demo owns one disk for the life of its single-core kernel. This is
//! where raw hardware access becomes the filesystem's safe `BlockRead` API.

#[cfg(target_arch = "x86_64")]
use hardware_peripherals_primitives::{
    DeviceRead,
    block::BlockRead,
    x86::ata::{PrimaryMaster, ReadError as Error},
};
#[cfg(target_arch = "aarch64")]
use hardware_peripherals_primitives::{
    block::BlockRead,
    qemu,
    virtio_block::{Error, MmioDisk, QueueMemory},
};

pub struct Storage {
    #[cfg(target_arch = "aarch64")]
    queue: QueueMemory,
}

impl Storage {
    pub const fn new() -> Self {
        Self {
            #[cfg(target_arch = "aarch64")]
            queue: QueueMemory::new(),
        }
    }
}

pub struct Disk {
    #[cfg(target_arch = "aarch64")]
    device: MmioDisk,
    #[cfg(target_arch = "x86_64")]
    blocks: u64,
    #[cfg(target_arch = "x86_64")]
    failed: bool,
    // The boot kernel's access permission isn't transferable to another thread.
    _local: core::marker::PhantomData<*mut ()>,
}

impl Disk {
    /// # Safety
    /// Call once in the boot kernel. It must own the device exclusively and
    /// keep IRQs masked and hardware access permitted for every read. On Arm,
    /// keep `storage` reserved in coherent, identity-mapped RAM until reset.
    pub unsafe fn open_raw(_storage: *mut Storage) -> Result<Self, Error> {
        #[cfg(target_arch = "aarch64")]
        let device = unsafe { qemu::disk_raw(core::ptr::addr_of_mut!((*_storage).queue))? };
        #[cfg(target_arch = "x86_64")]
        let blocks = unsafe {
            PrimaryMaster.init_polled_raw()?;
            PrimaryMaster.identify_raw()?
        };
        Ok(Self {
            #[cfg(target_arch = "aarch64")]
            device,
            #[cfg(target_arch = "x86_64")]
            blocks,
            #[cfg(target_arch = "x86_64")]
            failed: false,
            _local: core::marker::PhantomData,
        })
    }
}

impl BlockRead for Disk {
    type Error = Error;

    fn block_size(&self) -> usize {
        512
    }

    fn block_count(&self) -> u64 {
        #[cfg(target_arch = "aarch64")]
        return self.device.block_count();
        #[cfg(target_arch = "x86_64")]
        return self.blocks;
    }

    #[cfg(target_arch = "aarch64")]
    fn read_block(&mut self, lba: u64, out: &mut [u8]) -> Result<(), Error> {
        // SAFETY: The boot kernel owns the MMIO slot and dedicated queue.
        unsafe { self.device.read_block_raw(lba, out) }
    }

    #[cfg(target_arch = "x86_64")]
    fn read_block(&mut self, lba: u64, out: &mut [u8]) -> Result<(), Error> {
        if out.len() != 512 {
            return Err(Error::InvalidBufferLength);
        }
        if lba >= self.blocks {
            return Err(Error::LbaOutOfRange);
        }
        if self.failed {
            return Err(Error::Timeout);
        }
        let mut data = [0; 256];
        // SAFETY: The boot kernel keeps the channel exclusive and its stack
        // identity-mapped. The driver never retains access to this buffer.
        if let Err(error) = unsafe { PrimaryMaster.read_raw(&mut data[..], lba as u32) } {
            self.failed = true;
            return Err(error);
        }
        for (pair, word) in out.chunks_exact_mut(2).zip(data) {
            pair.copy_from_slice(&word.to_le_bytes());
        }
        Ok(())
    }
}
