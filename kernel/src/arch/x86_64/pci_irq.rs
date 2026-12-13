//! Single-message MSI notification routes for PCI assignments.

use crate::cap::rights;
use crate::ipc::Notification;
use crate::mm::tryarc::TryArc;
use crate::sync::Mutex;

pub(super) const FIRST: u8 = 64;
pub(super) const LAST: u8 = 71;

struct Route {
    config: u64,
    binding: Option<Binding>,
}

struct Binding {
    control: usize,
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

pub(super) fn bind(
    config: u64, control: usize, notification: TryArc<Notification>, bits: u64,
    program: impl FnOnce(u8) -> bool,
) -> Result<(), crate::cap::CapError> {
    use crate::cap::CapError;
    let mut routes = ROUTES.lock();
    let index = routes.iter().position(|route| route.as_ref().is_some_and(|r| r.config == config))
        .or_else(|| routes.iter().position(Option::is_none)).ok_or(CapError::NoMemory)?;
    let route = routes[index].get_or_insert(Route { config, binding: None });
    if route.binding.is_some() {
        return Err(CapError::Busy);
    }
    notification.holder_added(rights::SEND);
    // Keep the reservation even if enabling failed with uncertain readback.
    route.binding = Some(Binding {
        control, notification, bits, active: false,
        #[cfg(feature = "selftest")]
        apic: super::apic::lapic_id(),
    });
    if !program(FIRST + index as u8) {
        return Err(CapError::Denied);
    }
    route.binding.as_mut().expect("installed MSI binding").active = true;
    Ok(())
}

pub(super) fn unbind(config: u64) -> Option<usize> {
    let binding = ROUTES.lock().iter_mut()
        .find_map(|route| route.as_mut().filter(|r| r.config == config))?.binding.take()?;
    Some(binding.control)
}

pub(super) fn dispatch(vector: u8) {
    if let Some(binding) = ROUTES.lock()[(vector - FIRST) as usize].as_ref()
        .and_then(|route| route.binding.as_ref()).filter(|binding| binding.active)
    {
        binding.notification.raise(binding.bits);
    }
}

#[cfg(feature = "selftest")]
pub(super) fn test_route(config: u64) -> Option<(u8, u32)> {
    ROUTES.lock().iter().enumerate().find_map(|(index, route)| {
        let binding = route.as_ref().filter(|r| r.config == config)?.binding.as_ref().filter(|binding| binding.active)?;
        Some((FIRST + index as u8, binding.apic))
    })
}
