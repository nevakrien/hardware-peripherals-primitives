# x86_64 QEMU smoke test

Run `./run.sh` to build and boot the kernel. It requires the Rust target
`x86_64-unknown-none`, QEMU, GRUB's `i386-pc` modules and `grub-mkrescue`,
`xorriso`, Python 3 and `timeout`. The kernel checks pending timer delivery
after nested CPU interrupt masking,
COM1 loopback and interrupt masking, VGA text reads/writes, PS/2 keyboard echo,
and an ATA PIO sector read from a generated test image in `target/`.
