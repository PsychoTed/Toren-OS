// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::{
    Error,
    startup::{MAGIC, Startup},
    wire::{HEADER_SIZE, MAX_MESSAGE, Packet, header},
};
use proptest::prelude::*;

fn startup(args: &str) -> Vec<u8> {
    let mut bytes = vec![0; 64 + args.len()];
    let len = bytes.len() as u32;
    bytes[..4].copy_from_slice(&MAGIC.to_le_bytes());
    bytes[4..8].copy_from_slice(&len.to_le_bytes());
    bytes[8..16].copy_from_slice(&5u64.to_le_bytes());
    bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
    bytes[20..24].copy_from_slice(&(args.len() as u32).to_le_bytes());
    bytes[24..28].copy_from_slice(&64u32.to_le_bytes());
    bytes[32..40].copy_from_slice(b"ipc-demo");
    bytes[56..60].copy_from_slice(&0x10001u32.to_le_bytes());
    bytes[64..].copy_from_slice(args.as_bytes());
    bytes
}

#[test]
fn parses_named_handles_and_checks_each_prefix() {
    let bytes = startup("hello");
    let parsed = Startup::parse(&bytes).unwrap();
    assert_eq!(parsed.args(), "hello");
    assert_eq!(parsed.abi_version(), 5);
    assert_eq!(parsed.capability("ipc-demo").unwrap().raw(), 0x10001);
    assert_eq!(parsed.capability("missing"), None);
    for end in 0..bytes.len() {
        assert!(Startup::parse(&bytes[..end]).is_err());
    }
    let mut malformed = bytes;
    malformed[24..28].copy_from_slice(&63u32.to_le_bytes());
    assert!(Startup::parse(&malformed).is_err());
}

#[test]
fn error_codes_are_stable() {
    let known = [
        Error::InvalidHandle,
        Error::CapDenied,
        Error::CapRevoked,
        Error::NoMemory,
        Error::InvalidArgument,
        Error::WouldBlock,
        Error::TimedOut,
        Error::PeerDead,
        Error::NotSupported,
        Error::WxViolation,
    ];
    for (index, error) in known.into_iter().enumerate() {
        assert_eq!(Error::from_status(index as u64 + 1, 0), Err(error));
    }
    assert_eq!(Error::from_status(0, u64::MAX), Ok(u64::MAX));
    assert_eq!(Error::from_status(91, 0), Err(Error::Unknown(91)));
}

proptest! {
    #[test]
    fn parses_arbitrary_startup_bytes(bytes in prop::collection::vec(any::<u8>(), 0..1024)) {
        let _ = Startup::parse(&bytes);
    }

    #[test]
    fn parses_arbitrary_packet_bytes(bytes in prop::collection::vec(any::<u8>(), 0..4200)) {
        if let Ok(packet) = Packet::decode(&bytes) {
            prop_assert_eq!(packet.payload.len() + HEADER_SIZE, bytes.len());
        }
    }

    #[test]
    fn roundtrips_packet(protocol in any::<u16>(), version in any::<u16>(), op in any::<u32>(),
                         flags in any::<u32>(), payload in prop::collection::vec(any::<u8>(), 0..=MAX_MESSAGE-HEADER_SIZE)) {
        let mut bytes = vec![0; HEADER_SIZE + payload.len()];
        let length = header(&mut bytes, protocol, version, op, flags, payload.len()).unwrap();
        bytes[HEADER_SIZE..length].copy_from_slice(&payload);
        prop_assert_eq!(Packet::decode(&bytes), Ok(Packet { protocol, version, op, flags, payload: &payload }));
    }

    #[test]
    fn roundtrips_startup_args(args in ".{0,80}") {
        let bytes = startup(&args);
        let parsed = Startup::parse(&bytes).unwrap();
        prop_assert_eq!(parsed.args(), args.as_str());
    }

    #[test]
    fn unknown_error_codes_roundtrip(value in 11u32..=u32::MAX) {
        prop_assert_eq!(Error::from_status(value.into(), 0), Err(Error::Unknown(value)));
    }
}

#[test]
fn startup_block_accepts_one_page_and_rejects_larger_blocks() {
    let full = startup(&"a".repeat(4096 - 64));
    assert_eq!(full.len(), 4096);
    assert!(Startup::parse(&full).is_ok());

    let oversized = startup(&"a".repeat(4097 - 64));
    assert_eq!(oversized.len(), 4097);
    assert!(Startup::parse(&oversized).is_err());
}
