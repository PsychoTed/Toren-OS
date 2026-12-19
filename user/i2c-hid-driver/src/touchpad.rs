// SPDX-License-Identifier: MIT OR Apache-2.0
//! One HID-over-I2C device on a DesignWare controller: bring-up (HID descriptor, power on,
//! reset, report descriptor) and input reads. With its interrupt line (`LineWatch`) the
//! driver reads when the device asks; without one it samples the input register, as
//! FreeBSD's `iichid` does in sampling mode: a device with nothing to say answers with
//! length 0.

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

/// With the interrupt line, the driver still reads once after this long without an
/// interrupt: it rescues a missed edge and shows whether the line works at all.
#[cfg_attr(test, allow(dead_code))]
pub const WATCHDOG_NS: u64 = 250_000_000;
/// Interrupts in a row that find no report: the line stays asserted (wrong polarity from
/// firmware, or a pin that is not the device's). Back to sampling.
pub const STUCK_INTERRUPTS: u32 = 32;
/// Watchdog reads that find a new report while no interrupt came in between: the line
/// never fires (not routed to the I/O APIC, or the wrong pin). Back to sampling.
pub const SILENT_READS: u32 = 3;

/// What to do with one read in interrupt mode.
#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    /// The report is new input: apply it.
    pub apply: bool,
    /// The line does not work: unbind it and sample instead, for this reason.
    pub give_up: Option<&'static str>,
}

/// Judges whether the interrupt line from firmware really works, so a machine whose
/// `_CRS` is wrong still gets a working touchpad (by sampling). Reports read on an
/// interrupt are always applied, repeats included: only the sampled reads need
/// [`Repeats`]' filter, which also loses a real repeat of the same motion.
pub struct LineWatch {
    empty: u32,
    missed: u32,
    last: Repeats,
}

impl LineWatch {
    pub const fn new() -> Self {
        Self {
            empty: 0,
            missed: 0,
            last: Repeats::new(),
        }
    }

    /// A read after an interrupt; `None` = nothing to read (length 0 or malformed).
    pub fn interrupt(&mut self, report: Option<&[u8]>) -> Step {
        self.missed = 0;
        let Some(report) = report else {
            self.empty += 1;
            return Step {
                apply: false,
                give_up: (self.empty >= STUCK_INTERRUPTS).then_some("line stuck"),
            };
        };
        self.empty = 0;
        self.last.fresh(report);
        Step {
            apply: true,
            give_up: None,
        }
    }

    /// A read after [`WATCHDOG_NS`] without an interrupt. Some devices (the ELAN1200)
    /// answer it with their latest report again, which is not new.
    pub fn watchdog(&mut self, report: Option<&[u8]>) -> Step {
        let fresh = report.is_some_and(|r| self.last.fresh(r));
        if fresh {
            self.missed += 1;
        }
        Step {
            apply: fresh,
            give_up: (self.missed >= SILENT_READS).then_some("line silent"),
        }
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

    #[test]
    fn working_line_applies_every_report() {
        let mut watch = LineWatch::new();
        let r = [1u8, 0, 5, 0];
        for _ in 0..3 {
            // A real repeat of the same motion arrives on an interrupt and is kept.
            assert_eq!(
                watch.interrupt(Some(&r)),
                Step {
                    apply: true,
                    give_up: None
                }
            );
        }
        // The ELAN repeats its last report on a blind read: not new, not a miss.
        for _ in 0..10 {
            assert_eq!(
                watch.watchdog(Some(&r)),
                Step {
                    apply: false,
                    give_up: None
                }
            );
            assert_eq!(
                watch.watchdog(None),
                Step {
                    apply: false,
                    give_up: None
                }
            );
        }
        // A report the watchdog finds now and then is applied; an interrupt clears the count.
        for n in 0..10u8 {
            assert!(watch.watchdog(Some(&[1, 0, n, 1])).apply);
            assert!(watch.interrupt(Some(&r)).give_up.is_none());
        }
    }

    #[test]
    fn silent_line_falls_back() {
        let mut watch = LineWatch::new();
        assert!(watch.watchdog(Some(&[1, 0, 1, 0])).give_up.is_none());
        assert!(watch.watchdog(Some(&[1, 0, 2, 0])).give_up.is_none());
        let step = watch.watchdog(Some(&[1, 0, 3, 0]));
        assert!(step.apply);
        assert_eq!(step.give_up, Some("line silent"));
    }

    #[test]
    fn stuck_line_falls_back() {
        let mut watch = LineWatch::new();
        for _ in 1..STUCK_INTERRUPTS {
            assert_eq!(watch.interrupt(None).give_up, None);
        }
        assert_eq!(watch.interrupt(None).give_up, Some("line stuck"));
        // A report in between resets the count.
        let mut watch = LineWatch::new();
        for _ in 0..3 * STUCK_INTERRUPTS {
            assert_eq!(watch.interrupt(None).give_up, None);
            if watch.empty == STUCK_INTERRUPTS - 1 {
                watch.interrupt(Some(&[1, 0, 0, 0]));
            }
        }
    }
}
