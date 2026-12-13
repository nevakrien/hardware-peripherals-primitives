ENTRY(_start)
SECTIONS {
    /* QEMU virt RAM starts at 0x40000000. */
    . = 0x40080000;
    .text : { KEEP(*(.text.boot)) *(.text .text.*) }
    .rodata : { *(.rodata .rodata.*) }
    .data : { *(.data .data.*) }
    .bss (NOLOAD) : { *(.bss .bss.*) . = ALIGN(16); . += 64K; stack_top = .; }
}
