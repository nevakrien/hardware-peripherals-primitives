#[cfg(target_arch = "aarch64")]
use core::arch::asm;

use super::{PermissionError, Permissions};

#[cfg(target_arch = "arm")]
#[path = "virtual_memory_aarch32.rs"]
mod aarch32;
#[cfg(target_arch = "arm")]
pub(super) use aarch32::{ROOT_ADDRESS_BITS, flush, invalidate_page, read_root, write_root};

#[cfg(target_arch = "aarch64")]
pub(super) const ROOT_ADDRESS_BITS: u32 = 48;

pub(super) fn with_permissions(old: u64, p: Permissions) -> Result<u64, PermissionError> {
    encode_permissions(old, p, cfg!(target_arch = "arm"))
}

fn encode_permissions(old: u64, p: Permissions, aarch32: bool) -> Result<u64, PermissionError> {
    const USER: u64 = 1 << 6;
    const RO: u64 = 1 << 7;
    const PXN: u64 = 1 << 53;
    const XN: u64 = 1 << 54;
    const DBM: u64 = 1 << 51;
    const CONTIGUOUS: u64 = 1 << 52;

    if old & 3 != 3 {
        return Err(PermissionError::InvalidEntry);
    }
    // Reject hardware-managed writable overrides and grouped translations.
    if old & (DBM | CONTIGUOUS) != 0 {
        return Err(PermissionError::UnsupportedEntry);
    }
    // In AArch32 bit 54 forbids execution at both privilege levels. In
    // AArch64's EL1&0 regime it forbids only unprivileged execution (UXN).
    Ok((old & !(USER | RO | PXN | XN))
        | if p.user { USER } else { 0 }
        | if p.writable { 0 } else { RO }
        | if p.executable && !p.user { 0 } else { PXN }
        | if !p.executable || (!aarch32 && !p.user) {
            XN
        } else {
            0
        })
}

#[cfg(target_arch = "aarch64")]
pub(super) unsafe fn read_root() -> u64 {
    let root: u64;
    unsafe { asm!("mrs {}, ttbr0_el1", out(reg) root, options(nostack, preserves_flags)) };
    root
}

#[cfg(target_arch = "aarch64")]
pub(super) unsafe fn write_root(root: u64) {
    unsafe {
        asm!(
            "dsb ishst",
            "msr ttbr0_el1, {}",
            "isb",
            "tlbi vmalle1",
            "dsb ish",
            "isb",
            in(reg) root,
            options(nostack, preserves_flags)
        )
    };
}

#[cfg(target_arch = "aarch64")]
pub(super) unsafe fn invalidate_page(address: usize) {
    // VAAE1 takes VA[55:12] and invalidates for all ASIDs on this PE.
    let operand = (address >> 12) & ((1 << 44) - 1);
    unsafe {
        asm!(
            "dsb ishst", "tlbi vaae1, {}", "dsb ish", "isb",
            in(reg) operand, options(nostack, preserves_flags)
        )
    };
}

#[cfg(target_arch = "aarch64")]
pub(super) unsafe fn flush() {
    unsafe {
        asm!(
            "dsb ishst",
            "tlbi vmalle1",
            "dsb ish",
            "isb",
            options(nostack, preserves_flags)
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_preserve_frame_and_attributes() {
        // Valid page with nG, AF and memory attributes.
        let entry = 0x1234_5f07;
        let user_rx = Permissions {
            user: true,
            writable: false,
            executable: true,
        };
        let kernel_rw = Permissions {
            user: false,
            writable: true,
            executable: false,
        };
        let changed = with_permissions(entry, user_rx).unwrap();
        assert_eq!(changed, entry | (3 << 6) | (1 << 53));
        assert_eq!(with_permissions(changed, kernel_rw), Ok(entry | (3 << 53)));
        assert_eq!(
            with_permissions(entry & !2, user_rx),
            Err(PermissionError::InvalidEntry)
        );
        for unsupported in [1 << 51, 1 << 52] {
            assert_eq!(
                with_permissions(entry | unsupported, user_rx),
                Err(PermissionError::UnsupportedEntry)
            );
        }
    }

    #[test]
    fn executable_kernel_page_uses_the_right_xn_encoding() {
        let entry = 0x1234_5f07;
        let kernel_rx = Permissions {
            user: false,
            writable: false,
            executable: true,
        };
        assert_eq!(
            encode_permissions(entry, kernel_rx, true),
            Ok(entry | (1 << 7))
        );
        assert_eq!(
            encode_permissions(entry, kernel_rx, false),
            Ok(entry | (1 << 7) | (1 << 54))
        );
    }
}
