//! Restore an integer CPU context and enter 64-bit user mode. The kernel owns
//! address spaces, trap entry, TLS and extended register state. The same restore
//! operation can launch a new task or resume one from a validated saved context.

#[cfg(target_arch = "aarch64")]
#[path = "arm/user.rs"]
mod arch;
#[cfg(target_arch = "x86_64")]
#[path = "x86/user.rs"]
mod arch;

pub use arch::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_entry_stack_obeys_native_abi() {
        #[cfg(target_arch = "x86_64")]
        {
            assert_eq!(function_entry_stack(0x100f), Some(0xff8));
            assert_eq!(function_entry_stack(15), None);
        }
        #[cfg(target_arch = "aarch64")]
        assert_eq!(function_entry_stack(0x100f), Some(0x1000));
    }
}
