//! Version 1 image: `CPP1`, ISA byte (1=x86-64, 2=AArch64), three zero bytes,
//! then position-fixed RX bytes starting with the entry instruction. No data
//! segments or relocations. The header is not an authenticity check.

pub const HEADER_SIZE: usize = 8;
pub const LOAD_ADDRESS: usize = 0x2000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Isa {
    X86_64 = 1,
    Aarch64 = 2,
}

#[cfg(target_arch = "x86_64")]
pub const NATIVE_ISA: Isa = Isa::X86_64;
#[cfg(target_arch = "aarch64")]
pub const NATIVE_ISA: Isa = Isa::Aarch64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidImage;

pub fn payload(bytes: &[u8], isa: Isa, max_len: usize) -> Result<&[u8], InvalidImage> {
    let (header, payload) = bytes.split_at_checked(HEADER_SIZE).ok_or(InvalidImage)?;
    if header[..4] != *b"CPP1"
        || header[4] != isa as u8
        || header[5..] != [0; 3]
        || payload.is_empty()
        || payload.len() > max_len
        || (isa == Isa::Aarch64 && payload.len() < 4)
    {
        return Err(InvalidImage);
    }
    Ok(payload)
}
