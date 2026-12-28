// SPDX-License-Identifier: MIT OR Apache-2.0
//! Synopsys DesignWare I2C master, polled (no interrupts, no DMA). Intel's LPSS I2C
//! controllers are this core. Register layout and the timing rules follow the DesignWare
//! databook as Linux uses it (`drivers/i2c/busses/i2c-designware-*.c`).
//!
//! A transfer is one optional write and one optional read to the same target, joined by a
//! repeated START: exactly what HID over I2C needs. The controller holds SCL low when its
//! transmit FIFO runs dry before the STOP bit (`IC_EMPTYFIFO_HOLD_MASTER`, every Intel
//! LPSS core), so a preempted driver only stretches the clock; it never cuts a message.

/// Register access and time for the controller. The target implementation maps BAR0;
/// tests use a model.
pub trait Bus {
    fn read(&mut self, offset: u32) -> u32;
    fn write(&mut self, offset: u32, value: u32);
    /// Monotonic nanoseconds.
    fn now(&mut self) -> u64;
    /// Let other threads run while waiting for the hardware.
    fn pause(&mut self);
}

const IC_CON: u32 = 0x00;
const IC_TAR: u32 = 0x04;
const IC_DATA_CMD: u32 = 0x10;
const IC_SS_SCL_HCNT: u32 = 0x14;
const IC_SS_SCL_LCNT: u32 = 0x18;
const IC_FS_SCL_HCNT: u32 = 0x1c;
const IC_FS_SCL_LCNT: u32 = 0x20;
const IC_INTR_MASK: u32 = 0x30;
const IC_RAW_INTR_STAT: u32 = 0x34;
const IC_RX_TL: u32 = 0x38;
const IC_TX_TL: u32 = 0x3c;
const IC_CLR_INTR: u32 = 0x40;
const IC_CLR_TX_ABRT: u32 = 0x54;
const IC_ENABLE: u32 = 0x6c;
const IC_STATUS: u32 = 0x70;
const IC_TXFLR: u32 = 0x74;
const IC_RXFLR: u32 = 0x78;
const IC_SDA_HOLD: u32 = 0x7c;
const IC_TX_ABRT_SOURCE: u32 = 0x80;
const IC_ENABLE_STATUS: u32 = 0x9c;
const IC_COMP_PARAM_1: u32 = 0xf4;
const IC_COMP_VERSION: u32 = 0xf8;
const IC_COMP_TYPE: u32 = 0xfc;

const COMP_TYPE: u32 = 0x4457_0140;
/// "1.11*": the first version with a programmable SDA hold time.
const SDA_HOLD_MIN_VERSION: u32 = 0x3131_312a;
const CON_MASTER: u32 = 1;
const CON_SPEED_STD: u32 = 1 << 1;
const CON_SPEED_FAST: u32 = 2 << 1;
const CON_RESTART_EN: u32 = 1 << 5;
const CON_SLAVE_DISABLE: u32 = 1 << 6;
const TAR_10BIT: u32 = 1 << 12;
const CMD_READ: u32 = 1 << 8;
const CMD_STOP: u32 = 1 << 9;
const CMD_RESTART: u32 = 1 << 10;
const RAW_TX_ABRT: u32 = 1 << 6;
const RAW_STOP_DET: u32 = 1 << 9;
const STATUS_MASTER_ACTIVITY: u32 = 1 << 5;
const DISABLE_NS: u64 = 25_000_000;
const BUSY_NS: u64 = 20_000_000;

/// The standard's minimums plus a 300 ns fall time, in ns (Linux's defaults).
const FALL_NS: u64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No DesignWare core at this address, or it reads all-ones.
    NotDesignWare(u32),
    /// The controller did not stop within 25 ms.
    DisableTimeout,
    /// The bus stayed busy.
    Busy,
    /// The target did not acknowledge or the transfer was aborted: `IC_TX_ABRT_SOURCE`.
    Abort(u32),
    Timeout,
    /// A zero-length transfer or a target address out of range.
    Invalid,
}

/// SCL high count, low count and SDA hold, in controller clocks (an ACPI `FMCN` and
/// friends hold exactly this).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub hcnt: u16,
    pub lcnt: u16,
    pub hold: u16,
}

/// Counts for `high_ns`/`low_ns` at `clock_hz`, by Linux's rules (`i2c_dw_scl_hcnt`,
/// `i2c_dw_scl_lcnt`): HCNT + 3 covers tHIGH + tf, LCNT + 1 covers tLOW + tf. SDA hold
/// is 230 ns, the value Linux uses on Intel LPSS.
pub fn compute(clock_hz: u32, high_ns: u64, low_ns: u64) -> Timing {
    let khz = u64::from(clock_hz) / 1000;
    let cycles = |ns: u64| (khz * ns + 500_000) / 1_000_000;
    let clamp = |v: u64| v.clamp(1, u64::from(u16::MAX)) as u16;
    Timing {
        hcnt: clamp(cycles(high_ns + FALL_NS).saturating_sub(3)),
        lcnt: clamp(cycles(low_ns + FALL_NS).saturating_sub(1)),
        hold: clamp(cycles(230)),
    }
}

pub struct Config {
    pub clock_hz: u32,
    pub speed_hz: u32,
    /// Firmware's counts for the chosen speed (`SSCN`, `FMCN` or `FPCN`), if any.
    pub firmware: Option<Timing>,
    /// Firmware's standard-mode counts (`SSCN`), if any.
    pub standard: Option<Timing>,
}

/// What `init` found and set, for the diagnostic line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    pub version: u32,
    pub tx_depth: u32,
    pub rx_depth: u32,
    pub fast: bool,
    pub timing: Option<Timing>,
    pub from_firmware: bool,
}

pub struct Controller<B: Bus> {
    pub bus: B,
    tx_depth: u32,
    rx_depth: u32,
}

impl<B: Bus> Controller<B> {
    pub fn init(mut bus: B, config: &Config) -> Result<(Self, Setup), Error> {
        let kind = bus.read(IC_COMP_TYPE);
        if kind != COMP_TYPE {
            return Err(Error::NotDesignWare(kind));
        }
        let param = bus.read(IC_COMP_PARAM_1);
        let depth = |shift: u32| (((param >> shift) & 0xff) + 1).clamp(2, 256);
        let mut controller = Controller {
            tx_depth: depth(16),
            rx_depth: depth(8),
            bus,
        };
        controller.disable()?;
        let version = controller.bus.read(IC_COMP_VERSION);
        let fast = config.speed_hz > 100_000;
        let standard = config
            .standard
            .unwrap_or_else(|| compute(config.clock_hz, 4000, 4700));
        let (timing, from_firmware) = match (fast, config.firmware) {
            (_, Some(t)) => (t, true),
            (false, None) => (standard, config.standard.is_some()),
            // Fast-mode plus and fast mode share the FS registers (as in Linux).
            (true, None) if config.speed_hz >= 1_000_000 => {
                (compute(config.clock_hz, 260, 500), false)
            }
            (true, None) => (compute(config.clock_hz, 600, 1300), false),
        };
        let b = &mut controller.bus;
        b.write(IC_SS_SCL_HCNT, u32::from(standard.hcnt));
        b.write(IC_SS_SCL_LCNT, u32::from(standard.lcnt));
        if fast {
            b.write(IC_FS_SCL_HCNT, u32::from(timing.hcnt));
            b.write(IC_FS_SCL_LCNT, u32::from(timing.lcnt));
        }
        if version >= SDA_HOLD_MIN_VERSION {
            // Bits 23:16 are the receive hold; Linux sets 1 when firmware gives none.
            b.write(IC_SDA_HOLD, u32::from(timing.hold) | (1 << 16));
        }
        b.write(IC_TX_TL, controller.tx_depth / 2);
        b.write(IC_RX_TL, 0);
        let speed = if fast { CON_SPEED_FAST } else { CON_SPEED_STD };
        b.write(
            IC_CON,
            CON_MASTER | speed | CON_RESTART_EN | CON_SLAVE_DISABLE,
        );
        b.write(IC_INTR_MASK, 0);
        let setup = Setup {
            version,
            tx_depth: controller.tx_depth,
            rx_depth: controller.rx_depth,
            fast,
            timing: Some(timing),
            from_firmware,
        };
        Ok((controller, setup))
    }

    pub fn disable(&mut self) -> Result<(), Error> {
        self.bus.write(IC_ENABLE, 0);
        let start = self.bus.now();
        while self.bus.read(IC_ENABLE_STATUS) & 1 != 0 {
            if self.bus.now().saturating_sub(start) > DISABLE_NS {
                return Err(Error::DisableTimeout);
            }
            self.bus.pause();
        }
        Ok(())
    }

    /// Write `write`, then (repeated START) read `read.len()` bytes, then STOP.
    pub fn transfer(
        &mut self,
        address: u16,
        ten_bit: bool,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), Error> {
        let limit = if ten_bit { 0x3ff } else { 0x7f };
        let total = write.len() + read.len();
        if total == 0 || address > limit {
            return Err(Error::Invalid);
        }
        let start = self.bus.now();
        while self.bus.read(IC_STATUS) & STATUS_MASTER_ACTIVITY != 0 {
            if self.bus.now().saturating_sub(start) > BUSY_NS {
                return Err(Error::Busy);
            }
            self.bus.pause();
        }
        self.disable()?;
        let tar = u32::from(address) | if ten_bit { TAR_10BIT } else { 0 };
        self.bus.write(IC_TAR, tar);
        self.bus.read(IC_CLR_INTR);
        self.bus.write(IC_ENABLE, 1);
        let result = self.run(write, read, start);
        // Leave the controller stopped between transfers, as Linux does.
        let stopped = self.disable();
        result.and(stopped)
    }

    fn run(&mut self, write: &[u8], read: &mut [u8], start: u64) -> Result<(), Error> {
        let total = write.len() + read.len();
        // 9 clocks a byte at 100 kHz is 90 us; allow ten times that plus 50 ms.
        let deadline = start
            .saturating_add(50_000_000)
            .saturating_add(total as u64 * 900_000);
        let (mut queued, mut received) = (0usize, 0usize);
        loop {
            let raw = self.bus.read(IC_RAW_INTR_STAT);
            if raw & RAW_TX_ABRT != 0 {
                let source = self.bus.read(IC_TX_ABRT_SOURCE);
                self.bus.read(IC_CLR_TX_ABRT);
                return Err(Error::Abort(source));
            }
            let mut progress = false;
            let mut rx_level = self.bus.read(IC_RXFLR);
            while rx_level > 0 && received < read.len() {
                read[received] = self.bus.read(IC_DATA_CMD) as u8;
                received += 1;
                rx_level -= 1;
                progress = true;
            }
            let mut tx_room = self.tx_depth.saturating_sub(self.bus.read(IC_TXFLR));
            while queued < total && tx_room > 0 {
                let mut command = match write.get(queued) {
                    Some(byte) => u32::from(*byte),
                    None => {
                        // Never ask for more bytes than the receive FIFO can hold.
                        let reads_queued = queued - write.len();
                        if (reads_queued - received) as u32 >= self.rx_depth {
                            break;
                        }
                        CMD_READ
                    }
                };
                if queued == write.len() && !write.is_empty() {
                    command |= CMD_RESTART;
                }
                if queued + 1 == total {
                    command |= CMD_STOP;
                }
                self.bus.write(IC_DATA_CMD, command);
                queued += 1;
                tx_room -= 1;
                progress = true;
            }
            if queued == total && received == read.len() && raw & RAW_STOP_DET != 0 {
                return Ok(());
            }
            if self.bus.now() > deadline {
                return Err(Error::Timeout);
            }
            if !progress {
                self.bus.pause();
            }
        }
    }
}

#[cfg(test)]
pub mod model {
    //! A DesignWare controller with one target on its bus, instant transfers.
    use super::*;
    use std::collections::VecDeque;

    pub type Respond = Box<dyn FnMut(&[u8]) -> Vec<u8>>;

    pub struct Model {
        pub enabled: bool,
        pub tx_depth: u32,
        pub rx: VecDeque<u8>,
        pub tar: u32,
        pub con: u32,
        pub regs: std::collections::BTreeMap<u32, u32>,
        /// Bytes the target received in the current transfer.
        pub written: Vec<u8>,
        /// Whole write phases, one per transfer.
        pub transfers: Vec<(u32, Vec<u8>)>,
        /// Target address that answers; others abort with a NACK.
        pub target: u32,
        /// What the target sends for reads, from the start of each read phase.
        pub respond: Respond,
        pub reply: VecDeque<u8>,
        pub in_read: bool,
        pub stop: bool,
        pub abort: u32,
        pub clock: u64,
        /// The target misses the next transfer, and wakes from it.
        pub asleep: bool,
        pub flags: Vec<u32>,
    }

    impl Model {
        pub fn new(target: u32, respond: Respond) -> Self {
            Model {
                enabled: false,
                tx_depth: 4,
                rx: VecDeque::new(),
                tar: 0,
                con: 0,
                regs: Default::default(),
                written: Vec::new(),
                transfers: Vec::new(),
                target,
                respond,
                reply: VecDeque::new(),
                in_read: false,
                stop: false,
                abort: 0,
                clock: 0,
                asleep: false,
                flags: Vec::new(),
            }
        }
    }

    impl Bus for Model {
        fn read(&mut self, offset: u32) -> u32 {
            match offset {
                IC_COMP_TYPE => COMP_TYPE,
                // 4-deep FIFOs make the flow control matter in tests.
                IC_COMP_PARAM_1 => ((self.tx_depth - 1) << 16) | (3 << 8),
                IC_COMP_VERSION => 0x3230_302a,
                IC_ENABLE_STATUS => u32::from(self.enabled),
                IC_STATUS => 0,
                IC_TXFLR => 0,
                IC_RXFLR => self.rx.len() as u32,
                IC_DATA_CMD => u32::from(self.rx.pop_front().expect("read from an empty FIFO")),
                IC_RAW_INTR_STAT => {
                    (if self.stop { RAW_STOP_DET } else { 0 })
                        | (if self.abort != 0 { RAW_TX_ABRT } else { 0 })
                }
                IC_TX_ABRT_SOURCE => self.abort,
                IC_CLR_TX_ABRT => {
                    self.abort = 0;
                    0
                }
                IC_CLR_INTR => {
                    self.stop = false;
                    0
                }
                other => *self.regs.get(&other).unwrap_or(&0),
            }
        }

        fn write(&mut self, offset: u32, value: u32) {
            match offset {
                IC_ENABLE => self.enabled = value & 1 != 0,
                IC_TAR => {
                    assert!(!self.enabled, "IC_TAR written while enabled");
                    self.tar = value;
                }
                IC_CON => {
                    assert!(!self.enabled, "IC_CON written while enabled");
                    self.con = value;
                }
                IC_DATA_CMD => {
                    assert!(self.enabled);
                    self.flags.push(value & !0xff);
                    if self.abort != 0 {
                        return;
                    }
                    if self.tar & 0x3ff != self.target || core::mem::take(&mut self.asleep) {
                        self.abort = 1;
                        return;
                    }
                    if value & CMD_READ != 0 {
                        if !self.in_read {
                            self.in_read = true;
                            self.transfers.push((self.tar, self.written.clone()));
                            self.reply = (self.respond)(&self.written).into();
                        }
                        assert!(self.rx.len() < 4, "receive FIFO overrun");
                        self.rx.push_back(self.reply.pop_front().unwrap_or(0xff));
                    } else {
                        assert!(!self.in_read, "write after read without a new transfer");
                        self.written.push(value as u8);
                    }
                    if value & CMD_STOP != 0 {
                        if !self.in_read {
                            self.transfers.push((self.tar, self.written.clone()));
                            (self.respond)(&self.written);
                        }
                        self.stop = true;
                        self.in_read = false;
                        self.written.clear();
                    }
                }
                other => {
                    self.regs.insert(other, value);
                }
            }
        }

        fn now(&mut self) -> u64 {
            self.clock += 1000;
            self.clock
        }

        fn pause(&mut self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::model::Model;
    use super::*;

    fn config() -> Config {
        Config {
            clock_hz: 216_000_000,
            speed_hz: 400_000,
            firmware: None,
            standard: None,
        }
    }

    #[test]
    fn linux_counts_for_cannon_lake() {
        // 216 MHz, fast mode: HCNT = 216 * 0.9 us - 3, LCNT = 216 * 1.6 us - 1.
        let t = compute(216_000_000, 600, 1300);
        assert_eq!((t.hcnt, t.lcnt, t.hold), (191, 345, 50));
        let t = compute(120_000_000, 4000, 4700);
        assert_eq!((t.hcnt, t.lcnt), (513, 599));
    }

    #[test]
    fn init_programs_fast_mode() {
        let model = Model::new(0x15, Box::new(|_| Vec::new()));
        let (c, setup) = Controller::init(model, &config()).unwrap();
        assert!(setup.fast && !setup.from_firmware);
        assert_eq!((setup.tx_depth, setup.rx_depth), (4, 4));
        assert_eq!(
            c.bus.con,
            CON_MASTER | CON_SPEED_FAST | CON_RESTART_EN | CON_SLAVE_DISABLE
        );
        assert_eq!(c.bus.regs[&IC_FS_SCL_HCNT], 191);
        assert_eq!(c.bus.regs[&IC_SDA_HOLD], 50 | 1 << 16);
        let firmware = Config {
            firmware: Some(Timing {
                hcnt: 100,
                lcnt: 200,
                hold: 30,
            }),
            ..config()
        };
        let model = Model::new(0x15, Box::new(|_| Vec::new()));
        let (c, setup) = Controller::init(model, &firmware).unwrap();
        assert!(setup.from_firmware);
        assert_eq!(c.bus.regs[&IC_FS_SCL_LCNT], 200);
    }

    #[test]
    fn write_then_long_read_with_restart_and_stop() {
        let reply: Vec<u8> = (0..30u8).collect();
        let expect = reply.clone();
        let model = Model::new(0x15, Box::new(move |_| reply.clone()));
        let (mut c, _) = Controller::init(model, &config()).unwrap();
        let mut buf = [0u8; 30];
        c.transfer(0x15, false, &[1, 0], &mut buf).unwrap();
        assert_eq!(buf.to_vec(), expect);
        assert_eq!(c.bus.transfers, vec![(0x15, vec![1, 0])]);
        // RESTART on the first read command, STOP only on the last.
        assert_eq!(c.bus.flags[2], CMD_READ | CMD_RESTART);
        assert_eq!(*c.bus.flags.last().unwrap(), CMD_READ | CMD_STOP);
        assert_eq!(c.bus.flags.iter().filter(|f| *f & CMD_STOP != 0).count(), 1);
        assert!(!c.bus.enabled);
    }

    #[test]
    fn write_only_and_read_only() {
        let model = Model::new(0x15, Box::new(|_| vec![7, 8]));
        let (mut c, _) = Controller::init(model, &config()).unwrap();
        c.transfer(0x15, false, &[5, 0, 0, 8], &mut []).unwrap();
        assert_eq!(c.bus.flags.last(), Some(&CMD_STOP));
        let mut two = [0; 2];
        c.transfer(0x15, false, &[], &mut two).unwrap();
        assert_eq!(two, [7, 8]);
        assert_eq!(c.bus.flags.last(), Some(&(CMD_READ | CMD_STOP)));
        assert_eq!(c.bus.flags[c.bus.flags.len() - 2], CMD_READ);
    }

    #[test]
    fn nack_is_an_abort_and_bad_requests_are_refused() {
        let model = Model::new(0x15, Box::new(|_| Vec::new()));
        let (mut c, _) = Controller::init(model, &config()).unwrap();
        assert_eq!(c.transfer(0x2c, false, &[1], &mut []), Err(Error::Abort(1)));
        assert_eq!(c.transfer(0x15, false, &[], &mut []), Err(Error::Invalid));
        assert_eq!(c.transfer(0x80, false, &[1], &mut []), Err(Error::Invalid));
        // The controller recovers after an abort.
        c.transfer(0x15, false, &[1], &mut []).unwrap();
    }

    #[test]
    fn not_designware() {
        struct Dead;
        impl Bus for Dead {
            fn read(&mut self, _: u32) -> u32 {
                u32::MAX
            }
            fn write(&mut self, _: u32, _: u32) {}
            fn now(&mut self) -> u64 {
                0
            }
            fn pause(&mut self) {}
        }
        assert!(matches!(
            Controller::init(Dead, &config()),
            Err(Error::NotDesignWare(u32::MAX))
        ));
    }
}
