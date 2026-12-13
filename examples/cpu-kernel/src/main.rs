#![no_std]
#![no_main]

mod abi;
mod disk;

use core::{fmt::Write, mem::MaybeUninit};
use hardware_peripherals_primitives::{
    fat16::{Entry, Fat16},
    flat_program, qemu, qemu_bootstrap,
    scanout::{CpuScanout, FixedFramebuffer, text::TextConsole},
    single_task,
    syscall::Syscall,
};

qemu_bootstrap::start!(kernel);

const WIDTH: usize = 640;
const HEIGHT: usize = 400;
const WORDS: usize = WIDTH * HEIGHT;
const LIGHT: u32 = 0xe0e8f2;
const ACCENT: u32 = 0x63dfc6;
const MUTED: u32 = 0x9bacbf;

struct Storage {
    front: [u32; WORDS],
    back: [u32; WORDS],
    disk: disk::Storage,
    display: qemu::RamFbConfig,
    memory: single_task::Memory,
    kernel: MaybeUninit<Kernel>,
}

static mut STORAGE: Storage = Storage {
    front: [0; WORDS],
    back: [0; WORDS],
    disk: disk::Storage::new(),
    display: qemu::RamFbConfig::new(),
    memory: single_task::Memory::new(),
    kernel: MaybeUninit::uninit(),
};

struct Kernel {
    fs: Fat16<disk::Disk>,
    console: TextConsole<'static>,
    output: FixedFramebuffer,
    file: Option<(Entry, u32)>,
}

impl Kernel {
    fn present(&mut self) {
        unsafe { self.output.present_raw(self.console.pixels()) }.unwrap();
    }
}

fn kernel() -> ! {
    let storage = &raw mut STORAGE;
    unsafe { qemu::serial_init_raw() };
    let mut output = unsafe {
        qemu::ramfb_raw(
            &raw mut (*storage).display,
            &raw mut (*storage).front,
            WIDTH,
            HEIGHT,
        )
    }
    .unwrap();
    let mode = unsafe { output.init_raw() }.unwrap();
    let console = TextConsole::new(
        unsafe { &mut (*storage).back },
        mode,
        WIDTH,
        2,
        LIGHT,
        0x101923,
    )
    .unwrap();
    let fs = Fat16::mount(
        unsafe { disk::Disk::open_raw(&raw mut (*storage).disk) }.unwrap(),
        0,
    )
    .unwrap();
    let memory = unsafe { &raw mut (*storage).memory };
    let mut k = Kernel {
        fs,
        console,
        output,
        file: None,
    };
    k.console.clear();
    k.console.set_foreground(ACCENT);
    writeln!(k.console, "\n  CPU KERNEL  /  {}", core::env!("DEMO_ARCH")).unwrap();
    k.console.set_foreground(MUTED);
    k.console.write_bytes(b"  Read-only FAT16     CPU framebuffer\n  ------------------------------------\n\n  $ cat /hello.txt\n\n");
    k.console.set_foreground(LIGHT);
    k.present();

    let entry = k.fs.lookup(b"/cat.bin").unwrap();
    let mut image = [0; single_task::CODE_SIZE + flat_program::HEADER_SIZE];
    let len = entry.len as usize;
    assert!(len <= image.len());
    assert_eq!(k.fs.read_at(entry, 0, &mut image[..len]).unwrap(), len);
    let code = flat_program::payload(
        &image[..len],
        flat_program::NATIVE_ISA,
        single_task::CODE_SIZE,
    )
    .unwrap();
    let entry = single_task::entry!(Kernel);
    unsafe {
        assert!((&mut *memory).load(code));
        (&raw mut (*storage).kernel).cast::<Kernel>().write(k);
        single_task::enter_raw(memory, entry);
    }
}

impl single_task::Handler for Kernel {
    unsafe fn dispatch(call: Syscall) -> usize {
        let [a, b, c, ..] = call.args;
        // The runtime only dispatches on one CPU, with the task stopped and IRQs masked.
        let storage = &raw mut STORAGE;
        let kernel = unsafe { &mut *(&raw mut (*storage).kernel).cast::<Self>() };
        if call.number == abi::EXIT {
            finish(kernel, a);
        }
        let memory = unsafe { &mut (*storage).memory };
        match call.number {
            abi::OPEN => {
                if let Some(path) = memory.readable(a, b).filter(|p| p.len() <= 64)
                    && let Ok(entry) = kernel.fs.lookup(path)
                    && !entry.is_dir
                {
                    kernel.file = Some((entry, 0));
                    return 3;
                }
            }
            abi::READ if a == 3 => {
                if let Some((entry, offset)) = kernel.file.as_mut()
                    && let Some(out) = memory.writable(b, c)
                    && let Ok(n) = kernel.fs.read_at(*entry, *offset, out)
                {
                    *offset += n as u32;
                    return n;
                }
            }
            abi::WRITE if a == 1 => {
                if let Some(bytes) = memory.readable(b, c) {
                    kernel.console.write_bytes(bytes);
                    kernel.present();
                    unsafe { qemu::serial_write_raw(bytes) };
                    return bytes.len();
                }
            }
            _ => {}
        }
        abi::ERROR
    }

    unsafe fn fault() -> ! {
        unsafe { qemu::serial_write_raw(b"FAIL: CPU trap outside the syscall ABI\n") };
        if cfg!(feature = "check") {
            unsafe { qemu::exit_raw(2) }
        }
        qemu::idle()
    }
}

fn finish(k: &mut Kernel, status: usize) -> ! {
    k.console
        .set_foreground(if status == 0 { ACCENT } else { 0xff817d });
    writeln!(k.console, "\n  [cat exited with status {status}]").unwrap();
    k.present();
    unsafe {
        qemu::serial_write_raw(if status == 0 {
            b"PASS: cat exited 0\n"
        } else {
            b"FAIL: cat returned an error\n"
        })
    };
    if cfg!(feature = "check") {
        unsafe { qemu::exit_raw(if status == 0 { 0 } else { 1 }) }
    }
    qemu::idle()
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    struct Serial;
    impl Write for Serial {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            unsafe { qemu::serial_write_raw(s.as_bytes()) };
            Ok(())
        }
    }
    let _ = writeln!(Serial, "FAIL: {info}");
    if cfg!(feature = "check") {
        unsafe { qemu::exit_raw(1) }
    }
    qemu::idle()
}
