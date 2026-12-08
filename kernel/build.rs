// Väljer rätt länkskript beroende på målarkitektur.
fn main() {
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let script = format!("{dir}/linker-{arch}.ld");
    println!("cargo:rustc-link-arg-bins=-T{script}");
    if arch == "x86_64" {
        // Relokerbar kärna (static PIE) för KASLR. Limine sköter relokeringen.
        println!("cargo:rustc-link-arg-bins=-zmax-page-size=0x1000");
    } else {
        println!("cargo:rustc-link-arg-bins=--no-pie");
    }
    println!("cargo:rerun-if-changed={script}");
}
