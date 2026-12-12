// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionStatus {
    Keep,
    Disconnect,
}

pub fn receive_error(error: Error) -> Result<ConnectionStatus, Error> {
    match error {
        Error::TimedOut | Error::WouldBlock => Ok(ConnectionStatus::Keep),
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
    mut receive: impl FnMut(&mut C, &mut S, usize) -> Result<ConnectionStatus, Error>,
    mut disconnect: impl FnMut(C, &mut S),
) -> Result<(), Error> {
    let mut active = connections.iter().flatten().count();
    while active != 0 {
        for slot in connections.iter_mut() {
            if let Some(connection) = slot
                && receive(connection, service, active)? == ConnectionStatus::Disconnect
            {
                let connection = slot.take().ok_or(Error::InvalidArgument)?;
                disconnect(connection, service);
                active -= 1;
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
                |connection, cleaned, count| {
                    if *connection == 0 {
                        assert_eq!(count, 2);
                        return receive_error(error);
                    }
                    assert_eq!(cleaned, &[0]);
                    assert_eq!(count, 1);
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
    fn server_errors_remain_distinct_from_endpoint_errors() {
        assert_eq!(receive_error(Error::NoMemory), Err(Error::NoMemory));
        assert_eq!(
            receive_error(Error::InvalidArgument),
            Err(Error::InvalidArgument)
        );
        assert_eq!(receive_error(Error::WouldBlock), Ok(ConnectionStatus::Keep));
    }
}
