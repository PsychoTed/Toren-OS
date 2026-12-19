// SPDX-License-Identifier: MIT OR Apache-2.0
//! One HID-over-I2C device on a DesignWare controller: bring-up (HID descriptor, power on,
//! reset, report descriptor) and input reads. Without an interrupt line the driver samples
//! the input register, as FreeBSD's `iichid` does in sampling mode: a device with nothing
//! to say answers with length 0.

use crate::dw::{Bus, Controller, Error};
use crate::protocol::{self, DESCRIPTOR_BYTES, Descriptor, DescriptorError, Input};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// The bus transfer failed at this step.
    Bus(&'static str, Error),
    Descriptor(DescriptorError),
}

pub struct Device {
    pub address: u16,
    pub ten_bit: bool,
    pub descriptor: Descriptor,
}

impl Device {
    /// Read the HID descriptor at `register` (from `_DSM`).
    pub fn open<B: Bus>(
        c: &mut Controller<B>,
        address: u16,
        ten_bit: bool,
        register: u16,
    ) -> Result<Self, OpenError> {
        let mut bytes = [0u8; DESCRIPTOR_BYTES];
        c.transfer(address, ten_bit, &register.to_le_bytes(), &mut bytes)
            .map_err(|e| OpenError::Bus("HID descriptor", e))?;
        let descriptor = Descriptor::parse(&bytes).map_err(OpenError::Descriptor)?;
        Ok(Device {
            address,
            ten_bit,
            descriptor,
        })
    }

    /// SET_POWER(ON), then RESET, then sample until the device's zero-length answer
    /// (up to `reset_ns`; some devices never send it). `wait` sleeps about 10 ms.
    /// Returns whether the reset was acknowledged.
    pub fn power_on_and_reset<B: Bus>(
        &self,
        c: &mut Controller<B>,
        reset_ns: u64,
        wait: &mut dyn FnMut(&mut Controller<B>),
    ) -> Result<bool, OpenError> {
        c.transfer(
            self.address,
            self.ten_bit,
            &self.descriptor.set_power(true),
            &mut [],
        )
        .map_err(|e| OpenError::Bus("SET_POWER", e))?;
        // Linux waits 1-5 ms after power-on; some devices need it before RESET.
        wait(c);
        c.transfer(
            self.address,
            self.ten_bit,
            &self.descriptor.reset(),
            &mut [],
        )
        .map_err(|e| OpenError::Bus("RESET", e))?;
        let start = c.bus.now();
        let mut length = [0u8; 2];
        loop {
            wait(c);
            // A NACK while the device resets is not an error yet.
            if c.transfer(self.address, self.ten_bit, &[], &mut length)
                .is_ok()
                && length == [0, 0]
            {
                return Ok(true);
            }
            if c.bus.now().saturating_sub(start) > reset_ns {
                return Ok(false);
            }
        }
    }

    /// Read the report descriptor into `out`; its length.
    pub fn report_descriptor<B: Bus>(
        &self,
        c: &mut Controller<B>,
        out: &mut [u8],
    ) -> Result<usize, OpenError> {
        let length = usize::from(self.descriptor.report_descriptor_length).min(out.len());
        let register = self.descriptor.report_descriptor_register.to_le_bytes();
        c.transfer(self.address, self.ten_bit, &register, &mut out[..length])
            .map_err(|e| OpenError::Bus("report descriptor", e))?;
        Ok(length)
    }

    /// One sample of the input register into `buffer`.
    pub fn sample<'a, B: Bus>(
        &self,
        c: &mut Controller<B>,
        buffer: &'a mut [u8],
    ) -> Result<Input<'a>, Error> {
        let length = usize::from(self.descriptor.max_input_length)
            .min(buffer.len())
            .min(protocol::MAX_INPUT);
        c.transfer(self.address, self.ten_bit, &[], &mut buffer[..length])?;
        Ok(protocol::input(&buffer[..length]))
    }
}

/// Sampling rate: fast while reports arrive, slow after [`IDLE_SAMPLES`] empty ones
/// (FreeBSD's `iichid` uses 80 and 10 Hz with the same kind of hysteresis).
pub const FAST_NS: u64 = 8_000_000;
pub const SLOW_NS: u64 = 40_000_000;
pub const IDLE_SAMPLES: u32 = 32;

/// The wait before the next sample.
pub fn interval(empty_samples: u32) -> u64 {
    if empty_samples >= IDLE_SAMPLES {
        SLOW_NS
    } else {
        FAST_NS
    }
}

/// Drops a report identical to the one before. Without the interrupt line the driver reads
/// blind, and the Asus GL504GV's ELAN1200 answers each read with its latest report again
/// instead of a zero-length one, so one movement was applied forever (the pointer drifted).
/// FreeBSD's iichid sampling mode drops duplicates the same way. A real repeat of the same
/// motion is lost, which only slows a steady stroke slightly; the interrupt line fixes it.
pub struct Repeats {
    last: [u8; protocol::MAX_INPUT],
    len: usize,
}

impl Repeats {
    pub const fn new() -> Self {
        Self {
            last: [0; protocol::MAX_INPUT],
            len: 0,
        }
    }

    /// Whether `report` differs from the previous one; remembers it.
    pub fn fresh(&mut self, report: &[u8]) -> bool {
        let report = &report[..report.len().min(self.last.len())];
        if report == &self.last[..self.len] {
            return false;
        }
        self.last[..report.len()].copy_from_slice(report);
        self.len = report.len();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dw::{Config, model::Model};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// HID 1.11 Appendix B.2 boot mouse with report ID 1, as a touchpad's mouse
    /// collection looks.
    pub const MOUSE: &[u8] = &[
        0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x05, 0x09, 0x19,
        0x01, 0x29, 0x03, 0x15, 0x00, 0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01,
        0x75, 0x05, 0x81, 0x01, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x81, 0x25, 0x7f, 0x75,
        0x08, 0x95, 0x02, 0x81, 0x06, 0xc0, 0xc0,
    ];

    /// An ELAN-like device: descriptor at register 1, report descriptor at 2, commands at 5.
    fn device(inputs: Rc<RefCell<Vec<Vec<u8>>>>) -> Model {
        let mut reset_pending = false;
        Model::new(
            0x15,
            Box::new(move |written: &[u8]| match written {
                [1, 0] => {
                    let mut d = vec![0u8; 30];
                    let words: [u16; 12] = [
                        30,
                        0x0100,
                        MOUSE.len() as u16,
                        2,
                        3,
                        6,
                        4,
                        0x25,
                        5,
                        6,
                        0x04f3,
                        0x3043,
                    ];
                    for (i, w) in words.iter().enumerate() {
                        d[i * 2..i * 2 + 2].copy_from_slice(&w.to_le_bytes());
                    }
                    d
                }
                [2, 0] => MOUSE.to_vec(),
                [5, 0, 0, 1] => {
                    reset_pending = true;
                    Vec::new()
                }
                [] if reset_pending => {
                    reset_pending = false;
                    vec![0, 0]
                }
                [] => inputs.borrow_mut().pop().unwrap_or(vec![0, 0, 0, 0, 0, 0]),
                _ => Vec::new(),
            }),
        )
    }

    #[test]
    fn bring_up_and_sample() {
        let inputs = Rc::new(RefCell::new(vec![vec![6, 0, 1, 1, 0xfe, 3]]));
        let config = Config {
            clock_hz: 216_000_000,
            speed_hz: 400_000,
            firmware: None,
            standard: None,
        };
        let (mut c, _) = Controller::init(device(inputs.clone()), &config).unwrap();
        let d = Device::open(&mut c, 0x15, false, 1).unwrap();
        assert_eq!(
            (d.descriptor.vendor, d.descriptor.product),
            (0x04f3, 0x3043)
        );
        assert_eq!(
            d.power_on_and_reset(&mut c, 1_000_000_000, &mut |_| {}),
            Ok(true)
        );
        let mut report = [0u8; 64];
        let length = d.report_descriptor(&mut c, &mut report).unwrap();
        assert_eq!(&report[..length], MOUSE);
        let layouts = crate::report::layouts(&report[..length]).unwrap();
        let mouse = layouts.mouse.unwrap();
        let mut buffer = [0u8; 64];
        let Input::Report(r) = d.sample(&mut c, &mut buffer).unwrap() else {
            panic!("no report")
        };
        let (m, wheel) = mouse.extract(r).unwrap();
        assert_eq!((m.buttons, m.x, m.y, wheel), (1, -2, 3, 0));
        assert_eq!(d.sample(&mut c, &mut buffer).unwrap(), Input::Empty);
        // Commands went to the command register, in order.
        let writes: Vec<_> = c.bus.transfers.iter().map(|t| t.1.clone()).collect();
        assert_eq!(writes[1], vec![5, 0, 0, 8]);
        assert_eq!(writes[2], vec![5, 0, 0, 1]);
    }

    #[test]
    fn wrong_address_fails_cleanly() {
        let config = Config {
            clock_hz: 120_000_000,
            speed_hz: 400_000,
            firmware: None,
            standard: None,
        };
        let inputs = Rc::new(RefCell::new(Vec::new()));
        let (mut c, _) = Controller::init(device(inputs), &config).unwrap();
        assert!(matches!(
            Device::open(&mut c, 0x2c, false, 1),
            Err(OpenError::Bus("HID descriptor", Error::Abort(_)))
        ));
    }

    #[test]
    fn sampling_slows_down_when_idle() {
        assert_eq!(interval(0), FAST_NS);
        assert_eq!(interval(IDLE_SAMPLES), SLOW_NS);
    }

    #[test]
    fn repeats_are_dropped() {
        let mut r = Repeats::new();
        assert!(r.fresh(&[1, 0, 0xff, 0]));
        assert!(!r.fresh(&[1, 0, 0xff, 0]));
        assert!(r.fresh(&[1, 0, 0, 0]));
        assert!(!r.fresh(&[1, 0, 0, 0]));
        assert!(r.fresh(&[1, 0, 0]));
        assert!(r.fresh(&[1, 0, 0xff, 0]));
    }
}
