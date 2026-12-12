// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::{Error, Handle};

pub const INPUT_READY: u64 = 1 << (u64::BITS - 1);

pub fn endpoint_bit(index: usize) -> Result<u64, Error> {
    let bit = 1u64
        .checked_shl(u32::try_from(index).map_err(|_| Error::InvalidArgument)?)
        .ok_or(Error::InvalidArgument)?;
    (bit != INPUT_READY)
        .then_some(bit)
        .ok_or(Error::InvalidArgument)
}

pub fn service_input(
    input: &mut Option<Handle>,
    drain: impl FnOnce(Handle) -> Result<(), Error>,
    disable: impl FnOnce(Handle),
) {
    if let Some(handle) = *input
        && drain(handle).is_err()
    {
        *input = None;
        disable(handle);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionStatus {
    Ready,
    Idle,
    Disconnect,
}

pub fn receive_error(error: Error) -> Result<ConnectionStatus, Error> {
    match error {
        Error::TimedOut | Error::WouldBlock => Ok(ConnectionStatus::Idle),
        Error::PeerDead | Error::InvalidHandle | Error::CapRevoked | Error::CapDenied => {
            Ok(ConnectionStatus::Disconnect)
        }
        // A bad descriptor or exhausted server resources concern the
        // compositor itself. The kernel rejects oversized client messages
        // to the sender before returning a request to the server.
        error => Err(error),
    }
}

/// A dropped call leaves the endpoint usable. Any other reply error
/// isolates the endpoint, even if an empty fallback manages to retire the token.
pub fn finish_reply(
    result: Result<(), Error>,
    retire: impl FnOnce(),
    delivered: impl FnOnce() -> Result<(), Error>,
) -> Result<ConnectionStatus, Error> {
    match result {
        Ok(()) => delivered().map(|()| ConnectionStatus::Ready),
        Err(Error::PeerDead) => Ok(ConnectionStatus::Ready),
        Err(_) => {
            retire();
            Ok(ConnectionStatus::Disconnect)
        }
    }
}

pub fn serve_connections<C, S>(
    connections: &mut [Option<C>],
    service: &mut S,
    mut wait: impl FnMut(bool) -> Result<u64, Error>,
    mut receive: impl FnMut(&mut C, &mut S) -> Result<ConnectionStatus, Error>,
    mut disconnect: impl FnMut(C, &mut S),
) -> Result<(), Error> {
    if connections.len() >= u64::BITS as usize {
        return Err(Error::InvalidArgument);
    }
    let mut active = connections
        .iter()
        .enumerate()
        .fold(0, |mask, (index, slot)| {
            mask | (u64::from(slot.is_some()) << index)
        });
    let mut ready = 0;
    while active != 0 {
        // While draining busy endpoints, also pick up readiness that arrived
        // since the previous pass. Without this a busy peer can monopolize us.
        ready |= wait(ready == 0)? & active;
        for (index, slot) in connections.iter_mut().enumerate() {
            let bit = 1 << index;
            if ready & bit == 0 {
                continue;
            }
            let connection = slot.as_mut().ok_or(Error::InvalidArgument)?;
            match receive(connection, service)? {
                ConnectionStatus::Ready => {}
                ConnectionStatus::Idle => ready &= !bit,
                ConnectionStatus::Disconnect => {
                    let connection = slot.take().ok_or(Error::InvalidArgument)?;
                    disconnect(connection, service);
                    ready &= !bit;
                    active &= !bit;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_bit_is_separate_from_all_supported_endpoint_bits() {
        for index in 0..63 {
            assert_eq!(endpoint_bit(index), Ok(1 << index));
        }
        assert_eq!(endpoint_bit(63), Err(Error::InvalidArgument));
        assert_eq!(endpoint_bit(64), Err(Error::InvalidArgument));
    }

    #[test]
    fn failed_input_is_disabled_once_without_consuming_client_readiness() {
        let handle = Handle::from_raw(1).unwrap();
        let mut input = Some(handle);
        let mut slots = [Some(())];
        let mut disconnected = false;
        let mut disabled = 0;
        serve_connections(
            &mut slots,
            &mut disconnected,
            |_| {
                service_input(
                    &mut input,
                    |_| Err(Error::CapRevoked),
                    |old| {
                        assert_eq!(old, handle);
                        disabled += 1;
                    },
                );
                Ok(1)
            },
            |_, disconnected| {
                if *disconnected {
                    Ok(ConnectionStatus::Disconnect)
                } else {
                    *disconnected = true;
                    Ok(ConnectionStatus::Idle)
                }
            },
            |_, _| {},
        )
        .unwrap();
        assert_eq!(input, None);
        assert_eq!(disabled, 1);
    }

    #[test]
    fn endpoint_failure_cleans_one_connection_and_keeps_serving_the_other() {
        for error in [
            Error::PeerDead,
            Error::InvalidHandle,
            Error::CapRevoked,
            Error::CapDenied,
        ] {
            let mut active = [Some(0), Some(1)];
            let mut cleaned = std::vec::Vec::new();
            let mut served = 0;
            serve_connections(
                &mut active,
                &mut cleaned,
                |_| Ok(0b11),
                |connection, cleaned| {
                    if *connection == 0 {
                        return receive_error(error);
                    }
                    assert_eq!(cleaned, &[0]);
                    served += 1;
                    if served == 1 {
                        receive_error(Error::TimedOut)
                    } else {
                        receive_error(Error::PeerDead)
                    }
                },
                |connection, cleaned| cleaned.push(connection),
            )
            .unwrap();
            assert_eq!(cleaned, &[0, 1]);
            assert_eq!(served, 2);
            assert_eq!(active, [None, None]);
        }
    }

    #[test]
    fn only_signaled_endpoints_are_drained_and_other_endpoints_get_a_turn() {
        let mut slots = [Some(0), Some(1)];
        let mut visits = std::vec::Vec::new();
        let mut wakes = [(true, 0b10), (false, 0b01), (false, 0), (true, 0b01)].into_iter();
        serve_connections(
            &mut slots,
            &mut visits,
            |blocking| {
                let (expected, ready) = wakes.next().expect("wait only when no endpoint is ready");
                assert_eq!(blocking, expected);
                Ok(ready)
            },
            |connection, visits| {
                visits.push(*connection);
                Ok(match visits.len() {
                    1 | 2 => ConnectionStatus::Ready,
                    4 => ConnectionStatus::Idle,
                    _ => ConnectionStatus::Disconnect,
                })
            },
            |_, _| {},
        )
        .unwrap();
        assert_eq!(visits, [1, 0, 1, 0, 0]);
        assert_eq!(wakes.next(), None);
    }

    #[test]
    fn reply_failure_retires_call_and_disconnects_only_its_client() {
        let mut slots = [Some(0), Some(1)];
        let mut closed = std::vec::Vec::new();
        let retired = std::cell::Cell::new(0);
        let delivered = std::cell::Cell::new(0);
        serve_connections(
            &mut slots,
            &mut closed,
            |_| Ok(0b11),
            |id, closed| {
                let sent = match *id {
                    0 => Err(Error::InvalidArgument),
                    1 if delivered.get() == 0 => {
                        assert_eq!(closed, &[0]);
                        Ok(())
                    }
                    _ => return Ok(ConnectionStatus::Disconnect),
                };
                finish_reply(
                    sent,
                    || retired.set(retired.get() + 1),
                    || {
                        delivered.set(delivered.get() + 1);
                        Ok(())
                    },
                )
            },
            |id, closed| closed.push(id),
        )
        .unwrap();
        assert_eq!(closed, [0, 1]);
        assert_eq!((retired.get(), delivered.get()), (1, 1));
        assert_eq!(
            finish_reply(
                Err(Error::PeerDead),
                || panic!("already retired"),
                || panic!("undelivered")
            ),
            Ok(ConnectionStatus::Ready)
        );
    }

    #[test]
    fn server_errors_remain_distinct_from_endpoint_errors() {
        assert_eq!(receive_error(Error::NoMemory), Err(Error::NoMemory));
        assert_eq!(
            receive_error(Error::InvalidArgument),
            Err(Error::InvalidArgument)
        );
        assert_eq!(receive_error(Error::WouldBlock), Ok(ConnectionStatus::Idle));
    }
}
