//! Local CPU primitives for existing 4 KiB page tables. An address-space
//! switch changes translations, not CPU privilege. See [`switch_root`] for
//! the supported paging configurations.

use core::{
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
#[path = "arm/virtual_memory.rs"]
mod arch;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[path = "x86/virtual_memory.rs"]
mod arch;

pub const PAGE_SIZE: usize = 4096;

/// Translate a byte range into offsets within a caller-supplied region.
/// Rejects overflow and ranges outside `base..base + size`. A zero-length
/// request may start at the end of the region.
///
/// This checks integer bounds only. It does not check page tables, permissions,
/// or whether the address can be dereferenced. Use the offsets with backing
/// storage that the caller already has permission to access.
pub const fn range_offsets(
    base: usize,
    size: usize,
    address: usize,
    len: usize,
) -> Option<Range<usize>> {
    if base.checked_add(size).is_none() {
        return None;
    }
    let Some(start) = address.checked_sub(base) else {
        return None;
    };
    match start.checked_add(len) {
        Some(end) if end <= size => Some(start..end),
        _ => None,
    }
}

/// A 4 KiB-aligned physical page-table root. The address must be below 2^32
/// on x86 PAE, 2^40 on ARM32 LPAE, or 2^48 on the 64-bit backends. This checks
/// the address format only, not whether the CPU or kernel can use the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Root(u64);

impl Root {
    const ADDRESS_MASK: u64 = ((1 << arch::ROOT_ADDRESS_BITS) - 1) & !(PAGE_SIZE as u64 - 1);

    pub const fn new(physical_address: u64) -> Option<Self> {
        if physical_address & !Self::ADDRESS_MASK == 0 {
            Some(Self(physical_address))
        } else {
            None
        }
    }

    pub const fn physical_address(self) -> u64 {
        self.0
    }
}

/// Leaf permissions for a readable page. Upper-level restrictions and CPU
/// access controls (such as SMEP or PAN) still apply. This does not enforce W^X.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    /// Allow unprivileged access.
    pub user: bool,
    pub writable: bool,
    /// Allow instruction fetch at the page's intended privilege level. On
    /// x86, blocking supervisor fetch from executable user pages requires
    /// SMEP. On Arm user pages are always privileged execute-never.
    pub executable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionError {
    /// The entry is not present or valid as a leaf.
    InvalidEntry,
    /// The entry uses a descriptor feature this helper cannot update.
    UnsupportedEntry,
}

/// Change the permission bits of an existing 4 KiB leaf entry and leave
/// its frame, attributes and accessed/dirty bits intact. Does not invalidate
/// translations; the kernel must do that separately before relying on the
/// new permissions.
///
/// # Safety
/// Use a naturally aligned entry in a live, coherent page-table allocation,
/// at the last level, in the configuration supported by [`switch_root`].
/// Serialize software page-table edits and prevent unsynchronized access to
/// the affected mapping. Invalidate the affected translation on every CPU
/// that can cache it (or guarantee a flush before it next uses that mapping).
/// On x86 enable EFER.NXE and CR0.WP. On Arm use conventional stage-1
/// descriptors without permission indirection or overlays. The table walker
/// must interpret the entry in the same byte order as the CPU's data accesses.
/// Handle instruction-cache synchronization separately when making code live.
pub unsafe fn set_permissions(
    entry: &AtomicU64,
    permissions: Permissions,
) -> Result<(), PermissionError> {
    let mut old = entry.load(Ordering::Relaxed);
    loop {
        let new = arch::with_permissions(old, permissions)?;
        // A hardware page walker can update access/dirty bits concurrently.
        match entry.compare_exchange_weak(old, new, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Ok(()),
            Err(actual) => old = actual,
        }
    }
}

/// Read this CPU's current switchable root (CR3, TTBR0 or TTBR0_EL1).
///
/// # Safety
/// Use at the privilege level and with the paging configuration described by
/// [`switch_root`], including the alignment and address limits of [`Root`].
pub unsafe fn current_root() -> Root {
    Root(unsafe { arch::read_root() } & Root::ADDRESS_MASK)
}

/// Install a process or kernel-only root on the current CPU. Flushes local
/// non-global translations. Global mappings must be identical across roots.
///
/// # Safety
/// Run at ring 0, EL1 or ARM32 PL1 (not Hyp or Monitor), while pinned to this
/// CPU. Supply a valid, published table supported by the CPU's physical
/// address width. Paging must be enabled, except on AArch64: there this can
/// also install the initial TTBR0 after configuring the translation regime
/// but before enabling the MMU. This function does not enable paging.
/// Both roots must preserve all live kernel mappings (code, stack, data,
/// exception entry, etc.), and the caller must serialize context switches.
///
/// - **x86-64:** Use 4 KiB base pages, no PCID or LAM, and default CR3 cache flags.
/// - **x86:** Use legacy PAE paging (CR4.PAE set, not long mode), with a
///   page-aligned PDPT below 4 GiB and default CR3 cache flags. Non-PAE paging
///   is not supported.
/// - **AArch64:** Use a 4 KiB stage-1 EL1&0 regime with conventional
///   (non-LPA/LPA2) TTBR format, ASID zero (TCR.A1 = 0) and CnP disabled.
/// - **ARM32:** Use an Armv7-A-compatible CPU with LPAE and 4 KiB stage-1
///   long descriptors (TTBCR.EAE = 1), TTBR0 walks enabled and ASID zero
///   (TTBCR.A1 = 0). Short descriptors are not supported.
///
/// On Arm only TTBR0 (TTBR0_EL1 on AArch64) changes. Keep the kernel in
/// TTBR1 or mapped in both roots. If the kernel runs entirely from TTBR1,
/// install an empty lower table to deactivate user mappings.
pub unsafe fn switch_root(root: Root) {
    unsafe { arch::write_root(root.0) };
}

/// Invalidate the translation covering `virtual_address` in the current
/// context on this CPU, including a global entry for that address.
///
/// # Safety
/// Use the configuration of [`switch_root`] and a canonical, untagged virtual
/// address. Ensure the intended root is active and any preceding page-table
/// edits have been synchronized with this CPU. Does not shoot down other CPUs.
pub unsafe fn invalidate_page_local(virtual_address: usize) {
    unsafe { arch::invalidate_page(virtual_address) };
}

/// Flush this CPU's non-global translations. Arm also flushes globals.
///
/// # Safety
/// Use the configuration of [`switch_root`]. Ensure preceding table edits
/// have been synchronized with this CPU. Does not shoot down other CPUs.
pub unsafe fn flush_local() {
    unsafe { arch::flush() };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_offsets_checks_region_bounds_and_arithmetic() {
        assert_eq!(range_offsets(0x1000, 0x100, 0x1010, 0x10), Some(0x10..0x20));
        assert_eq!(range_offsets(0x1000, 0x100, 0x1100, 0), Some(0x100..0x100));
        assert_eq!(range_offsets(0x1000, 0x100, 0x1101, 0), None);
        assert_eq!(range_offsets(0x1000, 0x100, 0xfff, 1), None);
        assert_eq!(range_offsets(0x1000, 0x100, 0x10ff, 2), None);
        assert_eq!(range_offsets(0x1000, 0x100, 0x1001, usize::MAX), None);
        assert_eq!(range_offsets(usize::MAX - 1, 2, usize::MAX - 1, 1), None);
    }

    #[test]
    fn root_requires_alignment_and_supported_width() {
        assert_eq!(Root::new(0).unwrap().physical_address(), 0);
        #[cfg(target_arch = "x86")]
        let limit = 1 << 32;
        #[cfg(target_arch = "arm")]
        let limit = 1 << 40;
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        let limit = 1 << 48;
        let top = limit - PAGE_SIZE as u64;
        assert_eq!(Root::new(top).unwrap().physical_address(), top);
        assert_eq!(Root::new(0x1234), None);
        assert_eq!(Root::new(limit), None);
    }
}
