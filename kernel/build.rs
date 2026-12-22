// Väljer rätt länkskript beroende på målarkitektur.
fn main() {
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let script = format!("{dir}/linker-{arch}.ld");
    println!("cargo:rustc-link-arg-bins=-T{script}");
    // Relocatable kernel (static PIE) for KASLR. Limine relocates it.
    println!("cargo:rustc-link-arg-bins=-zmax-page-size=0x1000");
    // Packed relative relocations (DT_RELR, Limine supports them): the same KASLR
    // relocations in ~0.5 KiB instead of ~35 KiB of RELA entries.
    println!("cargo:rustc-link-arg-bins=-zpack-relative-relocs");
    if arch != "x86_64" {
        // The x86_64 target links like this by itself.
        println!("cargo:rustc-link-arg-bins=-pie");
        println!("cargo:rustc-link-arg-bins=--no-dynamic-linker");
        println!("cargo:rustc-link-arg-bins=-ztext");
    }
    println!("cargo:rerun-if-changed={script}");
}
