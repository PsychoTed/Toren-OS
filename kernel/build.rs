/// The last ABI version whose number was written by hand. Never changes (abi.d/README.md).
const ABI_MINOR_BASE: usize = 86;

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
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(format!("{out}/font.rs"), font()).unwrap();
    println!("cargo:rerun-if-changed={dir}/abi.d");
    std::fs::write(format!("{out}/abi_minor.rs"), abi_minor(&format!("{dir}/abi.d")).to_string()).unwrap();
}

/// The ABI's minor version: one more for each change in abi.d (abi.d/README.md).
fn abi_minor(dir: &str) -> usize {
    let names = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap());
    ABI_MINOR_BASE + names.filter(|name| name.ends_with(".md") && name != "README.md").count()
}

/// The tables of src/font.rs: the box around the ink of each character, and the pixels in it.
fn font() -> String {
    use noto_sans_mono_bitmap::{FontWeight::Regular, RasterHeight, get_raster, get_raster_width};
    const SIZE: RasterHeight = RasterHeight::Size20;
    let width = get_raster_width(Regular, SIZE);
    let (mut ink, mut pixels) = (Vec::new(), Vec::<u8>::new());
    for ch in (' '..='~').chain('\u{a1}'..='\u{ff}').chain(['\u{fffd}']) {
        // The font has no soft hyphen (U+00AD): it is drawn as '?', as everything else it lacks.
        let raster = get_raster(ch, Regular, SIZE).unwrap_or_else(|| get_raster('?', Regular, SIZE).unwrap());
        let rows: Vec<&[u8]> = raster.rows().collect();
        let inked = |x: usize| rows.iter().any(|row| row[x] != 0);
        let across: Vec<usize> = (0..width).filter(|&x| inked(x)).collect();
        let down: Vec<usize> = (0..rows.len()).filter(|&y| rows[y].iter().any(|&i| i != 0)).collect();
        let start = u16::try_from(pixels.len()).unwrap();
        let (Some(&left), Some(&right), Some(&top), Some(&bottom)) = (across.first(), across.last(), down.first(), down.last())
        else {
            ink.push(format!("Ink {{ start: {start}, left: 0, top: 0, width: 0, height: 0 }}"));
            continue;
        };
        for row in &rows[top..=bottom] {
            pixels.extend(&row[left..=right]);
        }
        let (w, h) = (right - left + 1, bottom - top + 1);
        ink.push(format!("Ink {{ start: {start}, left: {left}, top: {top}, width: {w}, height: {h} }}"));
    }
    format!(
        "pub const WIDTH: usize = {width};\npub const HEIGHT: usize = {};\n\
         static INK: [Ink; {}] = [{}];\nstatic PIXELS: [u8; {}] = {pixels:?};\n",
        SIZE.val(), ink.len(), ink.join(", "), pixels.len(),
    )
}
