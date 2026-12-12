// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::Error;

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

pub fn serve_connections<C, S>(
    connections: &mut [Option<C>],
    service: &mut S,
    mut wait: impl FnMut(bool) -> Result<u64, Error>,
    mut receive: impl FnMut(&mut C, &mut S) -> Result<ConnectionStatus, Error>,
    mut disconnect: impl FnMut(C, &mut S),
) -> Result<(), Error> {
    if connections.len() > u64::BITS as usize {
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
    fn server_errors_remain_distinct_from_endpoint_errors() {
        assert_eq!(receive_error(Error::NoMemory), Err(Error::NoMemory));
        assert_eq!(
            receive_error(Error::InvalidArgument),
            Err(Error::InvalidArgument)
        );
        assert_eq!(receive_error(Error::WouldBlock), Ok(ConnectionStatus::Idle));
    }
}
