OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

KERNEL_BASE = 0xffffffff80000000;
PAGE_SIZE = 0x1000;

PHDRS
{
    entry PT_LOAD FLAGS(5);
    tables PT_LOAD FLAGS(6);
    stack PT_LOAD FLAGS(6);
    text PT_LOAD FLAGS(5);
    rodata PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
}

SECTIONS
{
    . = 0x100000;
    .boot : {
        KEEP(*(.multiboot2))
        *(.boot.text .boot.rodata)
    } :entry
    .boot.bss ALIGN(PAGE_SIZE) (NOLOAD) : {
        *(.boot.bss)
    } :tables

    . += KERNEL_BASE;
    /* The boot stack comes first, before the code, so it and its guard
       page always stay inside the first 2 MiB that paging.rs splits into
       4 KiB pages, however large the code and assets grow. (It used to
       follow the code, and growing code pushed it past 2 MiB.) Everything
       after it is mapped by the boot stub's 2 MiB leaves. */
    .stack ALIGN(PAGE_SIZE) (NOLOAD) : AT(ADDR(.stack) - KERNEL_BASE) {
        /* paging.rs unmaps this page, so a stack overflow faults instead of
           silently overwriting the boot tables below the stack. */
        __stack_guard = .;
        . += PAGE_SIZE;
        __stack_bottom = .;
        /* 512 KiB: HTTPS certificate checks under the desktop loop (whose
           own frame is ~160 KiB) overflowed 256 KiB. */
        . += 0x80000;
        __stack_top = .;
    } :stack
    .text ALIGN(PAGE_SIZE) : AT(ADDR(.text) - KERNEL_BASE) {
        *(.text .text.*)
    } :text
    .rodata ALIGN(PAGE_SIZE) : AT(ADDR(.rodata) - KERNEL_BASE) {
        *(.rodata .rodata.*)
    } :rodata
    .data ALIGN(PAGE_SIZE) : AT(ADDR(.data) - KERNEL_BASE) {
        *(.data .data.* .got .got.*)
    } :data
    .bss ALIGN(PAGE_SIZE) (NOLOAD) : AT(ADDR(.bss) - KERNEL_BASE) {
        *(.bss .bss.* COMMON)
        . = ALIGN(PAGE_SIZE);
        __kernel_end = .;
    } :data

    /DISCARD/ : { *(.eh_frame .eh_frame.* .note.GNU-stack .comment) }
}

ASSERT((__stack_top - KERNEL_BASE) <= 0x200000,
       "the boot stack must end inside the first 2 MiB, which paging.rs splits into 4 KiB pages")
ASSERT((__kernel_end - KERNEL_BASE) <= 0x2000000,
       "the kernel image must end below 32 MiB, where DOOM's arena and GRUB modules go")
