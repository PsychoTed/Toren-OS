//! Single-vector MSI and MSI-X notification routes for PCI assignments.

use crate::cap::{CapError, rights};
use crate::ipc::Notification;
use crate::mm::tryarc::TryArc;
use crate::sync::Mutex;
use core::sync::atomic::{AtomicU64, Ordering};

pub(super) const FIRST: u8 = 64;
pub(super) const LAST: u8 = 71;

const IRQ_LIMIT_PER_TICK: u16 = 256;
const WORKER_STARTING: u64 = u64::MAX;
static WORKER: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct InterruptBudget {
    tick: u64,
    count: u16,
    stormed: bool,
}

#[derive(PartialEq, Eq, Debug)]
enum Delivery {
    Notify,
    Retire,
    Suppress,
}

impl InterruptBudget {
    fn record(&mut self, tick: u64) -> Delivery {
        if self.stormed {
            return Delivery::Suppress;
        }
        if self.tick != tick {
            self.tick = tick;
            self.count = 0;
        }
        if self.count == IRQ_LIMIT_PER_TICK {
            self.stormed = true;
            return Delivery::Retire;
        }
        self.count += 1;
        Delivery::Notify
    }
}

pub(super) fn ensure_worker() -> Result<(), CapError> {
    match WORKER.compare_exchange(0, WORKER_STARTING, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => {}
        Err(WORKER_STARTING) => return Err(CapError::Busy),
        Err(_) => return Ok(()),
    }
    match crate::sched::spawn("pci-irq-retire", retire_storms) {
        Ok(id) => {
            WORKER.store(id, Ordering::Release);
            Ok(())
        }
        Err(_) => {
            WORKER.store(0, Ordering::Release);
            Err(CapError::NoMemory)
        }
    }
}

fn retire_storms() {
    loop {
        let pending = {
            let mut routes = ROUTES.lock();
            routes.iter_mut().filter_map(Option::as_mut).find_map(|route| {
                let binding = route.binding.as_mut()?;
                if !binding.retirement_pending {
                    return None;
                }
                binding.retirement_pending = false;
                Some((route.config, binding.owner))
            })
        };
        if let Some((config, owner)) = pending {
            super::pci::retire_irq_storm(config, owner);
        } else {
            // wake() latches a pending wake if it races this call.
            crate::sched::block(u64::MAX);
        }
    }
}

struct Route {
    config: u64,
    binding: Option<Binding>,
}

/// Where retirement turns a binding's interrupt source off.
#[derive(Clone, Copy, Debug)]
pub(super) enum Control {
    /// Offset of the MSI Message Control register.
    Msi(usize),
    /// Offset of the MSI-X Message Control register and the physical
    /// address of table entry 0, the only entry the kernel unmasks.
    MsiX { control: usize, entry: u64 },
}

struct Binding {
    control: Control,
    owner: u64,
    budget: InterruptBudget,
    retirement_pending: bool,
    notification: TryArc<Notification>,
    bits: u64,
    active: bool,
    #[cfg(feature = "selftest")]
    apic: u32,
}

impl Drop for Binding {
    fn drop(&mut self) {
        self.notification.holder_gone(rights::SEND);
    }
}

// Vectors remain reserved for the same function until reboot. An old
// interrupt can never become a notification for a different function.
static ROUTES: Mutex<[Option<Route>; (LAST - FIRST + 1) as usize]> =
    Mutex::new([const { None }; (LAST - FIRST + 1) as usize]);

/// Reserve a vector for `config` and install an inactive binding. The
/// binding delivers nothing until `activate`. A failed caller leaves the
/// binding for retirement (`unbind`) to clear.
pub(super) fn reserve(
    config: u64, owner: u64, control: Control, notification: TryArc<Notification>, bits: u64,
) -> Result<u8, CapError> {
    let mut routes = ROUTES.lock();
    let index = routes.iter().position(|route| route.as_ref().is_some_and(|r| r.config == config))
        .or_else(|| routes.iter().position(Option::is_none)).ok_or(CapError::NoMemory)?;
    let route = routes[index].get_or_insert(Route { config, binding: None });
    if route.binding.is_some() {
        return Err(CapError::Busy);
    }
    notification.holder_added(rights::SEND);
    // Keep the reservation even if enabling fails with uncertain readback.
    route.binding = Some(Binding {
        control, owner, notification, bits, active: false,
        budget: InterruptBudget::default(), retirement_pending: false,
        #[cfg(feature = "selftest")]
        apic: super::apic::lapic_id(),
    });
    Ok(FIRST + index as u8)
}

/// Start delivering interrupts for the binding that `reserve` installed.
/// False if retirement removed it in the meantime.
pub(super) fn activate(config: u64) -> bool {
    ROUTES.lock().iter_mut()
        .find_map(|route| route.as_mut().filter(|r| r.config == config))
        .and_then(|route| route.binding.as_mut())
        .map(|binding| binding.active = true)
        .is_some()
}

pub(super) fn bind(
    config: u64, owner: u64, control: Control, notification: TryArc<Notification>, bits: u64,
    program: impl FnOnce(u8) -> bool,
) -> Result<(), CapError> {
    let vector = reserve(config, owner, control, notification, bits)?;
    if !program(vector) || !activate(config) {
        return Err(CapError::Denied);
    }
    Ok(())
}

pub(super) fn unbind(config: u64) -> Option<Control> {
    let binding = ROUTES.lock().iter_mut()
        .find_map(|route| route.as_mut().filter(|r| r.config == config))?.binding.take()?;
    Some(binding.control)
}

pub(super) fn dispatch(vector: u8) {
    dispatch_at(vector, crate::time::ticks());
}

fn dispatch_at(vector: u8, tick: u64) {
    let wake = {
        let mut routes = ROUTES.lock();
        let Some(binding) = routes[(vector - FIRST) as usize].as_mut()
            .and_then(|route| route.binding.as_mut()).filter(|binding| binding.active)
        else { return };
        match binding.budget.record(tick) {
            Delivery::Notify => {
                binding.notification.raise(binding.bits);
                false
            }
            Delivery::Retire => {
                binding.retirement_pending = true;
                true
            }
            Delivery::Suppress => false,
        }
    };
    if wake {
        crate::sched::wake(WORKER.load(Ordering::Acquire));
    }
}

#[cfg(feature = "selftest")]
pub(super) fn test_interrupt_budget() -> bool {
    let mut budget = InterruptBudget::default();
    for _ in 0..IRQ_LIMIT_PER_TICK {
        assert_eq!(budget.record(1), Delivery::Notify);
    }
    // A new tick provides a fresh budget.
    for _ in 0..IRQ_LIMIT_PER_TICK {
        assert_eq!(budget.record(2), Delivery::Notify);
    }
    budget.record(2) == Delivery::Retire
        && budget.record(2) == Delivery::Suppress
        && budget.record(3) == Delivery::Suppress
}

#[cfg(feature = "selftest")]
pub(super) fn test_route(config: u64) -> Option<(u8, u32)> {
    ROUTES.lock().iter().enumerate().find_map(|(index, route)| {
        let binding = route.as_ref().filter(|r| r.config == config)?.binding.as_ref().filter(|binding| binding.active)?;
        Some((FIRST + index as u8, binding.apic))
    })
}

#[cfg(feature = "selftest")]
pub(super) fn test_dispatch_storm(vector: u8) {
    let tick = crate::time::ticks();
    for _ in 0..=IRQ_LIMIT_PER_TICK {
        dispatch_at(vector, tick);
    }
}
