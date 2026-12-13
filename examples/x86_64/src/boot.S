.section .multiboot,"a"
.balign 4
.long 0x1badb002, 0, -0x1badb002

.section .text.boot,"ax"
.code32
.global _start
_start:
    cli
    cld

    # GRUB zeroes .bss. Map the first 2 MiB with 4 KiB pages so the VGA
    # aperture can use an uncached mapping (PWT + PCD).
    mov eax, offset pdpt + 3
    mov [pml4], eax
    mov eax, offset pd + 3
    mov [pdpt], eax
    mov eax, offset pt + 3
    mov [pd], eax
    mov edi, offset pt
    mov eax, 3
    mov ecx, 512
1:
    mov [edi], eax
    add edi, 8
    add eax, 4096
    loop 1b
    or dword ptr [pt + 0xb8 * 8], 0x18

    mov eax, cr4
    or eax, 1 << 5                 # PAE
    mov cr4, eax
    mov eax, offset pml4
    mov cr3, eax
    mov ecx, 0xc0000080            # EFER
    rdmsr
    or eax, 1 << 8                 # LME
    wrmsr
    lgdt [gdt_ptr]
    mov eax, cr0
    or eax, 1 << 31                # Paging
    mov cr0, eax
    .byte 0xea                     # Far jump to 64-bit code selector
    .long long_mode
    .word {kernel_code_selector}

.code64
long_mode:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    lea rsp, [rip + stack_top]
    call {kernel_main}

.section .rodata
.balign 8
gdt:
    .quad 0, 0x00af9a000000ffff, 0x00cf92000000ffff
gdt_ptr:
    .word gdt_ptr - gdt - 1
    .long gdt

.section .bss
.balign 4096
pml4: .skip 4096
pdpt: .skip 4096
pd:   .skip 4096
pt:   .skip 4096
.balign 16
stack: .skip 16384
stack_top:
