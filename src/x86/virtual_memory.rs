use core::arch::asm;

use super::{PermissionError, Permissions};

#[cfg(target_arch = "x86")]
pub(super) const ROOT_ADDRESS_BITS: u32 = 32;
#[cfg(target_arch = "x86_64")]
pub(super) const ROOT_ADDRESS_BITS: u32 = 48;

pub(super) fn with_permissions(old: u64, p: Permissions) -> Result<u64, PermissionError> {
    const RW: u64 = 1 << 1;
    const USER: u64 = 1 << 2;
    const NX: u64 = 1 << 63;
    if old & 1 == 0 {
        return Err(PermissionError::InvalidEntry);
    }
    Ok((old & !(RW | USER | NX))
        | if p.writable { RW } else { 0 }
        | if p.user { USER } else { 0 }
        | if p.executable { 0 } else { NX })
}

pub(super) unsafe fn read_root() -> u64 {
    let root: usize;
    unsafe { asm!("mov {}, cr3", out(reg) root, options(nostack, preserves_flags)) };
    root as u64
}

pub(super) unsafe fn write_root(root: u64) {
    unsafe { asm!("mov cr3, {}", in(reg) root as usize, options(nostack, preserves_flags)) };
}

pub(super) unsafe fn invalidate_page(address: usize) {
    unsafe { asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags)) };
}

pub(super) unsafe fn flush() {
    unsafe { write_root(read_root()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_only_change_rw_user_and_nx() {
        // Present + cache/access/dirty/PAT/global bits and a frame.
        let entry = 0x1234_51f9;
        let user_rw = Permissions {
            user: true,
            writable: true,
            executable: false,
        };
        let kernel_rx = Permissions {
            user: false,
            writable: false,
            executable: true,
        };
        let changed = with_permissions(entry, user_rw).unwrap();
        assert_eq!(changed, entry | 6 | (1 << 63));
        assert_eq!(with_permissions(changed, kernel_rx), Ok(entry));
        assert_eq!(
            with_permissions(entry & !1, kernel_rx),
            Err(PermissionError::InvalidEntry)
        );
    }
}
