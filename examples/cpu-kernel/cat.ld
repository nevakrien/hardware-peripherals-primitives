ENTRY(_start)
PHDRS { image PT_LOAD FLAGS(5); }
SECTIONS {
    . = 0x20000000;
    .image : {
        KEEP(*(.text.start))
        *(.text .text.* .rodata .rodata.*)
    } :image
    .got : { *(.got .got.*) } :image
    .unsupported : {
        *(.data .data.* .bss .bss.* COMMON .tdata .tdata.* .tbss .tbss.*)
    } :image
    /DISCARD/ : { *(.eh_frame .eh_frame_hdr) }
    ASSERT(SIZEOF(.unsupported) == 0, "flat programs cannot have writable globals")
    ASSERT(SIZEOF(.image) <= 16K, "program exceeds RX area")
    ASSERT(_start == 0x20000000, "entry must be the first byte of the payload")
}
