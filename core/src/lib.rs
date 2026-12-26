//! The Courier gateway for phone apps, without I/O.
//!
//! The adapters for iOS and Android feed [`Event`]s with the present [`Timestamp`] and execute
//! the [`Action`]s of the returned [`Step`]. The protocol is in `courier-gateway`. This crate adds
//! the policy of the phone, the discovery format, the HTTP mapping and the saved state.
//!
//! `docs/design.md` has the rules for the adapters (Section 3.10) and the limits of this version.
//! On iOS in the background the phone finds a device only while the device has an uplink.
//!
//! The crate forbids unsafe code of its own through the lints of the workspace. The macros of
//! UniFFI generate the unsafe code of the language border.

mod discovery;
mod guard;
mod http;
mod inner;
mod peers;
mod saved;
#[cfg(test)]
mod tests;
mod types;

pub use types::*;

use inner::Inner;
use std::net::IpAddr;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

uniffi::setup_scaffolding!();

/// The gateway. All calls come from one queue of the adapter. The lock only makes the type safe
/// to share.
#[derive(uniffi::Object)]
pub struct GatewayCore {
    inner: Mutex<Inner>,
}

impl GatewayCore {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic inside the lock ends in the state `Fault`, so a poisoned lock is no error.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `f`. After a panic the state machine stops, and the adapter gets the actions that end
    /// its work. UniFFI would stop the process of the app instead.
    fn step(&self, f: impl FnOnce(&mut Inner) -> Step) -> Step {
        let mut inner = self.lock();
        let mut step = match catch_unwind(AssertUnwindSafe(|| f(&mut inner))) {
            Ok(step) => step,
            Err(_) => inner.stop_after_panic(),
        };
        if let Some(mut stop) = inner.unsent_stop.take() {
            stop.actions.append(&mut step.actions);
            step = stop;
        }
        step
    }
}

#[uniffi::export]
impl GatewayCore {
    /// Creates the core. `saved` is the content of the state file, if one exists. A state that
    /// does not decode counts as no state. Without a state the limits are the defaults: the
    /// gateway is off. The first event is [`Event::Phone`].
    #[uniffi::constructor]
    pub fn new(options: Options, saved: Option<Vec<u8>>, now: Timestamp) -> Arc<Self> {
        let mut inner = Inner::new(options.clone(), now);
        if let Some(b) = saved {
            if catch_unwind(AssertUnwindSafe(|| inner.load(&b))).is_err() {
                // As for a damaged file: the gateway is off.
                inner = Inner::new(options, now);
            }
        }
        Arc::new(GatewayCore {
            inner: Mutex::new(inner),
        })
    }

    /// Handles one event and returns the work for the adapter.
    pub fn handle(&self, now: Timestamp, event: Event) -> Step {
        self.step(|i| i.handle(now, event))
    }

    /// Replaces the limits of the user. The core stores them in the saved state. Values outside
    /// their range are set to the nearest permitted value.
    pub fn set_limits(&self, now: Timestamp, limits: Limits) -> Step {
        self.step(|i| i.set_limits(now, limits))
    }

    pub fn limits(&self) -> Limits {
        self.lock().limits().clone()
    }

    /// Status and counters for a user interface.
    ///
    /// After an internal error the state is `Fault`, and the next call that returns a step has the
    /// actions that stop the work. The adapter sends `Event::Tick` when it sees this state.
    pub fn status(&self, now: Timestamp) -> Status {
        let mut inner = self.lock();
        catch_unwind(AssertUnwindSafe(|| inner.status(now))).unwrap_or_else(|_| {
            let stop = inner.stop_after_panic();
            inner.unsent_stop = Some(stop);
            inner.fault_status()
        })
    }

    /// Names of the servers that answered an uplink of this phone in the last 7 days, newest first,
    /// at most 32. For the choice of `Limits::exact_servers` only. The adapter and the app do not
    /// write them to a log.
    pub fn carried_servers(&self, now: Timestamp) -> Vec<String> {
        self.lock().carried_servers(now)
    }

    /// Deletes stored messages, names of servers and counters. The limits stay, and so do the
    /// counts for the limits per hour and per day.
    pub fn erase(&self, now: Timestamp) -> Step {
        self.step(|i| i.erase(now))
    }
}

/// The limits of a new installation: everything off.
#[uniffi::export]
pub fn default_limits() -> Limits {
    Limits {
        enabled: false,
        background: false,
        metered: false,
        metered_kib_per_day: 1024,
        only_while_charging: false,
        min_battery_percent: 20,
        sessions_per_hour: 60,
        location: LocationUse::Off,
        exact_servers: Vec::new(),
        cache_kib: 1024,
    }
}

/// Address filter of spec 6.1, step 2. `resolved` and the result are IP addresses as text.
/// `own_prefixes` has the form "address/length" for every address of an own interface. The result
/// has at most 8 addresses. An empty result means: do not connect, report
/// [`HttpResult::NoConnection`].
///
/// A resolved text that is no address is ignored. An own prefix that does not parse gives an
/// empty result, because the filter would not be complete.
#[uniffi::export]
pub fn allowed_addresses(
    resolved: Vec<String>,
    own_prefixes: Vec<String>,
    allow_private: bool,
) -> Vec<String> {
    catch_unwind(|| {
        let own: Option<Vec<_>> = own_prefixes.iter().map(|p| prefix(p)).collect();
        let resolved = resolved.iter().filter_map(|a| a.parse().ok());
        courier_gateway::addr::select(resolved, &own?, allow_private)
            .iter()
            .map(|a| Some(a.to_string()))
            .collect()
    })
    .ok()
    .flatten()
    .unwrap_or_default()
}

fn prefix(text: &str) -> Option<(IpAddr, u8)> {
    let (addr, len) = text.split_once('/')?;
    // The systems write link-local addresses with the interface: "fe80::1%en0".
    let addr: IpAddr = addr.split('%').next()?.parse().ok()?;
    let len: u8 = len.parse().ok()?;
    let max = if addr.is_ipv4() { 32 } else { 128 };
    (len <= max).then_some((addr, len))
}

/// The bytes of `request` as an HTTP/1.1 request with `Connection: close`. Empty if the request
/// has a text that HTTP does not permit. The core returns no such request.
#[uniffi::export]
pub fn http1_encode(request: HttpRequest) -> Vec<u8> {
    catch_unwind(|| http::encode(&request)).unwrap_or_default()
}

/// Decodes all bytes that a connection delivered until now. `closed` is true when the peer closed
/// the connection. `max_body` is [`HttpRequest::max_response_bytes`].
#[uniffi::export]
pub fn http1_decode(received: Vec<u8>, closed: bool, max_body: u32) -> Http1Decoded {
    catch_unwind(|| http::decode(&received, closed, max_body)).unwrap_or(Http1Decoded::Done {
        result: HttpResult::Failed,
    })
}
