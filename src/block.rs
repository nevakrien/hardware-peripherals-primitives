//! Allocation-free, synchronous block input.

pub trait BlockRead {
    type Error;

    fn block_size(&self) -> usize;
    fn block_count(&self) -> u64;

    /// Read one block. Reject an out-of-range LBA or incorrectly sized buffer.
    /// On error the contents of `out` are unspecified.
    fn read_block(&mut self, lba: u64, out: &mut [u8]) -> Result<(), Self::Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidBlock;

/// A disk image in ordinary memory; a partial trailing block is ignored.
pub struct SliceDisk<'a> {
    bytes: &'a [u8],
    size: usize,
}

impl<'a> SliceDisk<'a> {
    pub const fn new(bytes: &'a [u8], block_size: usize) -> Option<Self> {
        if block_size == 0 {
            None
        } else {
            Some(Self {
                bytes,
                size: block_size,
            })
        }
    }
}

impl BlockRead for SliceDisk<'_> {
    type Error = InvalidBlock;

    fn block_size(&self) -> usize {
        self.size
    }
    fn block_count(&self) -> u64 {
        (self.bytes.len() / self.size) as u64
    }
    fn read_block(&mut self, lba: u64, out: &mut [u8]) -> Result<(), InvalidBlock> {
        if out.len() != self.size || lba >= self.block_count() {
            return Err(InvalidBlock);
        }
        let start = lba as usize * self.size;
        out.copy_from_slice(&self.bytes[start..start + self.size]);
        Ok(())
    }
}
