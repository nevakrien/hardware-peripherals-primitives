#![cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]

use hardware_peripherals_primitives::syscall::Syscall;

#[test]
fn invoke_native_getpid() {
    #[cfg(target_arch = "x86_64")]
    const GETPID: usize = 39;
    #[cfg(target_arch = "aarch64")]
    const GETPID: usize = 172;

    let result = unsafe {
        Syscall {
            number: GETPID,
            args: [0; 6],
        }
        .invoke_raw()
    };
    assert_eq!(result, std::process::id() as usize);
}
