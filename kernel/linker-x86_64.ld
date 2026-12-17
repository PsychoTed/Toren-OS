/* Länkskript (x86_64). Kärnan är relokerbar (static PIE) så att Limine kan
 * placera den på en slumpad adress (KASLR). Varje del börjar på en egen sida
 * så att sidtabellerna kan ge exakt rätt rättigheter (W^X):
 *   .text   läs + kör
 *   .rodata bara läs
 *   .data/.bss läs + skriv, aldrig kör
 */
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(kmain)

PHDRS
{
    limine_requests PT_LOAD;
    text    PT_LOAD;
    rodata  PT_LOAD;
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

    . = ALIGN(4096);
    __data_start = .;
    .data : { *(.data .data.*) } :data
    .data.rel.ro : { *(.data.rel.ro .data.rel.ro.*) } :data
    .got : { *(.got .got.*) } :data
    .dynamic : { *(.dynamic) } :data :dynamic
    .bss : {
        *(.bss .bss.*)
        *(COMMON)
    } :data
    __data_end = .;
    __kernel_end = .;

    /DISCARD/ : { *(.eh_frame*) *(.note .note.*) *(.interp) }
}
