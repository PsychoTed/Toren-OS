// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "../../ipc-demo-protocol.rs"]
mod protocol;

use libtoren::wire::{DecodeError, HEADER_SIZE, MAX_MESSAGE};
use proptest::prelude::*;

proptest! {
    #[test]
    fn demo_envelope_accepts_its_version_and_rejects_other_versions(
        version in 2u16..=u16::MAX, op in prop_oneof![
            Just(protocol::PING), Just(protocol::ECHO), Just(protocol::NOTIFY), Just(protocol::FAILURE)
        ],
        bytes in prop::collection::vec(any::<u8>(), 0..=MAX_MESSAGE-HEADER_SIZE),
    ) {
        let mut output = [0; MAX_MESSAGE];
        let size = protocol::encode(&mut output, op, bytes.len()).unwrap();
        output[HEADER_SIZE..size].copy_from_slice(&bytes);
        let packet = protocol::decode(&output[..size]).unwrap();
        prop_assert_eq!(packet.payload, bytes.as_slice());
        prop_assert_eq!(packet.op, op);
        output[6..8].copy_from_slice(&version.to_le_bytes());
        prop_assert_eq!(protocol::decode(&output[..size]), Err(DecodeError::Version));
    }
}
