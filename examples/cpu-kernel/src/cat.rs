#![no_std]
#![no_main]

mod abi;
use hardware_peripherals_primitives::syscall::Syscall;

#[inline(always)]
fn call(number: usize, a: usize, b: usize, c: usize) -> usize {
    unsafe {
        Syscall {
            number,
            args: [a, b, c, 0, 0, 0],
        }
        .invoke_raw()
    }
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".text.start")]
extern "C" fn _start() -> ! {
    let path = b"/hello.txt";
    let fd = call(abi::OPEN, path.as_ptr() as usize, path.len(), 0);
    if fd == abi::ERROR {
        exit(1);
    }
    let mut bytes = [0; 128];
    loop {
        let count = call(abi::READ, fd, bytes.as_mut_ptr() as usize, bytes.len());
        if count == 0 {
            exit(0);
        }
        if count > bytes.len() || call(abi::WRITE, 1, bytes.as_ptr() as usize, count) != count {
            exit(1);
        }
    }
}

fn exit(status: usize) -> ! {
    call(abi::EXIT, status, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    exit(1)
}
