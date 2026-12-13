# x86_64 QEMU smoke test

Run `./run.sh` to build and boot the kernel. It requires the Rust target
`x86_64-unknown-none`, QEMU, GRUB's `i386-pc` modules and `grub-mkrescue`,
`xorriso`, Python 3 and `timeout`. The kernel checks pending timer delivery
after nested CPU interrupt masking,
COM1 loopback and interrupt masking, VGA text reads/writes, PS/2 keyboard echo,
and an ATA PIO sector read from a generated test image in `target/`. Its last
check deliberately panics inside a mock write submission. The non-unwinding
panic handler checks that the pool slot is still locked before reporting success.

The kernel chooses the IRQ vector, timer interval, and UART settings. The
`Pic8259`, `Pit8254`, `Uart16550`, and `PrimaryMaster` methods implement the
actual peripheral setup. The boot runtime handles CPU setup; firmware leaves
VGA in text mode and configures the PS/2 and IDE controllers.
