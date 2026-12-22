// SPDX-License-Identifier: MIT OR Apache-2.0
//! The guest's console: a 16550 serial port that is always ready to send.

pub const PORT: u16 = 0x3f8;
pub const PORTS: u16 = 8;
pub const LINE: usize = 4;

const RECEIVE: u8 = 1;
const SEND_EMPTY: u8 = 2;

/// What an access led to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effect {
    /// The guest sent this byte.
    pub sent: Option<u8>,
    /// Raise the interrupt line (again).
    pub raise: bool,
}

pub struct Uart {
    enabled: u8,
    line_control: u8,
    modem_control: u8,
    scratch: u8,
    divisor: [u8; 2],
    fifo: bool,
    send_empty: bool,
    input: [u8; 64],
    first: usize,
    waiting: usize,
}

impl Uart {
    pub const fn new() -> Self {
        Self {
            enabled: 0,
            line_control: 0,
            modem_control: 0,
            scratch: 0,
            divisor: [1, 0],
            fifo: false,
            send_empty: false,
            input: [0; 64],
            first: 0,
            waiting: 0,
        }
    }

    fn cause(&self) -> Option<u8> {
        if self.waiting != 0 && self.enabled & RECEIVE != 0 {
            Some(4)
        } else if self.send_empty && self.enabled & SEND_EMPTY != 0 {
            Some(2)
        } else {
            None
        }
    }

    pub fn read(&mut self, register: u16) -> u8 {
        let divisor = self.line_control & 0x80 != 0;
        match register {
            0 | 1 if divisor => self.divisor[usize::from(register)],
            0 => {
                if self.waiting == 0 {
                    return 0;
                }
                let byte = self.input[self.first];
                self.first = (self.first + 1) % self.input.len();
                self.waiting -= 1;
                byte
            }
            1 => self.enabled,
            2 => {
                let cause = self.cause();
                if cause == Some(2) {
                    self.send_empty = false;
                }
                cause.unwrap_or(1) | if self.fifo { 0xc0 } else { 0 }
            }
            3 => self.line_control,
            4 => self.modem_control,
            // Ready to send, and a byte waits if there is one.
            5 => 0x60 | u8::from(self.waiting != 0),
            // The other side is there and listens; in loopback the port sees its own signals.
            6 if self.modem_control & 0x10 != 0 => {
                let own = self.modem_control;
                (own & 1) << 5 | (own & 2) << 3 | (own & 4) << 4 | (own & 8) << 4
            }
            6 => 0xb0,
            7 => self.scratch,
            _ => 0xff,
        }
    }

    pub fn write(&mut self, register: u16, value: u8) -> Effect {
        let divisor = self.line_control & 0x80 != 0;
        let mut effect = Effect::default();
        match register {
            0 | 1 if divisor => self.divisor[usize::from(register)] = value,
            0 => {
                if self.modem_control & 0x10 != 0 {
                    effect.raise = self.receive(value);
                } else {
                    effect.sent = Some(value);
                }
                self.send_empty = true;
                effect.raise |= self.enabled & SEND_EMPTY != 0;
            }
            1 => {
                self.send_empty |= value & !self.enabled & SEND_EMPTY != 0;
                self.enabled = value & 0xf;
                effect.raise = self.cause().is_some();
            }
            2 => {
                self.fifo = value & 1 != 0;
                if value & 2 != 0 {
                    self.waiting = 0;
                }
            }
            3 => self.line_control = value,
            4 => self.modem_control = value & 0x1f,
            7 => self.scratch = value,
            _ => {}
        }
        effect
    }

    /// A byte for the guest. Answers if the interrupt line goes up; a byte that finds no room is lost.
    pub fn receive(&mut self, byte: u8) -> bool {
        if self.waiting == self.input.len() {
            return false;
        }
        self.input[(self.first + self.waiting) % self.input.len()] = byte;
        self.waiting += 1;
        self.enabled & RECEIVE != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_and_says_when_it_is_empty_again() {
        let mut uart = Uart::new();
        assert_eq!(
            uart.write(0, b'a'),
            Effect {
                sent: Some(b'a'),
                raise: false
            }
        );
        assert!(uart.write(1, SEND_EMPTY).raise);
        assert_eq!((uart.read(2), uart.read(2)), (2, 1));
        assert_eq!(
            uart.write(0, b'b'),
            Effect {
                sent: Some(b'b'),
                raise: true
            }
        );
        assert_eq!(uart.read(2), 2);
    }

    #[test]
    fn receives_in_order_and_drops_what_has_no_room() {
        let mut uart = Uart::new();
        uart.write(1, RECEIVE);
        for i in 0..70 {
            assert_eq!(uart.receive(i), i < 64);
        }
        assert_eq!(uart.read(2), 4);
        for i in 0..64 {
            assert_eq!((uart.read(5), uart.read(0)), (0x61, i));
        }
        assert_eq!((uart.read(5), uart.read(0), uart.read(2)), (0x60, 0, 1));
    }

    #[test]
    fn no_access_can_panic() {
        let mut uart = Uart::new();
        for register in 0..=0xffff {
            for value in [0, 1, 2, 0x10, 0x80, 0xff] {
                uart.write(register, value);
                uart.receive(value);
                uart.read(register);
            }
        }
    }
}
