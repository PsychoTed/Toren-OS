// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::Error;

pub const INPUT_READY: u64 = 1 << (u64::BITS - 1);
pub const LAUNCH_READY: u64 = 1 << (u64::BITS - 2);
pub const THEME_READY: u64 = 1 << (u64::BITS - 3);
/// The powerbox link has a call (ADR-0037).
pub const POWERBOX_READY: u64 = 1 << (u64::BITS - 4);
/// A launched app has ended (DOS-202, `app_end`).
pub const APP_ENDED: u64 = 1 << (u64::BITS - 5);
/// The shell of a terminal window wants windows for a Linux program (ADR-0055).
pub const WINDOWS_READY: u64 = 1 << (u64::BITS - 6);
/// The file service answered the secure attention view (ADR-0064, `unlock_worker`).
pub const UNLOCK_READY: u64 = 1 << (u64::BITS - 7);
/// The worker for installed apps has answered (`installed_worker`).
pub const INSTALLED_READY: u64 = 1 << (u64::BITS - 8);
/// `vm-host` answered the Wi-Fi panel (`wifi_worker`).
pub const WIFI_READY: u64 = 1 << (u64::BITS - 9);
/// The sound service said something new (`volume_worker`).
pub const VOLUME_READY: u64 = 1 << (u64::BITS - 10);
/// There is something to say about updates (`update_note`).
pub const UPDATE_READY: u64 = 1 << (u64::BITS - 11);
/// A driver is about to be fetched, and the user is to know (`drivers_worker`).
pub const DRIVERS_READY: u64 = 1 << (u64::BITS - 12);
/// What no window's endpoint raises.
pub const RESERVED: u64 = INPUT_READY
    | LAUNCH_READY
    | THEME_READY
    | POWERBOX_READY
    | APP_ENDED
    | WINDOWS_READY
    | UNLOCK_READY
    | INSTALLED_READY
    | WIFI_READY
    | VOLUME_READY
    | UPDATE_READY
    | DRIVERS_READY;

/// The bits that windows' endpoints raise.
const SHARED: u32 = RESERVED.trailing_zeros();
const _: () = assert!(RESERVED == !0 << SHARED);

/// What the endpoint of the window in slot `index` raises. With more windows than bits several have the same one: when it
/// comes, each of them is asked.
pub fn endpoint_bit(index: usize) -> u64 {
    1 << (index % SHARED as usize)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionError {
    Runtime,
    Input,
}

impl From<Error> for SessionError {
    fn from(_: Error) -> Self {
        Self::Runtime
    }
}

impl SessionError {
    pub fn exit_code(self) -> u32 {
        match self {
            Self::Runtime => 1,
            Self::Input => 2,
        }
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

/// Retire the client's resources even when secure attention owns the screen.
pub fn finish_disconnect<S>(
    service: &mut S,
    trusted: bool,
    retire: impl FnOnce(&mut S),
    repaint: impl FnOnce(&mut S),
) {
    retire(service);
    if !trusted {
        repaint(service);
    }
}

/// `T` holds the connections, by slot. It can get longer in `wait`.
pub fn serve_connections<C, S, E: From<Error>, T: AsMut<[Option<C>]> + ?Sized>(
    connections: &mut T,
    keep_desktop: bool,
    service: &mut S,
    mut wait: impl FnMut(bool, &mut T, &mut S) -> Result<u64, E>,
    mut receive: impl FnMut(&mut C, &mut S) -> Result<ConnectionStatus, E>,
    mut disconnect: impl FnMut(C, &mut S),
) -> Result<(), E> {
    let mut ready = 0;
    while keep_desktop || connections.as_mut().iter().any(Option::is_some) {
        // Waiting may attach a new client. Match readiness against the
        // live slots after the wait, including that client's first call.
        ready |= wait(ready == 0, connections, service)? & !RESERVED;
        // The bits of the windows that may have more to say.
        let mut again = 0;
        for (index, slot) in connections.as_mut().iter_mut().enumerate() {
            let bit = endpoint_bit(index);
            if ready & bit == 0 {
                continue;
            }
            let Some(connection) = slot.as_mut() else {
                continue;
            };
            match receive(connection, service)? {
                ConnectionStatus::Ready => again |= bit,
                ConnectionStatus::Idle => {}
                ConnectionStatus::Disconnect => {
                    let connection = slot.take().ok_or(Error::InvalidArgument)?;
                    disconnect(connection, service);
                }
            }
        }
        ready = again;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_attached_during_wait_gets_its_first_notification() {
        let mut connections = [None];
        let mut processed = false;
        let mut waited = false;
        let result = serve_connections(
            &mut connections,
            true,
            &mut processed,
            |_, slots, processed| {
                if waited {
                    assert!(*processed);
                    return Err(Error::TimedOut);
                }
                waited = true;
                slots[0] = Some(42);
                Ok(1)
            },
            |client, processed| {
                assert_eq!(*client, 42);
                *processed = true;
                Ok(ConnectionStatus::Disconnect)
            },
            |_, _| {},
        );
        assert_eq!(result, Err(Error::TimedOut));
        assert_eq!(connections, [None]);
    }

    #[test]
    fn disconnect_preserves_the_trusted_screen_and_retires_the_client() {
        for trusted in [true, false] {
            let mut state = (true, "previous framebuffer");
            finish_disconnect(
                &mut state,
                trusted,
                |state| state.0 = false,
                |state| state.1 = "desktop",
            );
            assert_eq!(
                state,
                (
                    false,
                    if trusted {
                        "previous framebuffer"
                    } else {
                        "desktop"
                    }
                )
            );
        }
    }

    #[test]
    fn local_notification_bits_are_separate_from_endpoint_bits() {
        for index in 0..500 {
            assert_eq!(endpoint_bit(index), 1 << (index % 52));
        }
    }

    #[test]
    fn windows_that_share_a_bit_are_all_served() {
        // One of the two has more to say; a third with another bit has nothing to do with it.
        let mut slots: std::vec::Vec<Option<usize>> = (0..200).map(Some).collect();
        let mut served = std::vec::Vec::new();
        let mut wakes = [(true, endpoint_bit(60)), (false, 0)].into_iter();
        let result = serve_connections(
            &mut slots,
            true,
            &mut served,
            |blocking, _, _| {
                let (expected, ready) = wakes.next().ok_or(Error::TimedOut)?;
                assert_eq!(blocking, expected);
                Ok(ready)
            },
            |slot, served| {
                served.push(*slot);
                Ok(if *slot == 60 && served.len() < 5 {
                    ConnectionStatus::Ready
                } else {
                    ConnectionStatus::Idle
                })
            },
            |_, _| panic!("no window went away"),
        );
        assert_eq!(result, Err(Error::TimedOut));
        assert_eq!(served, [8, 60, 112, 164, 8, 60, 112, 164]);
    }

    #[test]
    fn input_failure_exits_before_dispatching_ready_clients() {
        let mut slots = [Some(())];
        let result = serve_connections(
            &mut slots,
            false,
            &mut (),
            |_, _, _| Err(SessionError::Input),
            |_, _| panic!("dispatch after input failure"),
            |_, _| {},
        );
        assert_eq!(result, Err(SessionError::Input));
        assert_eq!(result.unwrap_err().exit_code(), 2);
        assert_ne!(SessionError::Runtime.exit_code(), 2);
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
                false,
                &mut cleaned,
                |_, _, _| Ok(0b11),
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
            false,
            &mut visits,
            |blocking, _, _| {
                let (expected, ready) = wakes.next().expect("wait only when no endpoint is ready");
                assert_eq!(blocking, expected);
                Ok::<_, Error>(ready)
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
            false,
            &mut closed,
            |_, _, _| Ok(0b11),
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
