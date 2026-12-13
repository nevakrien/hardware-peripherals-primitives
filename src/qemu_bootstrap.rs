//! Minimal single-CPU bootstrap for QEMU PC and Arm `virt` kernels.

/// Define `_start`, using Multiboot 1 on x86-64 or direct ELF boot on AArch64.
/// Link at 1 MiB (PC) or 0x40080000 (virt), retain `.multiboot` (PC, in the
/// first 8 KiB of the file), and gather `.text.boot`, `.data.*` and `.bss.*`.
/// Pass a Rust `fn() -> !`. Boot one CPU with zeroed BSS.
#[macro_export]
macro_rules! qemu_bootstrap_start {
    ($kernel:path) => {
        const _: fn() -> ! = $kernel;

        #[cfg(target_arch = "aarch64")]
        ::core::arch::global_asm!(r#"
            .section .text.boot,"ax"
            .global _start
        _start:
            msr daifset, #0xf
            msr spsel, #1
            ldr x0, =hpp_boot_stack_top
            mov sp, x0
            bl {kernel}
            brk #0

            .section .bss.hpp_boot,"aw",%nobits
            .balign 16
            .skip 65536
        hpp_boot_stack_top:
        "#, kernel = sym $kernel);

        #[cfg(target_arch = "x86_64")]
        ::core::arch::global_asm!(r#"
            .section .multiboot,"a"
            .balign 4
            .long 0x1badb002, 0, -0x1badb002

            .section .text.boot,"ax"
            .code32
            .global _start
        _start:
            cli
            cld
            mov eax, offset hpp_pdpt + 7
            mov [hpp_pml4], eax
            mov eax, offset hpp_boot_pd + 7
            mov [hpp_pdpt], eax
            mov edi, offset hpp_boot_pd
            mov eax, 0x83            # Supervisor-only 2 MiB leaves
            mov ecx, 512
        2:
            mov [edi], eax
            add edi, 8
            add eax, 0x200000
            loop 2b
            mov eax, 1 << 5          # PAE, no PCID or user extension state
            mov cr4, eax
            mov eax, offset hpp_pml4
            mov cr3, eax
            mov ecx, 0xc0000080
            rdmsr
            or eax, (1 << 8) | (1 << 11) # LME, NXE
            wrmsr
            lgdt [hpp_gdt_ptr]
            mov eax, cr0
            or eax, (1 << 31) | (1 << 16) | (1 << 3) # PG, WP, TS (no FP/SIMD)
            mov cr0, eax
            .byte 0xea
            .long hpp_long_mode
            .word 8

            .code64
        hpp_long_mode:
            mov ax, 0x10
            mov ds, ax
            mov es, ax
            mov ss, ax
            lea rsp, [rip + hpp_boot_stack_top]
            call {kernel}
            ud2

            .section .rodata.hpp_boot,"a"
            .balign 8
        hpp_boot_gdt:
            .quad 0, 0x00af9a000000ffff, 0x00cf92000000ffff
        hpp_gdt_ptr:
            .word hpp_gdt_ptr - hpp_boot_gdt - 1
            .long hpp_boot_gdt

            .section .bss.hpp_boot,"aw",@nobits
            .balign 4096
        hpp_pml4: .skip 4096
        hpp_pdpt: .skip 4096
        hpp_boot_pd: .skip 4096
            .balign 16
            .skip 65536
        hpp_boot_stack_top:
        "#, kernel = sym $kernel);
    };
}

pub use crate::qemu_bootstrap_start as start;
