.text
.balign 2048
.global {vectors}
{vectors}:
    // Sixteen 128-byte slots. EL1h IRQ is slot 5 (VBAR + 0x280).
    .rept 5
    b .
    .balign 128
    .endr
    b 2f
    .balign 128
    .rept 10
    b .
    .balign 128
    .endr
2:
    // AAPCS64 preserves x19-x29. ELR/SPSR remain live; no nesting.
    stp x0, x1, [sp, #-160]!
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x30, [sp, #144]
    bl {dispatch}
    ldp x18, x30, [sp, #144]
    ldp x16, x17, [sp, #128]
    ldp x14, x15, [sp, #112]
    ldp x12, x13, [sp, #96]
    ldp x10, x11, [sp, #80]
    ldp x8, x9, [sp, #64]
    ldp x6, x7, [sp, #48]
    ldp x4, x5, [sp, #32]
    ldp x2, x3, [sp, #16]
    ldp x0, x1, [sp], #160
    eret
