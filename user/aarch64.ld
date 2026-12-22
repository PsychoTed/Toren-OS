/* Programs for aarch64-unknown-none, added to the linker's own layout.

   A program is a static PIE, so every pointer in it is written at startup (libtoren::relocate).
   The core and alloc libraries that rustup has for this target were not built for that: they keep
   tables of pointers in .rodata. Put all of .rodata with the relocated tables, which startup makes
   read-only before the first Rust code runs (PT_GNU_RELRO). The x86-64 libraries need none of this. */
SECTIONS {
    .data.rel.ro : { *(.data.rel.ro .data.rel.ro.*) *(.rodata .rodata.*) }
}
INSERT AFTER .dynamic;
