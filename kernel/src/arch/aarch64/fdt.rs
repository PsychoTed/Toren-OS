// SPDX-License-Identifier: MIT OR Apache-2.0
//! A reader for flattened device trees (Devicetree Specification v0.4, chapter 5).
//!
//! On ARM the firmware describes the hardware with this blob: where the serial
//! port, the interrupt controller and the timer are. Only what the kernel needs
//! at boot is read. The blob comes from outside the kernel, so every offset is
//! checked: a damaged tree gives `None` or ends the walk, never a bad access.

#![forbid(unsafe_code)]

const MAGIC: u32 = 0xd00d_feed;
const BEGIN_NODE: u32 = 1;
const END_NODE: u32 = 2;
const PROP: u32 = 3;
const NOP: u32 = 4;
/// Nodes deeper than this end the walk (real trees have about 6 levels).
const MAX_DEPTH: usize = 12;

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// `cells` 32-bit cells as one number. Three-cell (PCI) addresses are not numbers.
fn number(b: &[u8], at: usize, cells: u32) -> Option<u64> {
    match cells {
        0 => Some(0),
        1 => be32(b, at).map(u64::from),
        2 => Some(u64::from(be32(b, at)?) << 32 | u64::from(be32(b, at.checked_add(4)?)?)),
        _ => None,
    }
}

fn text(b: &[u8]) -> &str {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    core::str::from_utf8(&b[..end]).unwrap_or("")
}

#[derive(Clone, Copy)]
pub struct Fdt<'a> {
    nodes: &'a [u8],
    strings: &'a [u8],
}

/// The length of the blob, from its first 8 bytes.
pub fn total_size(header: &[u8; 8]) -> Option<usize> {
    (be32(header, 0)? == MAGIC).then_some(be32(header, 4)? as usize)
}

/// One level of the walk: the node, and how its children write addresses.
#[derive(Clone, Copy)]
struct Level<'a> {
    name: &'a str,
    props: Props<'a>,
    address_cells: u32,
    size_cells: u32,
}

#[derive(Clone, Copy)]
struct Props<'a> {
    tokens: &'a [u8],
    strings: &'a [u8],
}

/// The property token at `at`: (name, value, offset of the next token).
fn property<'a>(tokens: &'a [u8], strings: &'a [u8], at: usize) -> Option<(&'a str, &'a [u8], usize)> {
    let len = be32(tokens, at.checked_add(4)?)? as usize;
    let name = text(strings.get(be32(tokens, at.checked_add(8)?)? as usize..)?);
    let start = at.checked_add(12)?;
    let end = start.checked_add(len)?;
    Some((name, tokens.get(start..end)?, end.checked_next_multiple_of(4)?))
}

impl<'a> Props<'a> {
    fn get(&self, wanted: &str) -> Option<&'a [u8]> {
        let mut at = 0;
        loop {
            match be32(self.tokens, at)? {
                NOP => at = at.checked_add(4)?,
                PROP => {
                    let (name, value, next) = property(self.tokens, self.strings, at)?;
                    if name == wanted {
                        return Some(value);
                    }
                    at = next;
                }
                _ => return None,
            }
        }
    }
}

/// A node during a walk, with the path to it.
pub struct Node<'a, 'w> {
    levels: &'w [Level<'a>],
}

impl<'a> Node<'a, '_> {
    fn own(&self) -> &Level<'a> {
        &self.levels[self.levels.len() - 1]
    }

    pub fn prop(&self, name: &str) -> Option<&'a [u8]> {
        self.own().props.get(name)
    }

    pub fn text(&self, name: &str) -> Option<&'a str> {
        self.prop(name).map(text)
    }

    pub fn cell(&self, name: &str, index: usize) -> Option<u32> {
        be32(self.prop(name)?, index.checked_mul(4)?)
    }

    pub fn compatible(&self, wanted: &[&str]) -> bool {
        self.prop("compatible").is_some_and(|list| list.split(|&c| c == 0).any(|c| wanted.iter().any(|w| w.as_bytes() == c)))
    }

    /// A node without `status`, or with `okay`, is in use.
    pub fn enabled(&self) -> bool {
        self.text("status").is_none_or(|s| matches!(s, "okay" | "ok"))
    }

    /// Whether this is the node at `path` (`/soc/serial@7d001000`).
    pub fn is_at(&self, path: &str) -> bool {
        let mut parts = path.split('/').skip(1);
        path.starts_with('/') && self.levels[1..].iter().all(|l| parts.next() == Some(l.name)) && parts.next().is_none()
    }

    /// Entry `index` of `reg` as (CPU address, length): the address is
    /// translated through the `ranges` of every bus above the node.
    pub fn reg(&self, index: usize) -> Option<(u64, u64)> {
        let (_, buses) = self.levels.split_last()?;
        let bus = buses.last()?;
        let bytes = |cells: u32| (cells as usize).checked_mul(4);
        let entry = bytes(bus.address_cells.checked_add(bus.size_cells)?)?;
        let at = entry.checked_mul(index)?;
        let reg = self.prop("reg")?;
        let mut address = number(reg, at, bus.address_cells)?;
        let size = number(reg, at.checked_add(bytes(bus.address_cells)?)?, bus.size_cells)?;
        for pair in buses.windows(2).rev() {
            let (parent, bus) = (&pair[0], &pair[1]);
            // No `ranges`: the CPU cannot reach this bus by address.
            let ranges = bus.props.get("ranges")?;
            if ranges.is_empty() {
                continue;
            }
            let (child, up) = (bytes(bus.address_cells)?, bytes(parent.address_cells)?);
            let entry = child.checked_add(up)?.checked_add(bytes(bus.size_cells)?)?;
            address = ranges.chunks_exact(entry.max(1)).find_map(|r| {
                let offset = address.checked_sub(number(r, 0, bus.address_cells)?)?;
                let length = number(r, child.checked_add(up)?, bus.size_cells)?;
                (offset < length && size <= length - offset).then_some(())?;
                number(r, child, parent.address_cells)?.checked_add(offset)
            })?;
        }
        Some((address, size))
    }
}

impl<'a> Fdt<'a> {
    pub fn new(blob: &'a [u8]) -> Option<Fdt<'a>> {
        if be32(blob, 0)? != MAGIC || be32(blob, 24)? > 17 {
            return None; // not a tree, or a version that is not readable as 17
        }
        Some(Fdt { nodes: blob.get(be32(blob, 8)? as usize..)?, strings: blob.get(be32(blob, 12)? as usize..)? })
    }

    /// Visit the nodes in order until `f` returns a value.
    pub fn find<T>(&self, mut f: impl FnMut(&Node<'a, '_>) -> Option<T>) -> Option<T> {
        let empty = Level { name: "", props: Props { tokens: &[], strings: &[] }, address_cells: 2, size_cells: 1 };
        let mut levels = [empty; MAX_DEPTH];
        let mut depth = 0;
        let mut at = 0;
        loop {
            let token = be32(self.nodes, at)?;
            at = at.checked_add(4)?;
            match token {
                BEGIN_NODE => {
                    let name = text(self.nodes.get(at..)?);
                    at = at.checked_add(name.len())?.checked_add(1)?.checked_next_multiple_of(4)?;
                    let props = Props { tokens: self.nodes.get(at..)?, strings: self.strings };
                    let cells = |name, default| props.get(name).and_then(|v| be32(v, 0)).unwrap_or(default);
                    *levels.get_mut(depth)? =
                        Level { name, props, address_cells: cells("#address-cells", 2), size_cells: cells("#size-cells", 1) };
                    depth += 1;
                    if let Some(found) = f(&Node { levels: &levels[..depth] }) {
                        return Some(found);
                    }
                }
                END_NODE => depth = depth.checked_sub(1)?,
                PROP => at = property(self.nodes, self.strings, at.checked_sub(4)?)?.2,
                NOP => {}
                _ => return None, // FDT_END, or damage
            }
        }
    }

    /// The path in `/chosen/stdout-path`, aliases resolved and options removed.
    pub fn stdout_path(&self) -> Option<&'a str> {
        let value = self.find(|n| if n.is_at("/chosen") { n.text("stdout-path") } else { None })?;
        let path = value.split(':').next()?;
        if path.starts_with('/') {
            return Some(path);
        }
        self.find(|n| if n.is_at("/aliases") { n.text(path) } else { None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a tree the way `dtc` lays it out.
    #[derive(Default)]
    struct Builder {
        nodes: Vec<u8>,
        strings: Vec<u8>,
    }

    impl Builder {
        fn token(&mut self, v: u32) {
            self.nodes.extend(v.to_be_bytes());
        }
        fn pad(&mut self) {
            while self.nodes.len() % 4 != 0 {
                self.nodes.push(0);
            }
        }
        fn node(&mut self, name: &str, inner: impl FnOnce(&mut Self)) {
            self.token(BEGIN_NODE);
            self.nodes.extend(name.bytes().chain([0]));
            self.pad();
            inner(self);
            self.token(END_NODE);
        }
        fn prop(&mut self, name: &str, value: &[u8]) {
            self.token(PROP);
            self.token(value.len() as u32);
            self.token(self.strings.len() as u32);
            self.strings.extend(name.bytes().chain([0]));
            self.nodes.extend(value);
            self.pad();
        }
        fn cells(&mut self, name: &str, cells: &[u32]) {
            let bytes: Vec<u8> = cells.iter().flat_map(|c| c.to_be_bytes()).collect();
            self.prop(name, &bytes);
        }
        fn finish(mut self) -> Vec<u8> {
            self.token(9);
            let strings_at = 40 + self.nodes.len();
            let total = strings_at + self.strings.len();
            let header = [MAGIC, total as u32, 40, strings_at as u32, 0, 17, 16, 0, self.strings.len() as u32, self.nodes.len() as u32];
            header.iter().flat_map(|c| c.to_be_bytes()).chain(self.nodes).chain(self.strings).collect()
        }
    }

    /// The shape of the Raspberry Pi 5's tree: 32-bit bus addresses under `/soc`.
    fn pi5_like() -> Vec<u8> {
        let mut b = Builder::default();
        b.node("", |b| {
            b.cells("#address-cells", &[2]);
            b.cells("#size-cells", &[2]);
            b.node("aliases", |b| b.prop("serial10", b"/soc@107c000000/serial@7d001000\0"));
            b.node("chosen", |b| b.prop("stdout-path", b"serial10:115200n8\0"));
            b.node("soc@107c000000", |b| {
                b.cells("#address-cells", &[1]);
                b.cells("#size-cells", &[1]);
                b.cells("ranges", &[0, 0x10, 0, 0x8000_0000]);
                b.node("serial@7d001000", |b| {
                    b.prop("compatible", b"arm,pl011\0arm,primecell\0");
                    b.cells("reg", &[0x7d00_1000, 0x200]);
                    b.cells("interrupts", &[0, 121, 4]);
                });
                b.node("other@1", |b| {
                    b.prop("compatible", b"x\0");
                    b.prop("status", b"disabled\0");
                    b.cells("reg", &[0x9000_0000, 0x10]);
                });
            });
        });
        b.finish()
    }

    #[test]
    fn finds_and_translates_the_console() {
        let blob = pi5_like();
        let fdt = Fdt::new(&blob).unwrap();
        let path = fdt.stdout_path().unwrap();
        assert_eq!(path, "/soc@107c000000/serial@7d001000");
        let found = fdt.find(|n| n.is_at(path).then(|| (n.compatible(&["arm,pl011"]), n.enabled(), n.reg(0), n.cell("interrupts", 1))));
        assert_eq!(found, Some((true, true, Some((0x10_7d00_1000, 0x200)), Some(121))));
    }

    #[test]
    fn address_outside_the_bus_window_has_no_translation() {
        let blob = pi5_like();
        let found = Fdt::new(&blob).unwrap().find(|n| n.compatible(&["x"]).then(|| (n.enabled(), n.reg(0), n.reg(7))));
        assert_eq!(found, Some((false, None, None)));
    }

    #[test]
    fn damaged_trees_never_panic() {
        let blob = pi5_like();
        let read = |blob: &[u8]| {
            if let Some(fdt) = Fdt::new(blob) {
                let _ = fdt.stdout_path();
                let _ = fdt.find(|n| -> Option<()> {
                    let _ = (n.reg(0), n.reg(usize::MAX), n.compatible(&["x"]), n.cell("reg", usize::MAX));
                    None
                });
            }
        };
        for end in 0..blob.len() {
            read(&blob[..end]);
        }
        for at in 0..blob.len() {
            for value in [0, 1, 3, 0x7f, 0xff] {
                let mut bad = blob.clone();
                bad[at] = value;
                read(&bad);
            }
        }
    }
}
