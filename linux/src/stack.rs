// SPDX-License-Identifier: MIT OR Apache-2.0

//! What a Linux program finds on its stack when it starts: arguments, environment and the
//! auxiliary vector (System V ABI for x86-64, "Process Initialization").

use alloc::vec::Vec;
use core::ops::Range;

/// The stack's first bytes, to be written so that they end at the top of the stack.
#[derive(Debug, Eq, PartialEq)]
pub struct InitialStack {
    pub bytes: Vec<u8>,
    /// `rsp` at the entry point: the address of the first byte.
    pub pointer: u64,
    /// Where the arguments are, each with a zero after it.
    pub arguments: Range<u64>,
}

/// Auxiliary vector entries whose value is the address of data on the stack.
pub struct Pointers {
    pub platform: u64,
    pub random: u64,
    pub exec_name: u64,
}

/// Build the stack below `top` (16-aligned). `aux` turns the addresses of the data into the
/// vector, without the closing `AT_NULL`. `None` if a string contains a zero byte or the
/// stack would take more than `limit` bytes (Linux: `E2BIG`).
pub fn build(
    top: u64,
    limit: u64,
    exec_name: &[u8],
    args: &[&[u8]],
    env: &[&[u8]],
    random: [u8; 16],
    aux: impl FnOnce(Pointers) -> Vec<(u32, u64)>,
) -> Option<InitialStack> {
    // Strings first, as offsets into `data`; they end up at the top.
    let mut data: Vec<u8> = Vec::new();
    let mut strings: Vec<u64> = Vec::new();
    for text in args.iter().chain(env).chain(&[exec_name, b"x86_64"]) {
        if text.contains(&0) {
            return None;
        }
        strings.push(data.len() as u64);
        data.extend_from_slice(text);
        data.push(0);
        if data.len() as u64 > limit {
            return None;
        }
    }
    // What follows the last argument begins where that one's zero ends.
    let arguments_len = *strings.get(args.len())?;
    let random_at = data.len() as u64;
    data.extend_from_slice(&random);
    data.resize(data.len().checked_next_multiple_of(16)?, 0);

    let data_start = top.checked_sub(data.len() as u64)?;
    let mut addresses = strings.iter().map(|at| data_start.saturating_add(*at));
    let arg_ptrs: Vec<u64> = addresses.by_ref().take(args.len()).collect();
    let env_ptrs: Vec<u64> = addresses.by_ref().take(env.len()).collect();
    let pointers = Pointers {
        exec_name: addresses.next()?,
        platform: addresses.next()?,
        random: data_start.checked_add(random_at)?,
    };

    let mut words: Vec<u64> = Vec::new();
    words.push(args.len() as u64);
    words.extend(arg_ptrs);
    words.push(0);
    words.extend(env_ptrs);
    words.push(0);
    words.extend(
        aux(pointers)
            .into_iter()
            .flat_map(|(key, value)| [u64::from(key), value]),
    );
    words.extend([0, 0]);
    // `rsp` is 16-aligned at the entry point, and so is the data after the words.
    if !words.len().is_multiple_of(2) {
        words.push(0);
    }

    let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    bytes.extend_from_slice(&data);
    let len = bytes.len() as u64;
    (len <= limit).then_some(InitialStack {
        bytes,
        pointer: top.checked_sub(len)?,
        arguments: data_start..data_start.checked_add(arguments_len)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::u64_at;

    const TOP: u64 = 0x7000_0000;

    fn bytes<'a>(args: &[&'a str]) -> Vec<&'a [u8]> {
        args.iter().map(|arg| arg.as_bytes()).collect()
    }

    fn string(s: &InitialStack, addr: u64) -> String {
        let bytes = &s.bytes[(addr - s.pointer) as usize..];
        String::from_utf8(bytes.iter().copied().take_while(|b| *b != 0).collect()).unwrap()
    }

    #[test]
    fn a_program_can_walk_its_stack() {
        for extra in [&[][..], &["x"][..]] {
            let args = [&["prog", ""][..], extra].concat();
            let s = build(
                TOP,
                4096,
                b"/bin/prog",
                &bytes(&args),
                &[b"A=1"],
                [7; 16],
                |p| vec![(15, p.platform), (25, p.random), (31, p.exec_name)],
            )
            .unwrap();
            assert_eq!(s.pointer % 16, 0);
            assert_eq!(s.pointer + s.bytes.len() as u64, TOP);
            let mut words = (0..).map(|i| u64_at(&s.bytes, i * 8).unwrap());
            assert_eq!(words.next(), Some(args.len() as u64));
            for arg in &args {
                assert_eq!(string(&s, words.next().unwrap()), *arg);
            }
            assert_eq!(words.next(), Some(0));
            assert_eq!(string(&s, words.next().unwrap()), "A=1");
            assert_eq!(words.next(), Some(0));
            assert_eq!(words.next(), Some(15));
            assert_eq!(string(&s, words.next().unwrap()), "x86_64");
            assert_eq!(words.next(), Some(25));
            let random = (words.next().unwrap() - s.pointer) as usize;
            assert_eq!(s.bytes[random..random + 16], [7; 16]);
            assert_eq!(words.next(), Some(31));
            assert_eq!(string(&s, words.next().unwrap()), "/bin/prog");
            assert_eq!((words.next(), words.next()), (Some(0), Some(0)));
        }
    }

    #[test]
    fn too_much_or_bad_text_is_refused() {
        let build = |limit, args: &[&str]| {
            build(TOP, limit, b"p", &bytes(args), &[], [0; 16], |_| Vec::new())
        };
        assert!(build(4096, &["a"]).is_some());
        assert!(build(4096, &[&"a".repeat(4096)]).is_none());
        assert!(build(64, &["a", "b", "c", "d"]).is_none());
        assert!(build(4096, &["a\0b"]).is_none());
    }
}
