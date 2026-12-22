/* Linker script (aarch64): the same layout and reasons as linker-x86_64.ld. */
OUTPUT_FORMAT(elf64-littleaarch64)
ENTRY(kmain)

PHDRS
{
    limine_requests PT_LOAD;
    text    PT_LOAD;
    rodata  PT_LOAD;
    relro   PT_LOAD;
    data    PT_LOAD;
    dynamic PT_DYNAMIC;
}

SECTIONS
{
    . = 0xffffffff80000000;
    __kernel_start = .;

    __requests_start = .;
    .limine_requests : {
        KEEP(*(.limine_requests_start))
        KEEP(*(.limine_requests))
        KEEP(*(.limine_requests_end))
    } :limine_requests
    __requests_end = .;

    . = ALIGN(4096);
    __text_start = .;
    .text : { *(.text .text.*) } :text
    __text_end = .;

    . = ALIGN(4096);
    __rodata_start = .;
    .rodata : { *(.rodata .rodata.*) } :rodata
    .dynsym   : { *(.dynsym) } :rodata
    .dynstr   : { *(.dynstr) } :rodata
    .gnu.hash : { *(.gnu.hash) } :rodata
    .hash     : { *(.hash) } :rodata
    .rela.dyn : { *(.rela .rela.*) } :rodata
    .relr.dyn : { *(.relr.dyn) } :rodata
    __rodata_end = .;

    /* Relocated once by Limine, then read-only (DOS-188). Must come before
     * `.data`: an input section goes to the first output section that
     * matches it, and `.data.*` also matches `.data.rel.ro.*`. */
    . = ALIGN(4096);
    __relro_start = .;
    .data.rel.ro : { *(.data.rel.ro .data.rel.ro.*) } :relro
    .got : { *(.got .got.*) } :relro
    .dynamic : { *(.dynamic) } :relro :dynamic
    . = ALIGN(4096);
    __relro_end = .;

    __data_start = .;
    .data : { *(.data .data.*) } :data
    .bss : {
        *(.bss .bss.*)
        *(COMMON)
    } :data
    __data_end = .;
    __kernel_end = .;

    /DISCARD/ : { *(.eh_frame*) *(.note .note.*) *(.interp) }
}
