// SPDX-License-Identifier: MIT OR Apache-2.0
//! Täckningsstyrd motsvarighet till modelltestet i tests/fs.rs: godtyckliga filoperationer
//! (alla styckstorlekar, positioner nära stycke- och blockgränser, hål, avkortning, borttagning)
//! mot en modell, med bekräftelser och ommonteringar på en liten enhet så att utrymmet tar slut.
//! Krav: ingen panik, samma innehåll som modellen, och efter ett fel ger ommontering exakt den
//! senast bekräftade transaktionen.
#![no_main]

use std::collections::BTreeMap;

use arbitrary::Arbitrary;
use dfs::dev::MemDevice;
use dfs::fs::{Fs, FsError};
use libfuzzer_sys::fuzz_target;

#[derive(Debug, Arbitrary)]
enum Op {
    Create {
        log2: u8,
    },
    Write {
        file: u8,
        pos: u32,
        len: u16,
        fill: u8,
    },
    Truncate {
        file: u8,
        size: u32,
    },
    Read {
        file: u8,
        pos: u32,
        len: u32,
    },
    Remove {
        file: u8,
    },
    Commit,
    Reopen,
}

#[derive(Debug, Arbitrary)]
struct Input {
    trim: bool,
    ops: Vec<Op>,
}

const POOL: [u8; 16] = [7; 16];
const DEV: [u8; 16] = [8; 16];
const BLOCKS: u64 = 512;
/// Positioner inom 1 MiB: flera stycken även med 128 KiB.
const SPAN: u32 = 1 << 20;

type Model = BTreeMap<u64, Vec<u8>>;

fn same(fs: &mut Fs<MemDevice>, m: &Model) {
    for (&f, want) in m {
        assert_eq!(fs.stat(f).expect("stat").size, want.len() as u64);
        let got = fs.read(f, 0, want.len()).expect("read");
        assert!(got == *want, "fil {f} skiljer sig från modellen");
    }
}

fn pick(m: &Model, i: u8) -> Option<u64> {
    m.keys().nth(i as usize % m.len().max(1)).copied()
}

fuzz_target!(|input: Input| {
    let mut fs = Fs::create(MemDevice::new(BLOCKS), POOL, DEV, input.trim).expect("create");
    let mut m = Model::new();
    let mut committed = m.clone();
    for op in input.ops.iter().take(200) {
        let r: Result<(), FsError> = match *op {
            Op::Create { log2 } => fs.create_file(Some(12 + log2 % 6)).map(|f| {
                m.insert(f, Vec::new());
            }),
            Op::Write {
                file,
                pos,
                len,
                fill,
            } => {
                let Some(f) = pick(&m, file) else { continue };
                let pos = pos % SPAN;
                let d: Vec<u8> = (0..len).map(|i| fill ^ i as u8).collect();
                let c = m.get_mut(&f).unwrap();
                let end = pos as usize + d.len();
                if c.len() < end {
                    c.resize(end, 0);
                }
                c[pos as usize..end].copy_from_slice(&d);
                fs.write(f, pos as u64, &d)
            }
            Op::Truncate { file, size } => {
                let Some(f) = pick(&m, file) else { continue };
                let size = size % SPAN;
                m.get_mut(&f).unwrap().resize(size as usize, 0);
                fs.truncate(f, size as u64)
            }
            Op::Read { file, pos, len } => {
                let Some(f) = pick(&m, file) else { continue };
                let (pos, len) = (pos % SPAN, len % SPAN);
                let got = fs.read(f, pos as u64, len as usize).expect("read");
                let c = &m[&f];
                let s = (pos as usize).min(c.len());
                let e = (pos as usize + len as usize).min(c.len());
                assert!(got == c[s..e], "read {f} {pos}+{len}");
                Ok(())
            }
            Op::Remove { file } => {
                let Some(f) = pick(&m, file) else { continue };
                m.remove(&f);
                fs.remove_object(f)
            }
            Op::Commit => fs.commit().map(|_| committed = m.clone()),
            Op::Reopen => {
                fs = Fs::open(fs.into_device(), input.trim).expect("open").0;
                m = committed.clone();
                Ok(())
            }
        };
        if r.is_err() {
            // Fullt (eller annat fel): ommontering ger senast bekräftade transaktion.
            let (mut fs2, _) = Fs::open(fs.into_device(), input.trim).expect("open efter fel");
            same(&mut fs2, &committed);
            return;
        }
    }
    same(&mut fs, &m);
});
